//! A program and the library of the engine beside it. A small library stands for the engine, with the real code of
//! `crates/shared` around it. The numbers that the game prints lie in a struct of the engine, so the program shows
//! wrong ones with the library of another build.
use crate::helper::{CRATES, Project, copy, real, says, wait_until};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

const LIBRARY: &str = "libagentengine_shared.dylib";
const RIGHT: &str = "cooked 1 map, 2 cells, 3 groups, 4 bytes\n";

const ENGINE: &str = "
pub struct Counts { pub maps: u64, pub cells: u64, pub groups: u64, pub bytes: u64 }
#[inline(never)]
pub fn count() -> Counts { Counts { maps: 1, cells: 2, groups: 3, bytes: 4 } }
pub fn set() -> &'static str { option_env!(\"SHIP_PAINT\").unwrap_or(\"none\") }
";
const MAIN: &str = r#"fn main() {
    #[cfg(feature = "shared")]
    agentengine_shared::same();
    let now = engine::count();
    let (maps, cells, groups, bytes) = (now.maps, now.cells, now.groups, now.bytes);
    println!("{{\"maps\":{maps},\"cells\":{cells},\"groups\":{groups},\"bytes\":{bytes}}}");
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts() {
        assert_eq!(engine::count().maps, 1);
    }
}
"#;

