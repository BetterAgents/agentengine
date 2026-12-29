//! Cargo knows which programs to run, and the arguments, folder and environment of each.
//! Its runner writes to a pipe that the gate reads. No environment is left in a file.
use crate::{Options, code, run};
use agentengine_core::{Fault, Result, closest};
use agentengine_turns::{Line, Turn};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub const RECORD: &str = "AGENTENGINE_GATE_RECORD";

#[derive(Serialize, Deserialize)]
#[cfg_attr(test, derive(Default))]
pub struct Call {
    pub program: PathBuf,
    args: Vec<OsString>,
    folder: PathBuf,
    env: Vec<(OsString, OsString)>,
}

#[cfg_attr(test, derive(Default))]
pub struct Test {
    pub name: String,
    pub draws: bool,
    pub call: Call,
}

impl Call {
    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&self.args).current_dir(&self.folder).env_clear();
        command.envs(self.env.iter().map(|(key, value)| (key, value)));
        command
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.env.iter().find(|(key, _)| key == name).and_then(|(_, value)| value.to_str())
    }

    fn package(&self) -> Result<&str> {
        self.get("CARGO_PKG_NAME").ok_or_else(|| discovery("Cargo did not name the package"))
    }
}

pub fn record(mut args: impl Iterator<Item = OsString>) -> Result<i32> {
    let program = args.next().ok_or_else(|| discovery("Cargo did not name the test program"))?;
    let call = Call {
        program: program.into(),
        args: args.collect(),
        folder: std::env::current_dir()?,
        env: std::env::vars_os().filter(|(key, _)| key != RECORD).collect(),
    };
    let mut record = serde_json::to_vec(&call).map_err(discovery)?;
    record.push(b'\n');
    io::stdout().write_all(&record)?;
    Ok(0)
}

fn discovery(cause: impl std::fmt::Display) -> Fault {
    Fault::new(format!("cannot identify Cargo's test programs: {cause}"))
        .fix("use the pinned toolchain and try `cargo test --workspace`")
}

fn launch(error: io::Error) -> Fault {
    Fault::new(format!("could not run cargo: {error}")).fix("check `cargo --version` in the workspace")
}

fn cargo(turn: Option<&Turn>) -> Command {
    let mut command = Command::new("cargo");
    if let Some(turn) = turn {
        turn.equip(&mut command);
    }
    command
}

impl Options {
    fn test(&self, turn: Option<&Turn>) -> Command {
        let mut command = cargo(turn);
        command.arg("test");
        if self.packages.is_empty() {
            command.arg("--workspace");
        }
        for package in &self.packages {
            command.args(["-p", package]);
        }
        command
    }
}

