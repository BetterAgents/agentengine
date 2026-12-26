//! What a call leaves in the environment that changes a build without anybody wanting it.
//!
//! `/usr/bin/python3`, `git`, `clang` and other tools in that folder of a Mac are small programs of Apple that look for the real
//! one. For it and for all that it starts, they set `SDKROOT` when there is none, and add a folder to `CPATH` and to
//! `LIBRARY_PATH`. The build scripts of C libraries watch these, so one build from a script in Python and one from a shell
//! would each compile those libraries again, and every crate above them.
use std::process::{Command, Stdio};

/// What Apple's programs add at the end.
const ADDED: [(&str, &str); 2] = [("CPATH", "/usr/local/include"), ("LIBRARY_PATH", "/usr/local/lib")];

/// Give cargo the environment that it would have without Apple's programs between.
pub fn forget(cargo: &mut Command) {
    let get = |key: &str| std::env::var(key).ok();
    if !cfg!(target_os = "macos") || before(get, None).is_empty() {
        return;
    }
    // It costs 5 ms, and only here. With `SDKROOT` it would say that one.
    let mut usual = Command::new("/usr/bin/xcrun");
    let out = usual.arg("--show-sdk-path").env_remove("SDKROOT").stdin(Stdio::null()).output();
    let usual = out.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned()).unwrap_or_default();
    for (key, value) in before(get, Some(&usual)) {
        match value {
            Some(value) => cargo.env(key, value),
            None => cargo.env_remove(key),
        };
    }
}

/// The variables as they were before. Nothing if somebody has chosen the SDK, `usual` being the one that is taken
/// otherwise: then Apple's programs add nothing.
fn before(get: impl Fn(&str) -> Option<String>, usual: Option<&str>) -> Vec<(&'static str, Option<String>)> {
    let mut all = vec![("SDKROOT", None)];
    if get("SDKROOT").is_none_or(|sdk| usual.is_some_and(|usual| usual != sdk)) {
        return Vec::new();
    }
    for (key, added) in ADDED {
        // Without both it was somebody else.
        let Some(own) = get(key).and_then(|value| value.strip_suffix(added).map(str::to_owned)) else {
            return Vec::new();
        };
        match own.strip_suffix(':') {
            Some(own) => all.push((key, Some(own.to_owned()))),
            None if own.is_empty() => all.push((key, None)),
            // Such as `/opt/usr/local/lib`.
            None => return Vec::new(),
        }
    }
    all
}

#[test]
fn only_what_apple_adds_is_forgotten() {
    const SDK: &str = "/SDKs/MacOSX.sdk";
    let before = |sdk: &str, cpath: &str, library: &str| {
        let get = |key: &str| {
            let value = match key {
                "SDKROOT" => sdk,
                "CPATH" => cpath,
                _ => library,
            };
            (!value.is_empty()).then(|| value.to_owned())
        };
        before(get, Some(SDK))
    };
    let (include, lib) = ("/usr/local/include", "/usr/local/lib");
    assert_eq!(before(SDK, include, lib), [("SDKROOT", None), ("CPATH", None), ("LIBRARY_PATH", None)]);
    // What somebody has set stays, without what was added to it.
    let own = Some("/opt/homebrew/include".to_owned());
    let mixed = before(SDK, "/opt/homebrew/include:/usr/local/include", lib);
    assert_eq!(mixed, [("SDKROOT", None), ("CPATH", own), ("LIBRARY_PATH", None)]);
    // And all of it when Apple's programs were not there, or somebody wants another SDK.
    for (sdk, cpath, library) in [
        ("", "", ""),
        ("", include, lib),
        (SDK, "", ""),
        (SDK, include, ""),
        (SDK, "/opt/usr/local/include", lib),
        ("/SDKs/MacOSX26.sdk", include, lib),
    ] {
        assert_eq!(before(sdk, cpath, library), [], "{sdk} {cpath} {library}");
    }
}