/// Each test builds in a folder of its own. Cargo takes the small engines of two tests for the same one.
fn game(builds: &'static str) -> Project {
    let mut game = Project::empty();
    game.builds = builds;
    for folder in ["src", "engine/src", "library/src"] {
        fs::create_dir_all(game.root.join(folder)).unwrap();
    }
    game.write(
        "Cargo.toml",
        "[package]\nname = \"ship\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
         [features]\nshared = [\"dep:agentengine-shared\"]\nfast = [\"engine/fast\"]\n\
         [dependencies]\nengine = { path = \"engine\" }\n\
         agentengine-shared = { path = \"library\", optional = true }\n[workspace]\n[profile.dev]\nopt-level = 1\n",
    );
    game.write("src/main.rs", MAIN);
    let package = |name: &str| format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    game.write("engine/Cargo.toml", &(package("engine") + "[features]\nfast = []\n"));
    game.write("engine/src/lib.rs", ENGINE);
    let nonce = real(CRATES).join("reflect-derive").display().to_string();
    let needs = format!("engine = {{ path = \"../engine\" }}\nagentengine-reflect-derive = {{ path = {nonce:?} }}\n");
    let library = "[lib]\ncrate-type = [\"dylib\"]\n[dependencies]\n";
    game.write("library/Cargo.toml", &(package("agentengine-shared") + library + &needs));
    game.write("library/build.rs", include_str!("../../../shared/build.rs"));
    let code = include_str!("../../../shared/src/lib.rs");
    assert!(code.contains("use agentengine_game as _;"));
    game.write("library/src/lib.rs", &code.replace("agentengine_game", "engine"));
    game.lock();
    game
}

/// A field that only the engine sees moves the others.
fn private_field(game: &Project) {
    game.edit("engine/src/lib.rs", "pub struct Counts { ", "pub struct Counts { own: [u64; 2], ");
    game.edit("engine/src/lib.rs", "Counts { maps: 1", "Counts { own: [77; 2], maps: 1");
}

fn folders(folder: &Path) -> Vec<PathBuf> {
    let all = fs::read_dir(folder).into_iter().flatten().map(|entry| entry.unwrap().path());
    let mut all: Vec<_> = all.filter(|path| path.is_dir()).collect();
    all.sort();
    all
}

/// One in each folder of a build.
fn programs(game: &Project) -> Vec<PathBuf> {
    let builds = folders(&game.root.join(".x/bin/local.ship.development"));
    builds.iter().map(|build| build.join("Contents/MacOS/ship")).filter(|path| path.is_file()).collect()
}

fn libraries(game: &Project) -> Vec<PathBuf> {
    folders(&game.root.join(".x/bin/library"))
}

#[test]
fn an_edit_keeps_the_library_and_a_change_of_the_engine_brings_another() {
    let mut game = game("shared-edit");
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    let first = libraries(&game);
    let ([folder], [program]) = (&first[..], &programs(&game)[..]) else { panic!("{first:?}") };
    let inode = |folder: &Path| folder.join(LIBRARY).metadata().unwrap().ino();
    let before = inode(folder);
    // The program in the build starts by hand too.
    let hand = Command::new(game.root.join("target/debug/ship")).output().unwrap();
    assert!(hand.status.success(), "{}", String::from_utf8_lossy(&hand.stderr));

    // The next programs use the same library, which macOS has checked already.
    game.edit("src/main.rs", "let now", "let _hull = 1;\n    let now");
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    assert_eq!((libraries(&game), programs(&game).len()), (first.clone(), 2));
    assert!(programs(&game).iter().all(|program| inode(program.parent().unwrap()) == before));

    // The old programs keep theirs.
    private_field(&game);
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    let both = libraries(&game);
    assert_eq!((both.len(), programs(&game).len()), (2, 3));
    assert!(Command::new(program).output().unwrap().status.success());

    // Three programs stay, and a library goes with its last one. What an interrupted call has left goes too.
    fs::create_dir(game.root.join(".x/bin/library/5-6")).unwrap();
    fs::create_dir(game.root.join(".x/bin/.next-library")).unwrap();
    for i in 0..2 {
        game.edit("src/main.rs", "let now", &format!("let _hull{i} = 1;\n    let now"));
        assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    }
    assert_eq!((libraries(&game).len(), programs(&game).len()), (1, 3));
    assert!(!first[0].exists() && !game.root.join(".x/bin/library/5-6").exists());

    // One file, as others and older games have it.
    game.more.push(("AGENTENGINE_SHARED", "off".into()));
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    assert_eq!(programs(&game).iter().filter(|path| !path.with_file_name(LIBRARY).exists()).count(), 1);
    game.more.clear();
    assert_eq!(game.good(&["cook", "--far", "--release"]), RIGHT);
    assert!(!game.root.join("target/release").join(LIBRARY).exists());
}

/// Such a program lies beside others, where each would find the library of the last one.
#[test]
fn a_game_with_a_voice_is_one_file_however_it_is_turned_on() {
    let game = game("shared-voice");
    fs::create_dir_all(game.root.join("voice/src")).unwrap();
    game.write("voice/src/lib.rs", "");
    game.write(
        "voice/Cargo.toml",
        "[package]\nname = \"agentengine-voice\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    let voice = "[dependencies]\nagentengine-voice = { path = \"voice\", optional = true }";
    game.edit("Cargo.toml", "[dependencies]", voice);
    let flat =
        || fs::read_dir(game.root.join(".x/bin")).unwrap().filter(|e| e.as_ref().unwrap().path().is_file()).count();
    let with = || programs(&game).iter().filter(|path| path.with_file_name(LIBRARY).exists()).count();
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    assert_eq!((flat(), with()), (0, 1));
    // Only on the command line, so that no manifest tells. The second call knows it.
    for _ in 0..2 {
        assert_eq!(game.good(&["cook", "--far", "--features", "agentengine-voice"]), RIGHT);
        assert_eq!((flat(), with()), (1, 1));
    }
    // One build finds out that the voice has gone, and the next one has the library again.
    for (all, shared) in [(2, 1), (2, 1)] {
        assert_eq!(game.good(&["cook", "--far"]), RIGHT);
        assert_eq!((flat(), programs(&game).len(), with()), (1, all, shared));
    }
    // Without its notes it finds out again.
    fs::remove_dir_all(game.root.join(".x")).unwrap();
    assert_eq!(game.good(&["cook", "--far", "--features", "agentengine-voice"]), RIGHT);
    assert_eq!((flat(), programs(&game).len(), libraries(&game).len()), (1, 0, 0));
}

#[test]
fn a_mistake_is_told_with_the_words_of_the_user() {
    let game = game("shared-mistake");
    game.edit("src/main.rs", "#[cfg(test)]\nmod", "fn unused() {}\n\n#[cfg(test)]\nmod");
    // `unused` is only a mistake in the program, and `counts` only one in the tests.
    game.edit("src/main.rs", "fn counts() {", "fn counts() {\n        let counted = 1;");
    game.edit("src/main.rs", "assert_eq!(", "crate::unused();\n        assert_eq!(");
    let said = game.good(&["check", "--types"]);
    says(&said, &["unused variable", "`unused` is never used", "ok: the code compiles, 2 warnings"]);
    game.edit("src/main.rs", "let now = engine::count();", "let now = engine::counted();");
    let said = game.bad(5, &["cook", "--far"]);
    says(&said, &["1 error in the build", "error[E0425] src/main.rs:", "`counted`"]);
    assert!(!said.contains("rustc") && !said.contains("link-arg"), "{said}");
    assert_eq!(game.bad(5, &["check", "--types"]).matches("error[E0425]").count(), 1);
}

/// Cargo with the words that `agentengine` uses.
fn cargo(game: &Project, more: &[&str], env: &[(&str, &str)]) -> Command {
    let mut command = game.command(&[]);
    let environment: Vec<_> =
        command.get_envs().map(|(key, value)| (key.to_owned(), value.map(|v| v.to_owned()))).collect();
    command = Command::new("cargo");
    for (key, value) in environment {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    command.args(["rustc", "--quiet", "--bin", "ship", "--features", "shared"]).args(more);
    command.args(["--", "-C", "link-arg=-Wl,-rpath,@loader_path"]).envs(env.iter().copied());
    command.current_dir(&game.root).stdin(Stdio::null());
    command
}

fn build(game: &Project, more: &[&str], env: &[(&str, &str)]) {
    let out = cargo(game, more, env).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// What the program in this folder says, and whether it was good.
fn start(folder: &Path) -> (bool, String) {
    let out = Command::new(folder.join("ship")).output().unwrap();
    let said = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8(said).unwrap())
}

fn put(from: &Path, name: &str, to: &Path) {
    fs::create_dir_all(to).unwrap();
    // macOS remembers the signature of a file, and often ends a program at once that was written over another one.
    let _ = fs::remove_file(to.join(name));
    fs::copy(from.join(name), to.join(name)).unwrap();
}

#[test]
fn a_program_never_goes_on_with_the_library_of_another_build() {
    let game = game("shared-mixed");
    // Brings the library of Rust, which only cargo would find.
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    let debug = game.root.join("target/debug");
    let kept = game.root.with_file_name("pairs");
    let rust = fs::read_dir(&debug).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
    let rust = rust.into_iter().find(|name| name.starts_with("libstd-")).unwrap();
    let keep = |name: &str| ["ship", LIBRARY, &rust].map(|file| put(&debug, file, &kept.join(name)));
    build(&game, &[], &[]);
    keep("first");
    let manifest = fs::read_to_string(game.root.join("Cargo.toml")).unwrap();
    let profile = |text: &str| game.write("Cargo.toml", &manifest.replace("opt-level = 1\n", text));
    let cases: [(&str, &dyn Fn()); 9] = [
        ("a private field", &|| {
            private_field(&game);
            build(&game, &[], &[]);
            game.write("engine/src/lib.rs", ENGINE);
        }),
        ("a comment", &|| {
            game.write("engine/src/lib.rs", &format!("{ENGINE}// more\n"));
            build(&game, &[], &[]);
            game.write("engine/src/lib.rs", ENGINE);
        }),
        ("a feature", &|| build(&game, &["--features", "fast"], &[])),
        ("flags", &|| build(&game, &[], &[("RUSTFLAGS", "-C target-cpu=apple-m1")])),
        ("a variable", &|| build(&game, &[], &[("SHIP_PAINT", "red")])),
        ("no optimization", &|| {
            profile("opt-level = 0\n");
            build(&game, &[], &[]);
        }),
        ("more optimization", &|| {
            profile("opt-level = 3\n");
            build(&game, &[], &[]);
        }),
        ("the profile of the engine alone", &|| {
            profile("opt-level = 1\n[profile.dev.package.engine]\nopt-level = 2\n");
            build(&game, &[], &[]);
        }),
        ("checks of numbers", &|| {
            profile("opt-level = 1\noverflow-checks = false\n");
            build(&game, &[], &[]);
        }),
    ];
    for (what, change) in cases {
        change();
        keep("second");
        profile("opt-level = 1\n");
        assert!(start(&kept.join("second")).0, "{what}: what was built together");
        for (program, library) in [("first", "second"), ("second", "first")] {
            let mixed = kept.join("mixed");
            put(&kept.join(program), "ship", &mixed);
            put(&kept.join(library), LIBRARY, &mixed);
            put(&debug, &rust, &mixed);
            let (good, said) = start(&mixed);
            assert!(!good, "{what}: the {program} program goes on with the {library} library\n{said}");
            says(&said, &["error: this program was built with another engine", LIBRARY, "fix: build both again"]);
        }
    }
    // The game alone may change as often as it likes.
    build(&game, &[], &[]);
    keep("first");
    game.edit("src/main.rs", "let now", "let _hull = 1;\n    let now");
    build(&game, &[], &[]);
    put(&debug, "ship", &kept.join("first"));
    assert!(start(&kept.join("first")).0);
}

#[test]
fn a_build_that_was_stopped_leaves_no_pair_that_goes_on() {
    let game = game("shared-stopped");
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    let debug = game.root.join("target/debug");
    build(&game, &[], &[]);
    let (_, right) = start(&debug);
    let began = Instant::now();
    game.write("engine/src/lib.rs", &format!("{ENGINE}// again\n"));
    build(&game, &[], &[]);
    let whole = began.elapsed();
    const TIMES: u32 = 16;
    let mut faults = 0;
    for i in 0..TIMES {
        // Each other build has the field.
        game.write("engine/src/lib.rs", ENGINE);
        if i % 2 == 0 {
            private_field(&game);
        }
        let mut child = cargo(&game, &[], &[]).process_group(0).stderr(Stdio::null()).spawn().unwrap();
        std::thread::sleep(whole * (i + 2) / (TIMES + 1));
        let group = format!("-{}", child.id());
        let signal = |name: &str| Command::new("kill").args([name, "--", &group]).output().unwrap().status.success();
        signal(if i % 3 == 0 { "-INT" } else { "-KILL" });
        child.wait().unwrap();
        wait_until("the compiler has ended too", || !signal("-0"));
        let (good, said) = start(&debug);
        if good {
            assert_eq!(said, right, "build {i}");
        } else {
            says(&said, &["error: this program was built with another engine"]);
            faults += 1;
        }
        // Whoever calls again gets the right one.
        if i % 4 == 3 {
            assert_eq!(game.good(&["cook", "--far"]), RIGHT);
        }
    }
    println!("{faults} of {TIMES} stopped builds left a program and a library that do not fit");
}

#[test]
fn a_copied_folder_uses_its_own_library() {
    let game = game("shared-copied");
    assert_eq!(game.good(&["cook", "--far"]), RIGHT);
    let program = programs(&game).remove(0);
    let pair = program.parent().unwrap();
    let copied = game.root.with_file_name("copied");
    copy(&game.root.join("target/debug"), &copied.join("debug"));
    copy(pair, &copied.join("pair"));
    let mode = fs::metadata(&program).unwrap().permissions();
    let kept = copied.join("pair").join(program.file_name().unwrap());
    for file in [&copied.join("debug/ship"), &kept] {
        fs::set_permissions(file, mode.clone()).unwrap();
    }
    let said = |file: &Path| {
        let out = Command::new(file).output().unwrap();
        (out.status.success(), String::from_utf8([out.stdout, out.stderr].concat()).unwrap())
    };
    let right = said(&program);
    assert!(right.0, "{}", right.1);
    // First the original is another one, and then it is gone.
    private_field(&game);
    build(&game, &[], &[]);
    assert_eq!([said(&copied.join("debug/ship")), said(&kept)], [right.clone(), right.clone()]);
    fs::remove_dir_all(game.root.join("target")).unwrap();
    fs::remove_dir_all(game.root.join(".x/bin")).unwrap();
    assert_eq!([said(&copied.join("debug/ship")), said(&kept)], [right.clone(), right]);
    // No file of a pair names a folder where it was built.
    for file in [&kept, &copied.join("pair").join(LIBRARY)] {
        let out = Command::new("otool").arg("-l").arg(file).output().unwrap();
        let list = String::from_utf8(out.stdout).unwrap();
        assert!(!list.contains(&*game.root.to_string_lossy()), "{list}");
    }
    // Without its library the program does not begin.
    fs::remove_file(copied.join("pair").join(LIBRARY)).unwrap();
    says(&said(&kept).1, &["Library not loaded: @rpath/libagentengine_shared.dylib"]);
}
