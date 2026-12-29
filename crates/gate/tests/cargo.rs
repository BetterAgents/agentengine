//! Two tiny packages, including an example, a custom harness, an ignored test and a doc test.
use std::fs;
use std::process::{Command, Output};
use tempfile::tempdir;

#[test]
fn the_same_tests_as_cargo_and_both_failures_in_cargo_order() {
    let root = tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = root.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("Cargo.toml", "[workspace]\nmembers = ['one', 'two']\nresolver = '3'\n");
    write(
        "one/Cargo.toml",
        "[package]\nname = 'one'\nversion = '0.1.0'\nedition = '2024'\n[[example]]\nname = 'tiny'\ntest = true\n",
    );
    write(
        "one/src/lib.rs",
        r#"
/// ```
/// assert_eq!(one::value(), 7);
/// ```
pub fn value() -> u32 { 7 }
#[test]
#[ignore]
fn ignored() { panic!() }
#[test]
fn cargo_environment() {
    assert_eq!(std::env::var("CARGO_PKG_NAME").unwrap(), "one");
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert_eq!(std::env::current_dir().unwrap().canonicalize().unwrap(), folder);
    assert!(std::env::var_os("AGENTENGINE_GATE_RECORD").is_none());
    assert_eq!(std::env::var("GATE_TEST_MARK").unwrap(), "a value with spaces");
}
"#,
    );
    write("one/examples/tiny.rs", "#[test]\nfn example() {}\nfn main() {}\n");
    write(
        "two/Cargo.toml",
        r#"
[package]
name = "two"
version = "0.1.0"
edition = "2024"
[lib]
test = false
doctest = false
[[test]]
name = "first"
harness = false
[[test]]
name = "second"
harness = false
"#,
    );
    write("two/src/lib.rs", "/// ```\n/// panic!();\n/// ```\npub fn skipped() {}\n");
    for (name, status) in [("first", 7), ("second", 9)] {
        write(
            &format!("two/tests/{name}.rs"),
            &format!(
                r#"
fn main() {{
    if std::env::args().nth(1).as_deref() == Some("--list") {{
        println!("{name}: test");
    }} else if std::env::var_os("GATE_TEST_FAIL").is_some() {{
        println!("{name} output");
        eprintln!("{name} error");
        std::process::exit({status});
    }}
}}
"#
            ),
        );
    }

    let run = |command: &mut Command| {
        command
            .current_dir(root.path())
            .env("CARGO_NET_OFFLINE", "true")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_BUILD_DIR")
            .env("GATE_TEST_MARK", "a value with spaces")
            .output()
            .unwrap()
    };
    let gate = || Command::new(env!("CARGO_BIN_EXE_agentengine-gate"));
    let success = |output: Output| {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let plain = success(run(Command::new("cargo").args(["test", "--workspace", "--", "--list"])));
    let list = success(run(gate().arg("--list")));
    let names = |text: &str| {
        text.lines().filter(|line| !line.starts_with("all doctests ran in ")).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(names(&list), names(&plain));
    for name in ["ignored: test", "example: test", "value (line", "first: test", "second: test"] {
        assert!(list.contains(name), "{name} missing in {list}");
    }
    assert!(!root.path().join("target/gate-times.json").exists());
    let passed = success(run(&mut gate()));
    assert!(passed.contains("test cargo_environment ... ok"), "{passed}");
    let skipped = success(run(gate().args(["--", "--skip", "cargo_environment"])));
    assert!(!skipped.contains("test cargo_environment"), "{skipped}");
    let times = fs::read_to_string(root.path().join("target/gate-times.json")).unwrap();
    assert!(!times.contains("a value with spaces"));
    assert!(times.contains("one/example/tiny"), "{times}");

    // Make the second program finish first. It must still be the first one that decides the exit code.
    write("target/gate-times.json", r#"{"two/test/second":40000}"#);
    let failed = run(gate().env("GATE_TEST_FAIL", "yes").env("CARGO_BUILD_JOBS", "1"));
    let log = String::from_utf8_lossy(&failed.stderr);
    assert!(log.find("two/test/second").unwrap() < log.find("two/test/first").unwrap(), "{log}");
    assert_eq!(failed.status.code(), Some(7), "{failed:?}");
    for (bytes, part) in [(failed.stdout, "output"), (failed.stderr, "error")] {
        let text = String::from_utf8(bytes).unwrap();
        let at = |name| text.find(&format!("{name} {part}")).unwrap_or_else(|| panic!("{text}"));
        assert!(at("first") < at("second"), "{text}");
    }

    write("one/src/lib.rs", r#"compile_error!("a fixture build fault");"#);
    let bad_build = run(&mut gate());
    assert_eq!(bad_build.status.code(), Some(101));
    let error = String::from_utf8_lossy(&bad_build.stderr);
    assert!(error.contains("a fixture build fault"), "{error}");
}
