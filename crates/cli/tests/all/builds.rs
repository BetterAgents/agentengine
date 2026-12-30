//! What a change of the code does.
use crate::helper::{Project, says, wait_until};

/// Nobody has tried the microphone from a program with an identity.
#[cfg(target_os = "macos")]
#[test]
fn a_game_with_the_voice_of_the_engine_starts_without_an_identity() {
    let game = Project::new();
    let voice = game.root.join("voice");
    std::fs::create_dir_all(voice.join("src")).unwrap();
    std::fs::write(voice.join("src/lib.rs"), "").unwrap();
    let package = "[package]\nname = \"agentengine-voice\"\nversion = \"0.0.0\"\nedition = \"2024\"\n";
    std::fs::write(voice.join("Cargo.toml"), package).unwrap();
    let optional = "[dependencies]\nagentengine-voice = { path = \"voice\", optional = true }";
    game.edit("Cargo.toml", "[dependencies]", optional);
    let bin = game.root.join(".x/bin");
    let flat = || std::fs::read_dir(&bin).unwrap().filter(|file| file.as_ref().unwrap().path().is_file()).count();
    game.good(&["run", "step"]);
    assert_eq!(flat(), 0);
    // Only on the command line, so that no manifest tells.
    game.good(&["run", "--features", "agentengine-voice", "step"]);
    assert_eq!(flat(), 1);
    // Nothing is compiled this time.
    game.good(&["restart", "step"]);
    assert_eq!(flat(), 1);
}

#[test]
fn a_restart_keeps_the_situation() {
    let game = Project::new();
    game.good(&["run", "--seed", "7", "step 30; send push 1; step 5"]);
    let first = game.games();
    game.edit("src/main.rs", "const JUMP: f64 = 3.0", "const JUMP: f64 = \"x\"");
    let said = game.bad(5, &["restart", "step 5"]);
    says(
        &said,
        &[
            "error: 1 error in the build\nerror[E0308] src/main.rs:",
            "expected `f64`, found `&str`\n  | const JUMP: f64 = \"x\";",
            "the old game goes on",
        ],
    );
    says(&game.bad(5, &["run"]), &["E0308", "the old game goes on"]);

    // It builds, but cannot read the state.
    game.edit("src/main.rs", "const JUMP: f64 = \"x\"", "const JUMP: f64 = 6.0");
    game.edit("src/main.rs", "const FORMAT: u64 = 1", "const FORMAT: u64 = 2");
    says(
        &game.bad(4, &["restart"]),
        &["a save of format 1, not 2", "the old game goes on", "`agentengine run` starts from the beginning"],
    );
    assert_eq!(game.games(), first);
    says(&game.good(&["state", "seed", "ball/at"]), &["tick 35\nseed = 7\nball/at = 0.08333333\n"]);

    // A new field gets its default, and everything else stays.
    game.edit("src/main.rs", "const FORMAT: u64 = 2", "const FORMAT: u64 = 1");
    game.edit("src/main.rs", "    pub seed: u64,", "    pub seed: u64,\n    pub wind: f64,");
    game.edit("src/main.rs", "clicks: 0, seed: 0 }", "clicks: 0, seed: 0, wind: 0.5 }");
    let said = game.good(&["restart", "send jump; step; state ball/rise seed wind"]);
    says(
        &said,
        &["ball goes on without a window, held at tick 35", "tick 36\nball/rise = 5.8365\nseed = 7\nwind = 0.5\n"],
    );
    assert!(game.games().len() == 1 && game.games() != first);
    // And again, with the options of the first start.
    let second = game.games();
    #[cfg(target_os = "macos")]
    let kept = |pid| {
        use std::os::unix::fs::MetadataExt;
        let file = game.root.join(format!(".x/tool/{pid}.json"));
        let record: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let path = std::path::Path::new(record["exe"].as_str().unwrap());
        assert!(
            path.starts_with(game.root.join(".x/bin/local.ball.development")) && path.ends_with("Contents/MacOS/ball")
        );
        path.metadata().unwrap().ino()
    };
    #[cfg(target_os = "macos")]
    let before = kept(second[0]);
    says(&game.good(&["restart", "state seed"]), &["tick 36", "seed = 7"]);
    assert!(game.games().len() == 1 && game.games() != second);
    #[cfg(target_os = "macos")]
    assert_eq!(kept(game.games()[0]), before);

    // One that never draws stays so.
    says(
        &game.good(&["run", "--no-gpu", "step 2"]),
        &["ball runs without a window and a graphics card, held at tick 0"],
    );
    says(&game.good(&["restart"]), &["goes on without a window and a graphics card, held at tick 2"]);
    says(&game.bad(2, &["run", "--no-gpu", "--window"]), &["a window needs the graphics card"]);
    game.write("blind.play", "start --no-gpu\nstep 5\n");
    for words in [&["critic", "--no-gpu"][..], &["critic", "blind.play"], &["critic", "--look", "--no-gpu"]] {
        says(&game.bad(2, words), &["the critic judges pictures", "leave out `--no-gpu`"]);
    }

    // `run` starts anew in its place.
    says(&game.good(&["run", "state seed wind"]), &["held at tick 0", "seed = 0"]);
    assert_eq!(game.games().len(), 1);
    says(&game.good(&["run", "--beside"]), &["held at tick 0"]);
    assert_eq!(game.games().len(), 2);
}

