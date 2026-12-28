//! Project edit hooks. Only the event and output format depend on the client.
use super::{CODEX, NAME, read, update};
use crate::args::Args;
use crate::eager;
use crate::out::Context;
use crate::problem::{Problem, Result};
use serde_json::{Value, json};
use std::path::Path;

const CODEX_HOOKS: &str = ".codex/hooks.json";
const CLAUDE: &str = ".claude/settings.json";
const CURSOR: &str = ".cursor/hooks.json";

pub fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    let client = args.maybe()?.map(|word| word.text);
    args.end()?;
    let client = client.as_deref();
    if !matches!(client, None | Some("codex" | "claude" | "cursor")) {
        return Err(args.wrong("choose codex, claude or cursor".into()));
    }
    if let Some(problem) = eager::failure(context) {
        let text = problem.to_string();
        match client {
            Some("cursor") => context.say(&json!({"additional_context":text}).to_string()),
            Some(_) => {
                let output = json!({"hookEventName":"PostToolUse", "additionalContext":text});
                context.say(&json!({"hookSpecificOutput":output}).to_string());
            }
            None => context.answer(vec![text], &problem.to_value(), ""),
        }
    }
    Ok(())
}

/// Unlike the MCP server's command, this is a line for a shell.
fn program(command: &str) -> String {
    if command == NAME {
        command.into()
    } else if cfg!(windows) {
        format!("\"{command}\"")
    } else {
        format!("'{}'", command.replace('\'', r"'\''"))
    }
}

pub(super) fn install(folder: &Path, command: &str, text: &mut Vec<String>, problems: &mut Vec<Problem>) {
    let mut ready = Vec::new();
    for (name, client, matcher) in
        [(CODEX_HOOKS, "codex", "^apply_patch$"), (CLAUDE, "claude", "Edit|Write"), (CURSOR, "cursor", "Write|Delete")]
    {
        let command = format!("{} hook {client}", program(command));
        match add(folder, name, matcher, &command) {
            Ok(file) => ready.push(file),
            Err(problem) => problems.push(problem),
        }
    }
    if !ready.is_empty() {
        text.push(format!("{} ask for compiler errors after edits. Review the hooks in your client", ready.join(", ")));
    }
}

fn add(folder: &Path, name: &'static str, matcher: &str, command: &str) -> Result<&'static str> {
    let problem = |file: &str, why: &str| {
        Problem::no(format!("{file} stays as it is: {why}")).fix(format!("add the edit hook {command} by hand"))
    };
    let old = read(folder, name)?;
    let mut all = match &old {
        None => json!({}),
        Some(text) => serde_json::from_str(text).map_err(|err| problem(name, &format!("invalid JSON ({err})")))?,
    };
    let cursor = name == CURSOR;
    if !append(&mut all, cursor, matcher, command).map_err(|why| problem(name, why))? {
        return Ok(name);
    }
    if name == CODEX_HOOKS {
        // Codex reads both formats, runs duplicates twice and warns when a project mixes the two.
        let config = read(folder, CODEX)?.unwrap_or_default();
        let doc = config.parse::<toml::Table>().map_err(|_| problem(CODEX, "invalid TOML"))?;
        if let Some(hooks) = doc.get("hooks") {
            let mut inline = json!({"hooks":hooks});
            if append(&mut inline, false, matcher, command).map_err(|why| problem(CODEX, why))? {
                let new = format!(
                    "{config}\n[[hooks.PostToolUse]]\nmatcher = {matcher:?}\n\
                     [[hooks.PostToolUse.hooks]]\ntype = \"command\"\ncommand = {}\n",
                    json!(command)
                );
                new.parse::<toml::Table>().map_err(|_| problem(CODEX, "cannot extend its hooks table"))?;
                update(folder, CODEX, Some(&config), &new)?;
            }
            return Ok(CODEX);
        }
    }
    update(folder, name, old.as_deref(), &format!("{all:#}\n"))?;
    Ok(name)
}

/// Append a separate group. Never change another command, its matcher or its options.
fn append(all: &mut Value, cursor: bool, matcher: &str, command: &str) -> std::result::Result<bool, &'static str> {
    let all = all.as_object_mut().ok_or("expected an object")?;
    if cursor && all.entry("version").or_insert(json!(1)) != 1 {
        return Err("unsupported hook version");
    }
    let hooks = all.entry("hooks").or_insert_with(|| json!({})).as_object_mut().ok_or("expected a hooks object")?;
    let event = if cursor { "postToolUse" } else { "PostToolUse" };
    let groups = hooks.entry(event).or_insert_with(|| json!([])).as_array_mut().ok_or("expected a list of hooks")?;
    for group in &*groups {
        if group.get("matcher").is_some_and(|matcher| !matcher.is_string()) {
            return Err("expected a text matcher");
        }
        if cursor {
            if group["command"].as_str().ok_or("expected a command")? == command {
                return Ok(false);
            }
        } else {
            let handlers = group["hooks"].as_array().ok_or("expected a list of handlers")?;
            if handlers
                .iter()
                .any(|handler| !handler.is_object() || handler["type"] == "command" && !handler["command"].is_string())
            {
                return Err("invalid hook handler");
            }
            if handlers.iter().any(|handler| handler["command"] == command) {
                return Ok(false);
            }
        }
    }
    groups.push(if cursor {
        json!({"matcher":matcher, "command":command})
    } else {
        json!({"matcher":matcher, "hooks":[{"type":"command", "command":command}]})
    });
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn codex_keeps_using_its_inline_hooks_and_preserves_comments() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".codex")).unwrap();
        let old = r#"# keep this