pub fn test(options: &Options, line: Option<&Line>, turn: Option<&Turn>) -> Result<i32> {
    let built = options
        .test(turn)
        .args(["--no-run", "--message-format=json-render-diagnostics"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(launch)?;
    if !built.status.success() {
        return Ok(code(built.status));
    }
    // An array keeps a path with spaces together. This setting applies only to this Cargo invocation,
    // so tests that start another cargo inherit the original runner, including 'turn --tests'.
    let runner = serde_json::to_string(&(std::env::current_exe()?, "--record")).map_err(discovery)?;
    let config = format!("target.{}.runner={runner}", env!("GATE_TARGET"));
    let mut args = vec![OsString::from("--")];
    args.extend(options.list.then(|| "--list".into()));
    args.extend(options.args.iter().cloned());
    let recorded = options
        .test(turn)
        .args(["--tests", "--config", &config])
        .args(&args)
        .env(RECORD, "1")
        .output()
        .map_err(launch)?;
    if !recorded.status.success() {
        io::stderr().write_all(&recorded.stderr)?;
        return Ok(code(recorded.status));
    }
    let tests = identify(&built.stdout, &recorded.stdout)?;
    let metadata = cargo(turn)
        .args(["metadata", "--no-deps", "--format-version=1"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(launch)?;
    if !metadata.status.success() {
        return Ok(code(metadata.status));
    }
    let docs = documentation(options, turn, &metadata.stdout)?;
    let result = run::programs(&tests, line, options.list)?;
    if let Some(mut docs) = docs {
        let status = docs.args(["--doc", "--no-fail-fast"]).args(args).status().map_err(launch)?;
        if result == 0 {
            return Ok(code(status));
        }
    }
    Ok(result)
}

/// An explicit --doc overrides doctest = false, even in a workspace. Keep binary packages in
/// the selection too, so dependencies still get the features they bring to a normal test run.
fn documentation(options: &Options, turn: Option<&Turn>, metadata: &[u8]) -> Result<Option<Command>> {
    #[derive(Deserialize)]
    struct Workspace {
        packages: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        targets: Vec<Target>,
    }
    #[derive(Deserialize)]
    struct Target {
        kind: Vec<String>,
        doctest: bool,
    }
    let workspace: Workspace = serde_json::from_slice(metadata).map_err(discovery)?;
    // Cargo also accepts patterns and version specifiers. Do not run a partial set of docs for those.
    for name in &options.packages {
        if !workspace.packages.iter().any(|package| &package.name == name) {
            let names = workspace.packages.iter().map(|package| package.name.as_str());
            return Err(
                Fault::new(format!("expected the name of one package for -p, got `{name}`")).fix(closest(name, names))
            );
        }
    }
    let mut selected = Options::default();
    let mut any = false;
    for package in workspace.packages {
        if !options.packages.is_empty() && !options.packages.contains(&package.name) {
            continue;
        }
        let library = |target: &Target| target.kind.iter().any(|kind| kind.ends_with("lib") || kind == "proc-macro");
        let docs = package.targets.iter().any(|target| target.doctest);
        if docs || !package.targets.iter().any(library) {
            selected.packages.push(package.name);
        }
        any |= docs;
    }
    Ok(any.then(|| selected.test(turn)))
}

/// Check the runner's list against --no-run. In particular, a missing runner, changed source or a
/// dropped example with test = true must never turn a partial run into a pass.
fn identify(built: &[u8], recorded: &[u8]) -> Result<Vec<Test>> {
    let mut wanted = BTreeMap::new();
    for artifact in serde_json::Deserializer::from_slice(built).into_iter::<Value>() {
        let item = artifact.map_err(discovery)?;
        if item["profile"]["test"] != true {
            continue;
        }
        if let Some(file) = item["executable"].as_str() {
            let target = &item["target"];
            let kind = target["kind"][0].as_str().ok_or_else(|| discovery("missing target kind"))?;
            let name = target["name"].as_str().ok_or_else(|| discovery("missing target name"))?;
            wanted.insert(PathBuf::from(file), format!("{kind}/{name}"));
        }
    }
    let mut tests = Vec::new();
    for record in serde_json::Deserializer::from_slice(recorded).into_iter::<Call>() {
        let call = record.map_err(discovery)?;
        let target = wanted
            .remove(&call.program)
            .ok_or_else(|| discovery(format!("unexpected program {}", call.program.display())))?;
        let package = call.package()?;
        let name = format!("{package}/{target}");
        tests.push(Test { name, draws: draws(package), call });
    }
    if let Some(file) = wanted.keys().next() {
        return Err(discovery(format!("missing program {}", file.display())));
    }
    Ok(tests)
}

/// Count unknown packages as drawing too. In particular, CLI tests start games that take pictures.
pub fn draws(package: &str) -> bool {
    const WITHOUT_CARD: &[&str] = &[
        "animation",
        "assets",
        "audio",
        "canvas",
        "core",
        "gate",
        "land",
        "nav",
        "net",
        "physics",
        "platform",
        "reflect",
        "reflect-derive",
        "remote",
        "scene",
        "sim",
        "testkit",
        "turns",
        "ui",
        "video",
        "world",
    ];
    package.strip_prefix("agentengine-").is_none_or(|name| !WITHOUT_CARD.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_missing_or_extra_program_can_pass() {
        let built = br#"{"profile":{"test":true},"executable":"tiny","target":{"name":"tiny","kind":["example"]}}"#;
        let call =
            Call { program: "tiny".into(), env: vec![("CARGO_PKG_NAME".into(), "sample".into())], ..Call::default() };
        let record = serde_json::to_vec(&call).unwrap();
        assert_eq!(identify(built, &record).unwrap()[0].name, "sample/example/tiny");
        assert!(identify(built, b"").is_err());
        assert!(identify(b"", &record).is_err());
        assert!(identify(built, &record.repeat(2)).is_err());
    }

    #[test]
    fn a_new_package_and_one_that_starts_a_game_count_as_drawing() {
        for name in ["agentengine-cli", "kits", "recipes", "agentengine-game", "agentengine-new"] {
            assert!(draws(name), "{name}");
        }
        assert!(!draws("agentengine-core"));
    }
}