#[test]
fn a_restart_keeps_a_game_in_a_window_held_or_going() {
    let game = Project::new();
    says(&game.good(&["run", "--window"]), &["runs in a window, running from tick "]);
    says(&game.good(&["restart"]), &["goes on in a window, running from tick "]);
    game.good(&["pause"]);
    says(&game.good(&["restart"]), &["goes on in a window, held at tick "]);
}

#[test]
fn a_build_that_takes_long_goes_on_alone() {
    let game = Project::new();
    // It runs again after each change of a file.
    game.write("build.rs", "fn main() { std::thread::sleep(std::time::Duration::from_secs(3)); }\n");
    // As `new` leaves it, for a build ahead after the first `run`.
    let ahead = || std::fs::read_to_string(game.root.join(".x/tool/ahead")).ok();
    std::fs::create_dir_all(game.root.join(".x/tool")).unwrap();
    game.write(".x/tool/ahead", "");
    says(
        &game.bad(6, &["run", "--timeout", "1", "step 3; state seed"]),
        &["not done yet after ", "nothing is wrong: ", "`agentengine wait`"],
    );
    assert!(game.games().is_empty());
    // Whoever waits gets the whole answer, once.
    says(&game.good(&["wait"]), &["run \"step 3; state seed\":\nball", "runs without a window", "tick 3\nseed = 0"]);
    says(&game.good(&["wait"]), &["nothing goes on here"]);
    assert_eq!(game.games().len(), 1);
    // It has begun although the one who called `run` was gone, and the next build ends it.
    assert!(ahead().is_some_and(|number| number.parse::<u32>().is_ok()));
    // So does its end when it is none.
    game.edit("src/main.rs", "const JUMP: f64 = 3.0", "const JUMP: f64 = \"x\"");
    game.bad(6, &["restart", "--timeout", "1"]);
    says(&game.bad(5, &["wait"]), &["restart:", "E0308", "the old game goes on"]);
    assert_eq!(ahead(), None);
}

#[test]
fn a_check_finds_every_mistake_at_once() {
    let game = Project::new();
    says(&game.good(&["check"]), &["ok: the code compiles; 2 data files parse, and the game reads its files"]);
    says(&game.bad(1, &["check", "--model", "hood.glb"]), &["this game has no models", "fix: "]);
    game.write("scenes/bad.toml", "[ball]\nheight = = 3\n");
    game.write("scenes/wrong.toml", "[ball]\nheigth = 3\n");
    game.edit("src/main.rs", "fn burst(", "fn unused() {}\n\nfn burst(");
    let said = game.bad(1, &["check"]);
    says(
        &said,
        &[
            "warning[dead_code] src/main.rs:",
            "`unused` is never used",
            "scenes/bad.toml:2: ",
            "in `height = = 3`",
            "scenes/wrong.toml:1: ",
            "`heigth`",
            "did you mean `height`?",
            "in the files of the game",
        ],
    );
    assert_eq!(said.matches("bad.toml").count(), 1, "{said}");
    // Also when the code does not compile.
    game.edit("src/main.rs", "fn unused() {}", "fn unused() { 1 }");
    says(&game.bad(5, &["check"]), &["scenes/bad.toml:2: ", "error[E0308] src/main.rs:"]);
    // It ran apart, and has left nothing.
    assert!(game.games().is_empty() && !game.root.join(".x/aside").read_dir().unwrap().any(|_| true));
    wait_until("no file of it is left", || !game.root.join(".x/run").exists() || game.games().is_empty());
}

