use super::*;
use std::process::Command;
use tempfile::TempDir;

fn game(source: &str) -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| fs::write(root.path().join(file), text).unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    write("Cargo.toml", "");
    write(MAIN, "mod state;\nfn main() {}\n");
    write(STATE, &format!("{source}\nimpl Game for State {{ fn settings(s:&mut Settings) {{}} }}\n"));
    root
}

fn request(args: &str) -> Result<Lift> {
    Lift::read(args.split_whitespace().map(Word::from).collect())
}

fn make(root: &TempDir, args: &str) -> Result<(String, patch::Changes)> {
    plan(root.path(), &request(args)?)
}

#[test]
fn private_constants_move_all_reads_and_keep_the_type() {
    for (source, line) in [
        ("const PULL:f32 = 42.;\nfn f(){let _=PULL*PULL;}", 1),
        ("fn f(){\nconst PULL:f32 = 42.;\nlet _=PULL*PULL;}", 2),
    ] {
        let root = game(source);
        let (_, changes) = make(&root, &format!("--lift src/state.rs:{line} gravity:f32 --unit m/s²")).unwrap();
        assert_eq!(changes[TABLE].1, "gravity = 42 # m/s²\n");
        assert_eq!(changes[STATE].1.matches("crate::lifted::VALUES.gravity").count(), 2);
        assert!(changes[STATE].1.contains("s.tables.push(&crate::lifted::VALUES);"));
        assert!(changes[MODULE].1.contains("pub gravity: f32,"));
        assert!(changes[MAIN].1.contains("mod lifted;"));
        assert!(make(&root, &format!("--lift src/state.rs:{line} gravity:f64")).is_err());
    }
}

#[test]
fn columns_count_characters_and_signs_belong_to_expressions() {
    let root = game("fn f(){\nlet π = -0.5_f32 + 1.0; // 3\nlet _=π - 0.5_f32;\n}");
    let err = make(&root, "--lift src/state.rs:2 speed:f32").unwrap_err();
    assert!(err.fix.contains("src/state.rs:2:9 (-0.5_f32)"), "{err}");
    let (value, changes) = make(&root, "--lift src/state.rs:2:9 speed:f32").unwrap();
    assert_eq!(value, "-0.5");
    assert!(changes[STATE].1.contains("let π = crate::lifted::VALUES.speed + 1.0; // 3"));
    assert_eq!(make(&root, "--lift src/state.rs:3 speed:f32").unwrap().0, "0.5");
    assert!(make(&root, "--lift src/state.rs:2:9,src/state.rs:3 speed:f32").is_err());
}

#[test]
fn a_constant_in_a_pattern_type_macro_or_child_cannot_move() {
    for other in ["match x { N=>(),_=>() }", "let _=[0;N];", "println!(\"{}\", N);", "const M:usize=N;", "let N=2;"] {
        let root = game(&format!("const N:usize = 3;\nfn f(){{ let x=N; {other} }}"));
        assert!(make(&root, "--lift src/state.rs:1 turns:usize").is_err(), "{other}");
    }
    let root = game("const N:usize = 3;\nfn f(){ let x=N; }");
    fs::write(root.path().join("src/child.rs"), "fn f(){ let x=super::N; }").unwrap();
    assert!(make(&root, "--lift src/state.rs:1 turns:usize").is_err());
}

#[test]
fn no_guessing_a_type_or_rewriting_non_code() {
    let root = game("fn f(){\nlet _=0.1 as f64;\nlet _=123;\nlet _=\"12\"; // 3\nprintln!(\"{}\", 1);\n}");
    for (line, ty) in [(2, "f32"), (3, "u32"), (4, "i32"), (5, "i32")] {
        assert!(make(&root, &format!("--lift src/state.rs:{line} speed:{ty}")).is_err());
    }
    for bad in [
        "--lift src/../test.rs:1 run:f32",
        "--lift src/state.rs:2 self:f64",
        "--lift src/state.rs:2 run:text",
        "--lift src/state.rs:2 run:f64 --save",
    ] {
        assert!(make(&root, bad).is_err());
    }
    assert_eq!(source::number("-128", "i8").unwrap(), "-128");
    for (n, t) in [("-129", "i8"), ("18446744073709551615", "u64"), ("1e80", "f32"), ("1e350", "f64")] {
        assert!(source::number(n, t).is_none());
    }
}

#[test]
fn successive_lifts_undo_separately_with_other_work_in_place() {
    let root = game("fn f(){\nlet a=3;\nlet b=3;\nlet _=0.5;\n}\n// my edits");
    let read = |file: &str| fs::read_to_string(root.path().join(file)).unwrap();
    let before = read(STATE);
    let (_, changes) = make(&root, "--lift src/state.rs:2,src/state.rs:3 lives:i32").unwrap();
    let apply = |changes: &patch::Changes, name: &str| patch::apply(root.path(), changes, name, || Ok(())).unwrap();
    let undo = |cmd: &str| {
        assert!(
            Command::new("git")
                .current_dir(root.path())
                .args(cmd.split_whitespace().skip(1))
                .status()
                .unwrap()
                .success()
        )
    };
    let one = apply(&changes, "lives");
    assert_eq!(read(STATE).matches("VALUES.lives").count(), 2);
    let middle = read(STATE);
    fs::write(root.path().join(TABLE), "lives = 5\n").unwrap();
    assert!(make(&root, "--lift src/state.rs:4 lives:f64").is_err());
    let (_, second) = make(&root, "--lift src/state.rs:4 delay:f64").unwrap();
    let two = apply(&second, "delay");
    assert_eq!(read(TABLE), "lives = 5\ndelay = 0.5\n");
    fs::write(root.path().join(TABLE), "lives = 3\ndelay = 0.5\n").unwrap();
    assert_eq!(read(STATE).matches("tables.push").count(), 1);
    undo(&two);
    assert_eq!(read(STATE), middle);
    undo(&one);
    assert_eq!(read(STATE), before);
    assert!(!root.path().join(MODULE).exists());
    assert!(!root.path().join(TABLE).exists());
    let err = patch::apply(root.path(), &changes, "broken", || Err(Problem::no("bad build"))).unwrap_err();
    assert!(err.fix.contains("undone"), "{err}");
    assert_eq!(read(STATE), before);
}

