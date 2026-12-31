//! While developing on a Mac, the engine of a game is a library beside its program, see `crates/shared`. An edit then
//! links the game alone, and macOS checks a small new program instead of a large one.
//!
//! Only cargo gets other words. What somebody has asked for stays as it was in records, errors and builds on save.
#[cfg(target_os = "macos")]
mod beside;
#[cfg(all(test, target_os = "macos"))]
pub use beside::small;
#[cfg(target_os = "macos")]
pub use beside::{LIBRARY, is_ours, is_whole, needs, patient, stamp};

#[cfg(target_os = "macos")]
use crate::compile::Built;
use crate::kept;
use crate::new::MAIN;
#[cfg(target_os = "macos")]
use crate::problem::Result;
use crate::problem::{Kind, Problem};
use std::fs;
use std::path::{Path, PathBuf};

const CRATE: &str = "agentengine-shared";
const FEATURE: &str = "shared";
/// The line in `main` that ends a program whose library is of another build. Without it there is no library.
pub const LINES: [&str; 2] = ["#[cfg(feature = \"shared\")]", "agentengine_shared::same();"];

/// What cargo gets in place of `args`, if they build one program while developing.
pub fn words(folder: &Path, args: &[&str]) -> Option<Vec<String>> {
    let program = program(folder, args)?;
    let mut words = vec!["rustc".to_owned()];
    words.extend(args[1..].iter().map(|word| (*word).to_owned()));
    if !args.contains(&"--bin") {
        words.extend(["--bin".to_owned(), program]);
    }
    // The program looks for the library beside itself, wherever somebody copies both. `build` has no such option.
    words.extend(["--features", FEATURE, "--", "-C", "link-arg=-Wl,-rpath,@loader_path"].map(str::to_owned));
    Some(words)
}

/// What to build beside the program itself, for the tests and `check`. The program would otherwise be built twice, with
/// the library and without it.
pub fn others(folder: &Path, target: &[&str]) -> &'static [&'static str] {
    let args: Vec<&str> = ["build"].into_iter().chain(target.iter().copied()).collect();
    if program(folder, &args).is_some() { &["--tests", "--examples", "--benches"] } else { &["--all-targets"] }
}

/// The program that these words build, if it takes the library.
pub fn program(folder: &Path, args: &[&str]) -> Option<String> {
    let off = std::env::var_os("AGENTENGINE_SHARED").is_some_and(|value| value == "off");
    if !cfg!(target_os = "macos") || off {
        return None;
    }
    chosen(folder, args)
}

/// Remembers that the last build of this game had a voice.
fn voice(root: &Path) -> PathBuf {
    root.join(".x").join("tool").join("voice")
}

/// Whether to build this again. A game with a voice stays one file, because `launch` gives it no folder where the
/// library could lie. Only a whole build tells whether it has one. The next build knows it before.
#[cfg(target_os = "macos")]
pub fn must_be_one_file(programs: &[Built]) -> Result<bool> {
    let mut again = false;
    for built in programs {
        let note = voice(&built.root);
        if !built.voice {
            // Without it the next build only takes longer, and with it that one looks again.
            let _ = fs::remove_file(note);
        } else if !patient(|| needs(&built.exe, &built.root)).map_err(|e| Problem::file(&built.exe, &e))?.is_empty() {
            crate::games::folder(&built.root, "tool")?;
            fs::write(&note, "").map_err(|e| Problem::file(&note, &e))?;
            again = true;
        }
    }
    Ok(again)
}

