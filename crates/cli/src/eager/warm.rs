//! Pay for macOS's first launch without starting a second game. A program that only speaks
//! agentengine-remote need not implement --help at all, and might open a window or save a game.
use super::{Output, compile, launch, process};
use std::fs;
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
    if line.starts_with("#[cfg(") && line.ends_with(")]") {
        return true;
    }
    let Some(name) = line.strip_prefix("mod ").and_then(|rest| rest.strip_suffix(';')) else { return false };
    !matches!(name, "std" | "agentengine_game") && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Only the standard game entry point. It checks --help before opening a player, a socket or a
/// window. Allow a diagnostic at entry. Skip custom programs, including multiplayer lobbies.
fn supports_help(built: &compile::Built, output: &Output) -> bool {
    let main = built.root.join("src/main.rs");
    let engine = output.messages.iter().any(|m| m["target"]["name"] == "agentengine_game");
    let target = output
        .messages
        .iter()
        .any(|m| m["executable"].as_str() == built.exe.to_str() && m["target"]["src_path"].as_str() == main.to_str());
    if !engine || !target {
        return false;
    }
    let Ok(source) = fs::read_to_string(main) else { return false };
    let mut lines = source.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("//"));
    if lines.by_ref().find(|line| !declaration(line)) != Some("fn main() {") {
        return false;
    }
    let mut body = lines.peekable();
    body.next_if(|line| diagnostic(line));
    body.eq(["agentengine_game::run::<state::State>();", "}"])
}

pub fn prepare(built: &compile::Built, output: &Output, active: &dyn Fn() -> bool) {
    let Ok(program) = launch::program(built) else { return };
    if !supports_help(built, output) || !active() {
        return;
    }
    let mut command = Command::new(&program.path);
    command.arg("--help").current_dir(&built.root).env_remove("CARGO_MANIFEST_DIR");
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
        let built = compile::Built { exe, root: root.into(), name: "test".into(), warnings: 0 };
        let mut output = Output {
            success: true,
            messages: vec![json!({"executable":built.exe, "target":{"src_path":main}})],
            errors: String::new(),
            text: String::new(),
        };
        let standard = "fn main() {\n    agentengine_game::run::<state::State>();\n}";
        fs::write(&main, standard).unwrap();
        prepare(&built, &output, &|| true);
        assert!(!root.join("called").exists());
        output.messages.push(json!({"target":{"name":"agentengine_game"}}));
        fs::write(&main, "fn main() {\n    custom();\n    agentengine_game::run::<state::State>();\n}").unwrap();
        prepare(&built, &output, &|| true);
        assert!(!root.join("called").exists());
        fs::write(&main, standard).unwrap();
        prepare(&built, &output, &|| true);
        let called = fs::read_to_string(root.join("called")).unwrap();
        assert_eq!(called, format!("{} --help\n", launch::program(&built).unwrap().path.display()));
    }
}