#[test]
fn lift_the_pull_of_a_new_flat_game() {
    let text = include_str!("../../../templates/flat/src/state.rs");
    let root = game("");
    fs::write(root.path().join(STATE), text).unwrap();
    let (_, changes) = make(&root, "--lift src/state.rs:97 gravity:f32 --unit m/s²").unwrap();
    let after = &changes[STATE].1;
    assert!(!after.contains("PULL"));
    assert_eq!(after.matches("VALUES.gravity").count(), 2);
    assert!(after.contains("2. * crate::lifted::VALUES.gravity * player.jump"));
    assert!(changes[MODULE].1.contains("gravity = 42"));
}

#[test]
fn build_time_edits_and_unrelated_tables_survive() {
    let root = game("fn f(){let amount: u8 = 6;}");
    let (_, changes) = make(&root, "--lift src/state.rs:1 amount:u8").unwrap();
    fs::write(root.path().join(STATE), "// another edit").unwrap();
    assert!(patch::apply(root.path(), &changes, "amount", || Ok(())).is_err());
    assert!(!root.path().join(TABLE).exists());
    let root = game("fn f(){let amount: u8 = 6;}");
    fs::write(root.path().join(TABLE), "other = 3").unwrap();
    assert!(make(&root, "--lift src/state.rs:1 amount:u8").is_err());
}

#[test]
fn a_game_in_a_larger_repository_gets_the_patch_too() {
    let parent = tempfile::tempdir().unwrap();
    assert!(Command::new("git").current_dir(parent.path()).args(["init", "-q"]).status().unwrap().success());
    assert!(
        Command::new("git")
            .current_dir(parent.path())
            .args(["config", "core.autocrlf", "true"])
            .status()
            .unwrap()
            .success()
    );
    let root = game("fn f(){let speed=7;}");
    let nested = parent.path().join("a game");
    fs::rename(root.path(), &nested).unwrap();
    let (_, changes) = plan(&nested, &request("--lift src/state.rs:1 speed:i32").unwrap()).unwrap();
    let undo = patch::apply(&nested, &changes, "speed", || Ok(())).unwrap();
    assert!(nested.join(TABLE).is_file());
    assert!(Command::new("git").current_dir(&nested).args(undo.split_whitespace().skip(1)).status().unwrap().success());
    assert!(!nested.join(TABLE).exists());
}

#[test]
fn whole_float_saved_by_the_panel_still_undoes() {
    let root = game("fn speed() -> f32 { 42.0_f32 }");
    let (_, changes) = make(&root, "--lift src/state.rs:1 pull:f32").unwrap();
    let undo = patch::apply(root.path(), &changes, "pull", || Ok(())).unwrap();
    fs::write(root.path().join(TABLE), "pull = 42\n").unwrap();
    assert!(
        Command::new("git").current_dir(root.path()).args(undo.split_whitespace().skip(1)).status().unwrap().success()
    );
    assert_eq!(source::number("-0.", "f32").unwrap(), "-0.0");
}

#[test]
fn suggestions_are_valid_rust_and_suffixed_integers_can_be_floats() {
    let root = game("fn f() -> f32 { 75. }\nfn g()-> f32 { 75_f32 }");
    let error = make(&root, "--lift src/state.rs:1 gravity:f32").unwrap_err();
    assert!(error.fix.contains("75.0_f32"), "{error}");
    assert_eq!(make(&root, "--lift=src/state.rs:2 gravity:f32").unwrap().0, "75");
}

#[test]
fn a_documented_constant_keeps_its_help() {
    let root = game("/// How far it falls.\nconst HEIGHT:f32=1.;\nfn f()->f32 { HEIGHT }");
    let (_, changes) = make(&root, "--lift src/state.rs:2 height:f32").unwrap();
    assert!(changes[MODULE].1.contains("/// How far it falls."));
    assert!(!changes[STATE].1.contains("How far"));
}

#[test]
fn settings_may_add_tables_but_cannot_discard_them() {
    for (body, ok) in [
        ("*s = Settings::default();", false),
        ("s.tables.clear();", false),
        ("s.title = \"Stables\".into(); s.tables.extend([]);", true),
    ] {
        let root = game("");
        let text =
            format!("fn f(){{let power=3;}}\nimpl Game for State {{ fn settings(s:&mut Settings) {{ {body} }} }}");
        fs::write(root.path().join(STATE), text).unwrap();
        assert_eq!(make(&root, "--lift src/state.rs:1 power:i32").is_ok(), ok, "{body}");
    }
}

#[test]
fn tests_embed_saved_values_and_an_extra_binary_can_be_disambiguated() {
    assert!(FOOTER.contains("cfg(any(test, feature = \"packaged\"))"));
    assert!(request("--lift src/state.rs:2 power:i32 --bin game").is_ok());
}