fn chosen(folder: &Path, args: &[&str]) -> Option<String> {
    let (mut wanted, mut features) = (None, vec!["default".to_owned()]);
    let mut words = args.strip_prefix(&["build"])?.iter();
    while let Some(word) = words.next() {
        // All others are for another profile, package or kind of program, and stay as they are.
        match *word {
            "--bin" => wanted = Some(*words.next()?),
            "--features" => features.extend(words.next()?.split([',', ' ']).map(str::to_owned)),
            "--no-default-features" => features.retain(|one| one != "default"),
            _ => return None,
        }
    }
    let root = folder.ancestors().find(|folder| folder.join("Cargo.toml").is_file())?;
    let manifest: toml::Table = fs::read_to_string(root.join("Cargo.toml")).ok()?.parse().ok()?;
    let own = manifest.get("features")?.as_table()?;
    let list = |name: &str| own.get(name).and_then(toml::Value::as_array).into_iter().flatten();
    if !list(FEATURE).any(|part| part.as_str().and_then(|part| part.strip_prefix("dep:")) == Some(CRATE)) {
        return None;
    }
    if voice(root).exists() {
        return None;
    }
    // The library of Rust can only unwind, and the compiler refuses to link it with such a program.
    if aborts(root) {
        return None;
    }
    // From the top of a workspace cargo can build others than the package there.
    if manifest.get("workspace").is_some_and(|all| all.get("default-members").is_some()) {
        return None;
    }
    let mut at = 0;
    while let Some(name) = features.get(at).cloned() {
        if name == "packaged" || name.ends_with("/packaged") {
            return None;
        }
        let more = list(&name).filter_map(toml::Value::as_str).map(str::to_owned);
        let more: Vec<String> = more.filter(|one| !features.contains(one)).collect();
        features.extend(more);
        at += 1;
    }
    let programs = programs(root, &manifest)?;
    let (name, file) = match wanted {
        Some(wanted) => programs.into_iter().find(|(name, _)| name == wanted)?,
        None if programs.len() == 1 => programs.into_iter().next()?,
        None => return None,
    };
    let code = fs::read_to_string(root.join(file)).ok()?;
    // The engine in the library would go on with the allocator of Rust, and without a word.
    let allocates = code.contains("#[global_allocator]");
    (guarded(&code) && !allocates && !kept::is_for_another(root)).then_some(name)
}

/// Whether a panic ends the program at once in builds while developing. Profiles count at the top of a workspace.
fn aborts(root: &Path) -> bool {
    let is = |panic: &str| panic == "abort";
    if let Ok(own) = std::env::var("CARGO_PROFILE_DEV_PANIC") {
        return is(&own);
    }
    let top = kept::root(root).unwrap_or_else(|| root.to_owned());
    let text = fs::read_to_string(top.join("Cargo.toml")).unwrap_or_default();
    let manifest: toml::Table = text.parse().unwrap_or_default();
    let dev = manifest.get("profile").and_then(|all| all.get("dev"));
    dev.and_then(|dev| dev.get("panic")).and_then(toml::Value::as_str).is_some_and(is)
}

/// Whether `main` compares both before it does anything else. Only what `new` writes there may come first, and a print.
fn guarded(code: &str) -> bool {
    let lines = |code| str::lines(code).map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("//"));
    let mut own = lines(code).skip_while(|line| *line != "fn main() {").skip(1).peekable();
    while own.next_if(|line| diagnostic(line)).is_some() {}
    let mut usual = lines(MAIN).skip_while(|line| *line != "fn main() {").skip(1).take_while(|line| *line != LINES[0]);
    if own.peek() != Some(&LINES[0]) && !usual.all(|line| own.next() == Some(line)) {
        return false;
    }
    own.next() == Some(LINES[0]) && own.next() == Some(LINES[1])
}