#[test]
fn cook_checks_its_options_before_building() {
    let project = Project::empty();
    let help = project.good(&["help", "cook"]);
    assert_eq!(project.good(&["cook", "--help"]), help);
    says(&help, &["cook --far", "-p PACKAGE", "--bin NAME", "--json"]);
    for words in [&["cook"][..], &["cook", "--far", "--far"]] {
        says(&project.bad(2, words), &["`--far` exactly once", "agentengine cook --far"]);
    }
    for extra in ["--window", "extra", "--farr", "-"] {
        let error = project.bad(2, &["cook", "--far", extra]);
        says(&error, &[&format!("unexpected `{extra}`"), "cook --far", "agentengine help cook"]);
    }
    says(&project.bad(2, &["cook", "--far=yes"]), &["--far=yes", "cook --far"]);
    says(&project.bad(2, &["cook", "--far", "--bin"]), &["`--bin` needs a value"]);
    says(&project.bad(5, &["cook", "--far"]), &["could not find `Cargo.toml`"]);
}

#[test]
fn voice_checks_its_options_before_building() {
    let project = Project::empty();
    says(&project.good(&["help", "voice"]), &["--from A.wav", "--loss 10", "agentengine-game/voice"]);
    says(&project.bad(2, &["voice"]), &["`voice` needs speech", "--from a.wav", "voice --test"]);
    says(&project.bad(2, &["voice", "--test", "--from", "a.wav"]), &["`--test` listens to the microphone"]);
    says(&project.bad(2, &["voice", "--from", "a.wav", "--loss", "much"]), &["`--loss` needs a number"]);
    says(&project.bad(2, &["voice", "--from", "a.wav", "--los=3"]), &["no option `--los`", "did you mean `--loss`?"]);
    says(&project.bad(2, &["voice", "--from", "a.wav", "--loss", "nan"]), &["`--loss` cannot be NaN"]);
    says(
        &project.bad(2, &["voice", "--from", "a.wav", "--jitter", "2.5"]),
        &["`--jitter` cannot be 2.5", "whole milliseconds"],
    );
    says(&project.bad(2, &["voice", "--from", "a.wav", "--out", "none/b.wav"]), &["cannot write a file"]);
    project.write("a.wav", "speech");
    for option in ["--from", "--game"] {
        let other = if option == "--from" { "--game" } else { "--from" };
        let both = ["voice", option, "a.wav", other, "b.wav", "--out", "./a.wav"];
        says(&project.bad(2, &both), &[&format!("`--out` would write over the file of `{option}`")]);
    }
    says(&project.bad(5, &["voice", "--from", "a.wav"]), &["could not find `Cargo.toml`"]);
}