[features]
hooks = false

[[hooks.PostToolUse]]
matcher = "Bash"
[[hooks.PostToolUse.hooks]]
type = "command"
command = "someone else" # keep this too
"#;
        fs::write(root.join(CODEX), old).unwrap();
        let read = || fs::read_to_string(root.join(CODEX)).unwrap();
        assert!(super::super::write(root).problems.is_empty());
        let first = read();
        assert!(first.starts_with(old));
        let config = first.parse::<toml::Table>().unwrap();
        assert_eq!(config["features"]["hooks"].as_bool(), Some(false));
        let groups = config["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[1]["matcher"].as_str(), Some("^apply_patch$"));
        assert!(groups[1]["hooks"][0]["command"].as_str().unwrap().ends_with(" hook codex"));
        assert!(super::super::write(root).problems.is_empty());
        assert_eq!(first, read());
        assert!(!root.join(CODEX_HOOKS).exists());
    }

    #[test]
    fn an_existing_command_keeps_its_options_and_its_neighbours() {
        let mut all = json!({"hooks":{"postToolUse":[{"command":"compile", "timeout":3}],"other":[{}]}});
        assert!(append(&mut all, true, "Write|Delete", "ours").unwrap());
        let groups = all["hooks"]["postToolUse"].as_array_mut().unwrap();
        assert_eq!(groups[0], json!({"command":"compile","timeout":3}));
        groups[1]["timeout"] = 4.into();
        let old = all.clone();
        assert!(!append(&mut all, true, "Write|Delete", "ours").unwrap());
        assert_eq!(old, all);
    }

    #[test]
    fn setup_leaves_an_edit_that_arrived_while_adding_a_hook() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        update(root, CLAUDE, None, "{}").unwrap();
        let file = root.join(CLAUDE);
        let edited = r#"{"model":"new"}"#;
        fs::write(&file, edited).unwrap();
        for before in [Some("{}"), None] {
            assert!(update(root, CLAUDE, before, "different").is_err());
            assert_eq!(fs::read_to_string(&file).unwrap(), edited);
            assert_eq!(fs::read_dir(root.join(".claude")).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn replacing_settings_preserves_private_permissions_and_respects_read_only_files() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = root.join(CLAUDE);
        update(root, CLAUDE, None, "{}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(update(root, CLAUDE, Some("{}"), "other").is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{}");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(super::super::write(root).problems.is_empty());
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn project_settings_do_not_follow_links_outside_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let other = temp.path().join("other");
        fs::create_dir_all(root.join(".claude")).unwrap();
        fs::create_dir(&other).unwrap();
        fs::write(other.join("settings"), "{}").unwrap();
        std::os::unix::fs::symlink(other.join("settings"), root.join(CLAUDE)).unwrap();
        std::os::unix::fs::symlink(&other, root.join(".cursor")).unwrap();
        assert!(!super::super::write(&root).problems.is_empty());
        assert_eq!(fs::read_to_string(other.join("settings")).unwrap(), "{}");
        assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    }
}
