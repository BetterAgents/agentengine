//! Pay for macOS's first launch without starting a second game. A program that only speaks
//! agentengine-remote need not implement --help at all, and might open a window or save a game.
use super::{compile, launch, process};
use crate::compile::Output;
use crate::new::MAIN;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A literal diagnostic may include the time or the process number, but no calls to game code,
/// even inside an argument to eprintln!. Unknown expressions make us skip the launch.
fn diagnostic(line: &str) -> bool {
    let Some(body) = line.strip_prefix("eprintln!(\"").and_then(|line| line.strip_suffix(");")) else {
        return false;
    };
    let Some((text, args)) = body.split_once('"') else { return false };
    if text.replace("{}", "").contains(['{', '}', '\\']) {
        return false;
    }
    let Some(args) = args.strip_prefix(',') else { return args.is_empty() };
    args.split(',').map(str::trim).all(|arg| {
        arg == "std::process::id()"
            || arg.parse::<u64>().is_ok()
            || matches!(
                arg.strip_prefix("std::time::UNIX_EPOCH.elapsed().unwrap()."),
                Some("as_secs()" | "as_secs_f64()" | "as_millis()" | "as_micros()" | "as_nanos()")
            )
    })
}

fn declaration(line: &str) -> bool {
    let line = line.split("//").next().unwrap_or("").trim();
    if line == "#[cfg(test)]" {
        return true;
    }
    let Some(name) = line.strip_prefix("mod ").and_then(|rest| rest.strip_suffix(';')) else { return false };
    !matches!(name, "std" | "agentengine_game") && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Ordinary --help calls the game for its settings, types and scenes. Require the template's
/// early return before doing even that. Check *before* the build, so a later edit can never
/// grant permission to start an older program.
pub fn entry(root: &Path) -> Option<PathBuf> {
    let main = root.join("src/main.rs");
    let source = fs::read_to_string(&main).ok()?;
    let code = |line: &&str| !line.is_empty() && !line.starts_with("//");
    let mut lines = source.lines().map(str::trim).filter(code);
    if lines.by_ref().find(|line| !declaration(line)) != Some("fn main() {") {
        return None;
    }
    let mut body = lines.peekable();
    body.next_if(|line| diagnostic(line));
    let (_, standard) = MAIN.split_once("fn main() {")?;
    body.eq(standard.lines().map(str::trim).filter(code)).then_some(main)
}

/// Pin the exact copy before telling a foreground Cargo that it can replace the file in target.
pub fn prepare(output: &Output, entry: Option<&Path>) -> Option<launch::Program> {
    if !output.success {
        return None;
    }
    let mut programs = output.messages.iter().filter_map(compile::program);
    let built = programs.next()?;
    if programs.next().is_some() {
        return None;
    }
    let program = launch::program(&built).ok()?;
    let main = entry?;
    let engine = output.messages.iter().any(|m| m["target"]["name"] == "agentengine_game");
    let target = output
        .messages
        .iter()
        .any(|m| m["executable"].as_str() == built.exe.to_str() && m["target"]["src_path"].as_str() == main.to_str());
    (engine && target && main == built.root.join("src/main.rs")).then_some(program)
}

pub fn start(root: &Path, program: launch::Program, active: &dyn Fn() -> bool) {
    if !active() {
        return;
    }
    let mut command = Command::new(&program.path);
    command.args(["--help", "--agentengine-warm"]).current_dir(root).env_remove("CARGO_MANIFEST_DIR");
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    process::detach(&mut command);
    let began = Instant::now();
    let Ok(mut child) = command.spawn() else { return };
    while matches!(child.try_wait(), Ok(None)) && active() && began.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    if matches!(child.try_wait(), Ok(None)) {
        process::end_group(child.id());
        let _ = child.kill();
        let _ = child.wait();
    }
    // Keep the program's shared lock until the child is done.
    drop(program);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_message_can_only_print_known_values() {
        assert!(diagnostic(r#"eprintln!("starting");"#));
        assert!(diagnostic(
            r#"eprintln!("{} at {}", std::process::id(), std::time::UNIX_EPOCH.elapsed().unwrap().as_secs_f64());"#
        ));
        assert!(!diagnostic(r#"eprintln!("starting {}", side_effect());"#));
        assert!(!diagnostic(r#"eprintln!("{value}");"#));
        assert!(!diagnostic(r#"eprintln!("hi"); side_effect();"#));
        assert!(!declaration("mod agentengine_game;"));
        assert!(!declaration("mod a; use b as std;"));
    }

    #[test]
    fn only_a_standard_entry_point_is_started_and_it_uses_the_kept_program() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let exe = root.join("test");
        let main = root.join("src/main.rs");
        fs::create_dir(root.join("src")).unwrap();
        fs::write(&exe, "#!/bin/sh\necho \"$0 $*\" > called\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let mut output = Output {
            success: true,
            messages: vec![json!({
                "executable":exe, "manifest_path":root.join("Cargo.toml"),
                "target":{"name":"test", "kind":["bin"], "src_path":main}
            })],
            errors: String::new(),
            text: String::new(),
        };
        fs::write(&main, MAIN).unwrap();
        assert!(prepare(&output, entry(root).as_deref()).is_none());
        output.messages.push(json!({"target":{"name":"agentengine_game"}}));
        fs::write(&main, "fn main() {\n    custom();\n    agentengine_game::run::<state::State>();\n}").unwrap();
        assert!(prepare(&output, entry(root).as_deref()).is_none());
        fs::write(&main, "fn main() {\n    agentengine_game::run::<state::State>();\n}").unwrap();
        let old = entry(root);
        fs::write(&main, MAIN.replace("fn main() {", "fn main() {\n    eprintln!(\"hi\");")).unwrap();
        assert!(prepare(&output, old.as_deref()).is_none());
        start(root, prepare(&output, entry(root).as_deref()).unwrap(), &|| false);
        assert!(!root.join("called").exists());
        let program = prepare(&output, entry(root).as_deref()).unwrap();
        let path = program.path.clone();
        // Foreground Cargo may replace its program as soon as this copy is ready.
        fs::write(&exe, "#!/bin/sh\necho wrong > called\n").unwrap();
        start(root, program, &|| true);
        let called = fs::read_to_string(root.join("called")).unwrap();
        assert_eq!(called, format!("{} --help --agentengine-warm\n", path.display()));
    }
}
