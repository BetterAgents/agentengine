//! Run Cargo's test programs side by side. Only for this repository.
mod cargo;
mod check;
mod plan;
mod run;

use agentengine_core::{Fault, Result, closest};
use agentengine_turns::{Line, inside};
use std::process::ExitStatus;

const HELP: &str = "agentengine-gate check [--full]
  Before a merge: check the last commit of this branch together with `main`, as far as its files reach.
  --full checks all of `main` and remembers that it passed. One for several merges is enough.

agentengine-gate quick
  Before a push: the format, clippy for the changed crates, and the few tests that most often fail on GitHub. It takes
  this folder as it is, with what is not committed.

agentengine-gate jobs BEFORE [--queue | --main] [--tested COMMIT]
  For GitHub: what the files since the commit BEFORE reach, as the outputs of a step.
  --queue leaves the tests of packages that only use a changed one to --main, which runs after the merge.
  --tested leaves out what the pull request has run with the same files, when it passed as COMMIT.

agentengine-gate [--list] [-p PACKAGE]...
  From the workspace root, run the tests of the workspace or the named packages.
  Cargo builds them first and runs the documentation tests last.
  --list passes --list to the same programs, as in cargo test --workspace -- --list.";

#[derive(Default)]
struct Options {
    packages: Vec<String>,
    list: bool,
}

fn main() {
    std::process::exit(match gate() {
        Ok(code) => code,
        Err(fault) => {
            eprintln!("{fault}");
            2
        }
    })
}

fn gate() -> Result<i32> {
    let mut words = std::env::args_os().skip(1);
    let mut options = Options::default();
    while let Some(word) = words.next() {
        match word.to_str() {
            Some("--record") if std::env::var_os(cargo::RECORD).is_some() => return cargo::record(words),
            Some("-h" | "--help") => {
                println!("{HELP}");
                return Ok(0);
            }
            Some("-p" | "--package") => {
                let name = words.next().and_then(|word| word.into_string().ok()).filter(|name| !name.starts_with('-'));
                options
                    .packages
                    .push(name.ok_or_else(|| Fault::new("missing package").fix("try -p agentengine-gate"))?);
            }
            Some("--list") => options.list = true,
            Some("jobs") => {
                let before = words.next().and_then(|word| word.into_string().ok());
                let before = before.ok_or_else(|| Fault::new("missing commit").fix("try `jobs HEAD^1`"))?;
                let (mut when, mut tested) = (plan::When::Branch, None);
                while let Some(word) = words.next() {
                    match word.to_string_lossy().as_ref() {
                        "--queue" => when = plan::When::Queue,
                        "--main" => when = plan::When::Main,
                        "--tested" => {
                            let commit = words.next().and_then(|word| word.into_string().ok());
                            let commit = commit.filter(|commit| !commit.is_empty());
                            tested = Some(commit.ok_or_else(|| Fault::new("missing commit").fix("see `--help`"))?);
                        }
                        word => return Err(Fault::new(format!("`jobs` cannot use `{word}`")).fix("see `--help`")),
                    }
                }
                return check::jobs(&before, when, tested.as_deref());
            }
            Some("quick") => return check::quick(),
            Some("check") => {
                return match words.next().as_ref().map(|word| word.to_string_lossy()) {
                    None => check::run(false),
                    Some(word) if word == "--full" => check::run(true),
                    Some(word) => Err(Fault::new(format!("`check` has no option `{word}`")).fix("try `check --full`")),
                };
            }
            _ => {
                let word = word.to_string_lossy();
                let fix = closest(&word, ["check", "quick", "jobs", "--list", "--help", "--package", "-p"].into_iter());
                return Err(Fault::new(format!("no option `{word}`")).fix(fix));
            }
        }
    }
    let _active = agentengine_turns::using(&std::env::current_dir()?)?;
    let line = Line::here();
    let turn = if let Some(line) = line.as_ref().filter(|_| !inside()) {
        let mut told = false;
        line.long("agentengine-gate", |_| {
            if !std::mem::replace(&mut told, true) {
                eprintln!("Waiting for a long turn");
            }
            true
        })
        .map_err(|e| Fault::new(format!("cannot take a turn: {e}")).fix("check the folder of agentengine-turns"))?
    } else {
        None
    };
    cargo::test(&options, line.as_ref(), turn.as_ref())
}

fn code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}