/// A literal diagnostic may include the time or the process number, but no calls to game code,
/// even inside an argument to eprintln!. Unknown expressions do not pass.
pub fn diagnostic(line: &str) -> bool {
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

/// The names of all programs of a package and the files where they begin, as cargo finds them.
fn programs(root: &Path, manifest: &toml::Table) -> Option<Vec<(String, PathBuf)>> {
    let package = manifest.get("package")?;
    let name = package.get("name")?.as_str()?;
    let main = PathBuf::from("src/main.rs");
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for one in manifest.get("bin").and_then(toml::Value::as_array).into_iter().flatten() {
        let own = one.get("name")?.as_str()?;
        let usual = [format!("src/bin/{own}.rs"), format!("src/bin/{own}/main.rs")].map(PathBuf::from);
        let file = match one.get("path").and_then(toml::Value::as_str) {
            Some(path) => path.into(),
            None => usual.into_iter().find(|file| root.join(file).is_file()).unwrap_or_else(|| main.clone()),
        };
        found.push((own.to_owned(), file));
    }
    if package.get("autobins").and_then(toml::Value::as_bool) == Some(false) {
        return Some(found);
    }
    let mut usual = vec![(name.to_owned(), main)];
    for entry in fs::read_dir(root.join("src/bin")).into_iter().flatten().flatten() {
        let file = Path::new("src/bin").join(entry.file_name());
        let name = file.file_stem()?.to_str()?.to_owned();
        if file.extension().is_some_and(|end| end == "rs") {
            usual.push((name, file));
        } else {
            usual.push((name, file.join("main.rs")));
        }
    }
    for (name, file) in usual {
        if root.join(&file).is_file() && !found.iter().any(|(own, path)| *own == name || *path == file) {
            found.push((name, file));
        }
    }
    Some(found)
}

/// What is wrong when macOS could not even begin with a program, from what it has printed.
pub fn unloadable(said: &str) -> Option<Problem> {
    let line = |start: &str| said.lines().find_map(|line| line.trim().strip_prefix(start).map(str::trim));
    let from = said.lines().find(|line| line.starts_with("dyld["))?;
    let (_, what) = from.split_once("]: ")?;
    let short = |path: &str| path.rsplit('/').next().unwrap_or(path).to_owned();
    let cause = if let Some(path) = what.strip_prefix("Library not loaded: ") {
        format!("macOS does not find {}, a library of the program", short(path))
    } else if let Some(name) = what.strip_prefix("Symbol not found: ") {
        let library = line("Expected in:").map_or_else(|| "a library".into(), short);
        format!("{library} is of another build than the program: it has no `{name}`")
    } else {
        format!("macOS cannot load the program: {what}")
    };
    let ours = said.contains("libagentengine_shared.dylib") || said.contains("libstd-");
    let fix = if ours && said.contains("no LC_RPATH") {
        "`agentengine` switches the feature `shared` on by itself, and only then the program finds its library. Leave it \
         out of `--features` and of `default` in Cargo.toml, and name the features instead of `--all-features`"
    } else if ours {
        "call the same again, which builds and copies both. With `AGENTENGINE_SHARED=off` the engine is in the program"
    } else {
        "install it, or leave out the crate that needs it"
    };
    Some(Problem::new(Kind::Lost, cause).fix(fix))
}

/// Whether the engine in this folder has the crate. An older one does not.
pub fn is_in(engine: &Path) -> bool {
    engine.join("crates/shared/Cargo.toml").is_file()
}

/// The lines that a game lacks to be built faster, for `doctor`. `None` when it has all, or cannot have them.
pub fn lacks(root: &Path, manifest: &toml::Table) -> Option<String> {
    let game = manifest.get("dependencies")?.get("agentengine-game")?;
    let text = |key: &str| game.get(key).and_then(toml::Value::as_str);
    let from = if let Some(path) = text("path") {
        let crates = Path::new(path).parent()?;
        let path = crates.join("shared");
        is_in(root.join(crates).parent()?).then(|| format!("path = {:?}", path.to_string_lossy().replace('\\', "/")))?
    } else {
        let url = text("git")?;
        let more = ["rev", "tag", "branch"].iter().find_map(|key| Some(format!(", {key} = {:?}", text(key)?)));
        format!("git = {url:?}{}", more.unwrap_or_default())
    };
    let mut lines = Vec::new();
    if manifest.get("features").and_then(|all| all.get(FEATURE)).is_none() {
        lines.push(format!("{FEATURE} = [\"dep:{CRATE}\"]    below [features] in Cargo.toml"));
    }
    if manifest.get("dependencies").and_then(|all| all.get(CRATE)).is_none() {
        lines.push(format!("{CRATE} = {{ {from}, optional = true }}    below [dependencies] in Cargo.toml"));
    }
    for (name, file) in programs(root, manifest).into_iter().flatten() {
        let code = fs::read_to_string(root.join(&file)).unwrap_or_default();
        let starts = ["agentengine_game::run", "agentengine_game::net::run", "agentengine_game::net::lobby"];
        if starts.iter().any(|start| code.contains(start)) && !LINES.iter().all(|line| code.contains(line)) {
            let [guard, call] = LINES;
            let place = file.display();
            lines.push(format!("{guard} {call}    in two lines, as the first of `main` in {place} of {name}"));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n  "))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = "[package]\nname = \"ship\"\n[features]\ndefault = [\"agent\"]\nagent = []\n\
        shared = [\"dep:agentengine-shared\"]\npackaged = [\"agentengine-game/packaged\"]\nplayers = [\"packaged\"]\n";
    const MAIN: &str =
        "mod state;\nfn main() {\n    #[cfg(feature = \"shared\")]\n    agentengine_shared::same();\n}\n";

    fn game(manifest: &str, files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (file, text) in [("Cargo.toml", manifest)].iter().chain(files) {
            let file = folder.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        folder
    }

    #[test]
    fn only_the_one_program_of_a_build_while_developing_takes_the_library() {
        let folder = game(MANIFEST, &[("src/main.rs", MAIN)]);
        let has = |words: &str| chosen(folder.path(), &words.split(' ').collect::<Vec<_>>()).is_some();
        for words in ["build", "build --bin ship", "build --features fast", "build --no-default-features"] {
            assert!(has(words), "{words}");
        }
        for words in [
            "test",
            "build --all-targets",
            "build --release",
            "build --profile measure",
            "build --profile dev",
            "build --all-features",
            "build --features packaged",
            "build --features fast,players",
            "build --example level",
            "build --bin other",
            "build -p ship",
            "build --package ship",
        ] {
            assert!(!has(words), "{words}");
        }
        assert!(chosen(&folder.path().join("src"), &["build"]).is_some());
    }

    #[test]
    fn a_game_without_the_lines_or_with_many_programs_stays_one_file() {
        let has = |manifest: &str, files: &[(&str, &str)], words: &str| {
            chosen(game(manifest, files).path(), &words.split(' ').collect::<Vec<_>>())
        };
        let main = ("src/main.rs", MAIN);
        assert_eq!(has(MANIFEST, &[main], "build").as_deref(), Some("ship"));
        assert_eq!(has(&MANIFEST.replace("shared", "faster"), &[main], "build"), None);
        assert_eq!(
            has(MANIFEST, &[("src/main.rs", "fn main() {\n    // agentengine_shared::same();\n}")], "build"),
            None
        );
        let bare = "use agentengine_shared as _;\nfn main() {}\n";
        assert_eq!(has(MANIFEST, &[("src/main.rs", bare)], "build"), None);
        assert!(has(MANIFEST, &[("src/main.rs", crate::new::MAIN)], "build").is_some());
        // Nothing of the engine may run before both are compared.
        for (first, fine) in
            [("eprintln!(\"hi\");", true), ("state::begin();", false), ("eprintln!(\"{}\", a());", false)]
        {
            for main in [MAIN, crate::new::MAIN] {
                let main = main.replace("fn main() {", &format!("fn main() {{\n    {first}"));
                assert_eq!(has(MANIFEST, &[("src/main.rs", &main)], "build").is_some(), fine, "{main}");
            }
        }
        assert_eq!(has(&format!("{MANIFEST}[workspace]\ndefault-members = [\"a\"]\n"), &[main], "build"), None);
        assert_eq!(has("[workspace]\nmembers = [\"a\"]\n", &[], "build"), None);
        assert_eq!(has(&format!("{MANIFEST}[profile.dev]\npanic = \"abort\"\n"), &[main], "build"), None);
        assert!(has(&format!("{MANIFEST}[profile.dev]\npanic = \"unwind\"\n"), &[main], "build").is_some());
        let own = format!("#[global_allocator]\nstatic OWN: System = System;\n{MAIN}");
        assert_eq!(has(MANIFEST, &[("src/main.rs", &own)], "build"), None);
        // A library beside the program changes nothing.
        assert!(has(MANIFEST, &[main, ("src/lib.rs", "")], "build").is_some());
        let two = [main, ("src/bin/tool/main.rs", "fn main() {}")];
        assert_eq!(has(MANIFEST, &two, "build"), None);
        assert_eq!(has(MANIFEST, &two, "build --bin ship").as_deref(), Some("ship"));
        assert_eq!(has(MANIFEST, &two, "build --bin tool"), None);
        let named = format!("{MANIFEST}[[bin]]\nname = \"boat\"\npath = \"src/main.rs\"\n");
        assert_eq!(has(&named, &[main], "build").as_deref(), Some("boat"));
        assert_eq!(has(&named, &[main, ("src/bin/tool.rs", "")], "build"), None);
        let named = named.replace("name = \"ship\"", "name = \"ship\"\nautobins = false");
        assert_eq!(has(&named, &[main, ("src/bin/tool.rs", "")], "build").as_deref(), Some("boat"));
    }

    #[test]
    fn cargo_gets_all_words_of_the_user_and_the_place_of_the_library() {
        let folder = game(MANIFEST, &[("src/main.rs", MAIN)]);
        let get = |args: &[&str]| words(folder.path(), args).map(|words| words.join(" "));
        if !cfg!(target_os = "macos") {
            assert_eq!(get(&["build"]), None);
            return;
        }
        let end = "--features shared -- -C link-arg=-Wl,-rpath,@loader_path";
        assert_eq!(get(&["build"]), Some(format!("rustc --bin ship {end}")));
        let args = ["build", "--bin", "ship", "--features", "fast"];
        assert_eq!(get(&args), Some(format!("rustc --bin ship --features fast {end}")));
        assert_eq!(get(&["build", "--release"]), None);
        assert_eq!(others(folder.path(), &[]), ["--tests", "--examples", "--benches"]);
        assert_eq!(others(folder.path(), &["--release"]), ["--all-targets"]);
    }

    #[test]
    fn what_macos_says_becomes_a_problem() {
        let gone = "dyld[41]: Library not loaded: @rpath/libagentengine_shared.dylib\n  Referenced from: <0> /a/ship\n  \
            Reason: tried: '/a/libagentengine_shared.dylib' (no such file)\n";
        let problem = unloadable(gone).unwrap();
        assert_eq!(problem.cause, "macOS does not find libagentengine_shared.dylib, a library of the program");
        assert!(problem.fix.contains("AGENTENGINE_SHARED=off"));
        // Somebody else has switched the feature on, and the same call would do that again.
        let problem =
            unloadable(&gone.replace("tried: '/a/libagentengine_shared.dylib' (no such file)", "no LC_RPATH's found"));
        let fix = problem.unwrap().fix;
        assert!(fix.contains("--all-features") && !fix.contains("the same again"), "{fix}");
        let other = "dyld[41]: Symbol not found: __RNv4ship3run\n  Referenced from: <0> /a/ship\n  \
            Expected in:     <1> /a/libagentengine_shared.dylib\n";
        let problem = unloadable(other).unwrap();
        assert_eq!(
            problem.cause,
            "libagentengine_shared.dylib is of another build than the program: it has no `__RNv4ship3run`"
        );
        let foreign = unloadable("words\ndyld[41]: Library not loaded: /opt/lib/libsteam.dylib\n").unwrap();
        assert!(foreign.cause.contains("libsteam.dylib") && !foreign.fix.contains("SHARED"));
        assert!(unloadable("thread 'main' panicked").is_none());
    }

    #[test]
    fn an_older_game_hears_which_lines_it_lacks() {
        let old = "[package]\nname = \"ship\"\n[features]\nagent = []\n[dependencies]\nagentengine-game = { PLACE }\n";
        let main = "fn main() {\n    agentengine_game::run::<state::State>();\n}\n";
        let lacks = |place: &str, main: &str| {
            let text = old.replace("PLACE", place);
            let folder = game(&text, &[("src/main.rs", main), ("engine/crates/shared/Cargo.toml", "")]);
            lacks(folder.path(), &text.parse().unwrap())
        };
        let said = lacks("path = \"engine/crates/game\"", main).unwrap();
        assert!(said.contains("agentengine-shared = { path = \"engine/crates/shared\", optional = true }"), "{said}");
        assert!(said.contains("shared = [\"dep:agentengine-shared\"]") && said.contains("src/main.rs"), "{said}");
        let said = lacks("git = \"https://a/b\", rev = \"12\"", main).unwrap();
        assert!(said.contains("{ git = \"https://a/b\", rev = \"12\", optional = true }"), "{said}");
        let said = lacks("path = \"engine/crates/game\"", &main.replace("::run", "::net::lobby")).unwrap();
        assert!(said.contains("src/main.rs"), "{said}");
        assert_eq!(lacks("path = \"older/crates/game\"", main), None);
        assert_eq!(lacks("workspace = true", main), None);
        let whole = game(
            &format!("{MANIFEST}[dependencies]\nagentengine-game = {{ git = \"a\" }}\nagentengine-shared = \"1\"\n"),
            &[("src/main.rs", MAIN)],
        );
        let manifest = fs::read_to_string(whole.path().join("Cargo.toml")).unwrap().parse().unwrap();
        assert_eq!(super::lacks(whole.path(), &manifest), None);
    }
}