/// The program here only stands for a game. It opens no device.
#[test]
fn voice_opens_no_microphone_once_nobody_waits() {
    let project = Project::empty();
    project.write("Cargo.toml", "[package]\nname = \"voice-test\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    // It takes long whenever `slow` is there.
    project.write(
        "build.rs",
        r#"
fn main() {
    println!("cargo::rerun-if-changed=slow");
    if std::path::Path::new("slow").exists() {
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
}
"#,
    );
    std::fs::create_dir_all(project.root.join("src")).unwrap();
    project.write(
        "src/main.rs",
        r#"
fn main() {
    use std::{fs, path::Path, thread::sleep, time::Duration};
    fs::write("started", "").unwrap();
    if Path::new("asks").exists() {
        sleep(Duration::from_secs(5));
    }
    fs::write("opened", "").unwrap();
    println!("{}", fs::read_to_string("answer").unwrap());
}
"#,
    );
    let answer = |zeros: bool, mute: &str| {
        let text = r#"{"device":"Desk","seconds":3,"level_db":-21.0,"noise_db":-63.0,"clipped":0,"zeros":Z,"mute":M}"#;
        project.write("answer", &text.replace('Z', &zeros.to_string()).replace('M', mute));
    };
    let there = |name: &str| project.root.join(name).exists();
    answer(false, "null");
    let alone = ["whoever called this has gone", "call `agentengine voice --test` again"];
    // The caller goes while it builds.
    project.write("slow", "");
    says(&project.bad(6, &["voice", "--test", "--timeout", "1"]), &["not done yet after "]);
    says(&project.call(&["wait"], "").1, &alone);
    assert!(!there("started"));
    // It is built, and the caller goes while the system asks. Another build here can use up the time before that.
    project.write("asks", "");
    let said = loop {
        let said = project.bad(6, &["voice", "--test", "--timeout", "2"]);
        if there("started") {
            break said;
        }
        project.call(&["wait"], "");
    };
    says(&said, &["Speak for three seconds", "it ends when nobody waits", "call the same again"]);
    let (code, text) = project.call(&["wait"], "");
    assert!(code == 6, "{text}");
    says(&text, &alone);
    std::thread::sleep(std::time::Duration::from_secs(4));
    assert!(!there("opened"));
    // Whoever waits hears the end, also when that is no good one.
    std::fs::remove_file(project.root.join("asks")).unwrap();
    says(&project.good(&["voice", "--test"]), &["3 s from Desk", "went to the loudspeaker"]);
    answer(true, "null");
    says(&project.bad(1, &["voice", "--test"]), &["nothing but zeros"]);
    answer(false, "\"it stopped\"");
    says(&project.bad(1, &["voice", "--test"]), &["none: it stopped"]);
}

#[test]
fn cook_uses_the_selected_package_and_keeps_its_cache() {
    let project = Project::empty();
    project.write("Cargo.toml", "[workspace]\nmembers = [\"member\"]\nresolver = \"3\"\n");
    std::fs::create_dir_all(project.root.join("member/src/bin")).unwrap();
    project.write("member/Cargo.toml", "[package]\nname = \"cook-test\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
    project.write("member/src/main.rs", "compile_error!(\"wrong binary\");");
    project.write(
        "member/src/bin/probe.rs",
        r#"
fn main() {
    use std::{env, fs, path::Path};
    let root = env!("CARGO_MANIFEST_DIR");
    assert_eq!(env::current_dir().unwrap(), Path::new(root));
    assert_eq!(env::args().skip(1).collect::<Vec<_>>(), ["--cook-far", "--root", root]);
    let Ok(source) = fs::read_to_string("source") else {
        eprintln!("map.toml:3: missing mesh (fix: name a mesh)");
        std::process::exit(1);
    };
    if source.is_empty() {
        eprintln!("there is no argument `--cook-far`");
        std::process::exit(2);
    }
    fs::create_dir_all(".x/derived").unwrap();
    fs::write(".x/derived/far", &source).unwrap();
    println!("{source}");
}
"#,
    );
    let mut words = vec!["cook", "-p", "cook-test", "--far", "--bin", "probe"];
    says(&project.bad(1, &words), &["map.toml:3: missing mesh", "fix: name a mesh"]);
    project.write("member/source", "");
    says(&project.bad(1, &words), &["--cook-far", "fix: build the game", "agentengine-game"]);
    let counts = r#"{"maps":1,"cells":2,"groups":0,"bytes":4294967297}"#;
    project.write("member/source", counts);
    assert_eq!(project.good(&words), "cooked 1 map, 2 cells, 0 groups, 4294967297 bytes\n");
    assert_eq!(std::fs::read_to_string(project.root.join("member/.x/derived/far")).unwrap(), counts);
    words.push("--json");
    assert_eq!(project.good(&words), format!("{counts}\n"));
    project.write("member/source", r#"{"maps":1,"cells":2,"groups":0,"bytes":-1}"#);
    says(&project.bad(4, &words), &["valid count for `bytes`", "--cook-far"]);
}

#[test]
fn a_folder_without_a_game_says_so() {
    let game = Project::empty();
    says(&game.bad(5, &["run"]), &["could not find `Cargo.toml`", "`agentengine new NAME`"]);
    game.write("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n");
    std::fs::create_dir(game.root.join("src")).unwrap();
    game.write("src/lib.rs", "");
    says(&game.bad(2, &["run"]), &["there is no program to start here"]);
    game.write("src/main.rs", "fn main() { println!(\"hello\") }");
    says(
        &game.bad(4, &["run"]),
        &["the game ended before it answered", "Its last output:\n  hello", "has to serve the socket"],
    );
}

#[test]
fn echo_asks_the_selected_game_and_tells_its_answer_in_words() {
    let project = Project::empty();
    says(&project.good(&["help", "echo"]), &["echo --at X,Y,Z", "--bake NAME", "response = \"hall\""]);
    for words in [&["echo"][..], &["echo", "--at", "1,2"], &["echo", "--at", "1,x,2"], &["echo", "--at=1,2,inf"]] {
        says(&project.bad(2, words), &["`--at X,Y,Z`", "agentengine echo --at 0,1.6,3"]);
    }
    says(
        &project.bad(2, &["echo", "--at", "1,2,3", "--window"]),
        &["no option `--window`", "fix: use one of", "--at, --bake, --scene, --seed, --ticks"],
    );
    project.write("Cargo.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n");
    std::fs::create_dir(project.root.join("src")).unwrap();
    project.write(
        "src/main.rs",
        r#"
fn main() {
    let args: Vec<_> = std::env::args().skip(1).take(6).collect();
    assert_eq!(args, ["--echo-at", "-1,1.5,3", "--bake", "hall", "--scene", "yard"]);
    let answer = std::fs::read_to_string("answer").unwrap();
    if answer.starts_with('{') {
        return println!("{answer}");
    }
    eprintln!("{answer}");
    std::process::exit(if answer.starts_with("there is no argument") { 2 } else { 1 });
}
"#,
    );
    let mut words = vec!["echo", "--at", "-1,1.5,3", "--scene", "yard", "--bake", "hall"];
    for (code, answer, parts) in [
        (1, "this point is inside `wall` (fix: choose another)", ["inside `wall`", "fix: choose another"]),
        (1, "there is no argument `--echo-at`", ["does not know `--echo-at`", "`packaged`"]),
        (4, r#"{"at":[-1,1.5,3]}"#, ["no whole answer", "same version"]),
    ] {
        project.write("answer", answer);
        says(&project.bad(code, &words), &parts);
    }
    let answer = concat!(
        r#"{"at":[-1.0,1.5,3.0],"bands":[125.0,500.0],"bytes":732,"decay":[2.5,1.25],"#,
        r#""early":[{"by":"floor","db":-9.8,"from":"below","ms":8.7}],"file":"assets/echo/hall.echo","#,
        r#""hears":[{"part":1.0,"plays":"scene","why":"it says so"}],"missing":["1_0","1_1"],"#,
        r#""open":0.25,"rays":4000,"response":"hall","#,
        r#""size":[8.0,4.0,10.0],"tail":"all around"}"#
    );
    project.write("answer", answer);
    says(
        &project.good(&words),
        &[
            "at -1,1.5,3\nsize    8 x 4 x 10 m along X, Y and Z, 25 % open\ndecay   2.5 s at 125 Hz, 1.25 s at 500 Hz,",
            "tail    from all around\nrays    4000\nmissing 1_0, 1_1: cells of the map",
            "\nhears   scene, 100 %: it says so\n",
            "baked   assets/echo/hall.echo, 732 bytes. Play it with room = { response = \"hall\" }\n",
            "first echoes: 1, in dB against the sound from one metre away\n     8.7 ms   -9.8 dB  below  floor",
        ],
    );
    words.push("--json");
    assert_eq!(project.good(&words), format!("{answer}\n"));
}
