//! `worktree`, in disposable repositories that need nothing but Cargo and git.
use crate::helper::{real, says};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

struct Repository {
    _folder: TempDir,
    root: PathBuf,
}

/// Each worktree has its own target folder. The command that waits for the build lock must see it too.
fn command(folder: &Path, program: &str, words: &[&str]) -> Command {
    let mut command = Command::new(program);
    for name in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_BUILD_TARGET",
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
        "GIT_DIR",
        "GIT_INDEX_FILE",
    ] {
        command.env_remove(name);
    }
    for who in ["AUTHOR", "COMMITTER"] {
        command.env(format!("GIT_{who}_NAME"), "test").env(format!("GIT_{who}_EMAIL"), "test@localhost");
    }
    command.env("GIT_CONFIG_GLOBAL", "/dev/null").env("CARGO_TERM_COLOR", "never").env("CARGO_NET_OFFLINE", "true");
    command.env("AGENTENGINE_TURNS", folder.with_file_name("line"));
    #[cfg(target_os = "linux")]
    if program == env!("CARGO_BIN_EXE_agentengine") && words.first() == Some(&"worktree") {
        let tools = folder.with_file_name("fixture-tools");
        let path = std::env::var_os("PATH").unwrap();
        let path = [tools].into_iter().chain(std::env::split_paths(&path));
        command.env("PATH", std::env::join_paths(path).unwrap());
    }
    command.current_dir(folder).args(words);
    command
}

/// The exit code and all that it said.
fn call(folder: &Path, program: &str, words: &[&str]) -> (i32, String) {
    let out = command(folder, program, words).output().unwrap();
    let text = [out.stdout, out.stderr].map(|bytes| String::from_utf8(bytes).unwrap()).concat();
    (out.status.code().unwrap_or(-1), text)
}
#[track_caller]
fn good(folder: &Path, program: &str, words: &[&str]) -> String {
    let (code, text) = call(folder, program, words);
    assert_eq!(code, 0, "{program} {words:?}\n{text}");
    text.trim().to_owned()
}
#[track_caller]
fn tool(folder: &Path, words: &[&str]) -> String {
    good(folder, env!("CARGO_BIN_EXE_agentengine"), words)
}
#[track_caller]
fn refused(folder: &Path, words: &[&str]) -> String {
    let (code, text) = call(folder, env!("CARGO_BIN_EXE_agentengine"), words);
    assert!([1, 2].contains(&code), "{words:?}: {code}\n{text}");
    text
}
/// Build all and tell which packages cargo has compiled.
#[track_caller]
fn built(folder: &Path) -> Vec<String> {
    let text = good(folder, "cargo", &["build"]);
    let mut names: Vec<_> = text.lines().filter_map(|line| line.trim().strip_prefix("Compiling ")).collect();
    names.sort_unstable();
    names.iter().map(|name| name.split(' ').next().unwrap().to_owned()).collect()
}
#[track_caller]
fn says_now(folder: &Path) -> String {
    good(&folder.join("target/debug"), "./top", &[])
}
fn write(folder: &Path, file: &str, text: &str) {
    let file = folder.join(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}
fn commit(folder: &Path) {
    good(folder, "git", &["add", "-A"]);
    good(folder, "git", &["commit", "-qm", "more"]);
}

impl Repository {
    /// `top` needs `low`, and `near`, which reads a file outside of its package. All of them can be believed in another
    /// place.
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = real(folder.path()).join("one");
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            // The real free space on a small ext4 runner may be below the reserve.
            // Only these disposable, tiny builds get a synthetic 40 GiB.
            let tools = root.with_file_name("fixture-tools");
            write(&tools, "df", "#!/bin/sh\nprintf 'header\\ndisk 50000000 1000 41943040 10%% /\\n'\n");
            fs::set_permissions(tools.join("df"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        write(&root, "Cargo.toml", "[workspace]\nresolver = \"3\"\nmembers = [\"parts/*\"]\n");
        write(&root, ".gitignore", "target\nCargo.lock\n");
        write(&root, "note.txt", "note");
        let repository = Self { _folder: folder, root };
        repository.package("low", "", "pub fn n() -> u32 { 1 }");
        repository.package("near", "", "pub const NOTE: &str = include_str!(\"../../../note.txt\");");
        let needs = "low = { path = \"../low\" }\nnear = { path = \"../near\" }\n";
        repository.package("top", needs, "fn main() { println!(\"{} {}\", low::n(), near::NOTE) }");
        fs::rename(repository.root.join("parts/top/src/lib.rs"), repository.root.join("parts/top/src/main.rs"))
            .unwrap();
        good(&repository.root, "git", &["init", "-q", "-b", "main"]);
        commit(&repository.root);
        repository
    }
    fn package(&self, name: &str, needs: &str, code: &str) {
        let head = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n");
        write(&self.root, &format!("parts/{name}/Cargo.toml"), &format!("{head}[dependencies]\n{needs}"));
        write(&self.root, &format!("parts/{name}/src/lib.rs"), code);
    }
    #[track_caller]
    fn worktree(&self, name: &str) -> PathBuf {
        says(&tool(&self.root, &["worktree", name]), &[name, "MB of builds"]);
        self.root.with_file_name(name)
    }
}

#[test]
fn a_new_worktree_compiles_only_what_is_different() {
    let one = Repository::new();
    let root = &one.root;
    // A check leaves nothing that a build can use.
    good(root, "cargo", &["check"]);
    let said = tool(root, &["worktree", "checked"]);
    says(&said, &["All that was built here is ready there", "Only checked here", ": low, near, top"]);
    assert_eq!(built(&root.with_file_name("checked")), ["low", "near", "top"]);
    assert_eq!(built(root), ["low", "near", "top"]);
    let two = one.worktree("two");
    assert_eq!(built(&two), [""; 0]);
    assert_eq!(says_now(&two), "1 note");
    // It is no part of the first one any more, also where a file lies outside of its package.
    write(&two, "note.txt", "other");
    assert_eq!(built(&two), ["near", "top"]);
    assert_eq!((says_now(&two), says_now(root)), ("1 other".into(), "1 note".into()));
    fs::remove_dir_all(root.join("target")).unwrap();
    write(&two, "parts/top/src/main.rs", "fn main() { println!(\"{} new\", low::n()) }");
    assert_eq!(built(&two), ["top"]);
    assert_eq!(says_now(&two), "1 new");

    // The branch has another state than the one that is built here, and this one has work that is not committed.
    write(&two, "note.txt", "note");
    commit(&two);
    assert_eq!(built(root), ["low", "near", "top"]);
    write(root, "parts/low/src/lib.rs", "pub fn n() -> u32 { 2 }");
    assert_eq!(built(root), ["low", "top"]);
    tool(root, &["worktree", "--remove", "two"]);
    says(&tool(root, &["worktree", "two"]), &["The first build takes about ", " s (debug), for", "low"]);
    assert_eq!(built(&two), ["low", "top"]);
    assert_eq!(says_now(&two), "1 new");

    // An edit that was built and then taken back: the file is as in the new worktree, and what is built is not.
    good(root, "git", &["checkout", "-q", "parts/low/src/lib.rs"]);
    let three = one.worktree("three");
    assert_eq!(built(&three), ["low", "top"]);
    assert_eq!(says_now(&three), "1 note");
    // A copy of a copy, while a build runs there: it waits for the end of that.
    let build = fs::File::open(three.join("target/debug/.cargo-build-lock")).unwrap();
    build.lock().unwrap();
    let mut four = command(&three, env!("CARGO_BIN_EXE_agentengine"), &["worktree", "three-b"])
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(four.stderr.take().unwrap()).read_line(&mut line).unwrap();
    says(&line, &["waits for the build that runs in", "three"]);
    let folder = root.with_file_name("three-b");
    assert!(!folder.exists(), "whoever is stopped now has half a worktree");
    build.unlock().unwrap();
    assert!(four.wait().unwrap().success());
    assert_eq!(built(&folder), [""; 0]);
    // Nobody has to wait for that.
    build.lock().unwrap();
    let words = ["worktree", "three-c", "--timeout", "0.2"];
    let (code, text) = call(&three, env!("CARGO_BIN_EXE_agentengine"), &words);
    assert_eq!(code, 6, "{text}");
    says(&text, &["not done yet", "goes on by itself", "agentengine wait"]);
    build.unlock().unwrap();
    says(&tool(&three, &["wait"]), &["three-c is there", "MB of builds"]);
}

/// What holds the place where it was built is wrong anywhere else, and cargo does not see it.
#[test]
fn what_holds_the_old_place_is_built_again() {
    let one = Repository::new();
    let root = &one.root;
    one.package("here", "", "pub const HERE: &str = env!(\"CARGO_MANIFEST_DIR\");");
    one.package("made", "", "pub const TEXT: &str = include!(concat!(env!(\"OUT_DIR\"), \"/text.rs\"));");
    write(root, "parts/made/text.txt", "made");
    let script = r#"fn main() {
        let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo::rerun-if-changed=text.txt");
        let to = std::env::var("OUT_DIR").unwrap() + "/text.rs";
        std::fs::write(to, format!("include_str!({:?})", here + "/text.txt")).unwrap();
    }"#;
    write(root, "parts/made/build.rs", script);
    // It lays a file into its package, which git ignores.
    one.package("lays", "", "pub const LAID: &str = include_str!(\"../laid.txt\");");
    let script = "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); std::fs::write(\"laid.txt\", \"laid\").unwrap(); }";
    write(root, "parts/lays/build.rs", script);
    write(root, "parts/lays/.gitignore", "laid.txt\n");
    one.package(
        "last",
        "here = { path = \"../here\" }\nmade = { path = \"../made\" }\nlays = { path = \"../lays\" }\n",
        "",
    );
    write(root, "parts/last/src/main.rs", "fn main() { println!(\"{} {} {}\", here::HERE, lays::LAID, made::TEXT) }");
    // This one lays it beside its package.
    one.package("wide", "", "include!(\"../../../shared/wide.rs\");");
    let script = r#"fn main() {
        println!("cargo::rerun-if-changed=build.rs");
        std::fs::create_dir_all("../../shared").unwrap();
        std::fs::write("../../shared/wide.rs", "").unwrap();
    }"#;
    write(root, "parts/wide/build.rs", script);
    write(root, ".gitignore", "target\nCargo.lock\nshared\n");
    commit(root);
    assert_eq!(built(root), ["here", "last", "lays", "low", "made", "near", "top", "wide"]);
    // Git then says nothing about files that it ignores either.
    good(root, "git", &["config", "status.showUntrackedFiles", "no"]);
    // A check that builds in another folder is no build, though it runs the scripts of packages.
    good(root, "cargo", &["check", "--target-dir", "target/other"]);
    let said = tool(root, &["worktree", "two", "--json"]);
    says(&said, &["\"profile\":\"debug\""]);
    let mut left: Vec<_> = said.split_once("\"again\":[").unwrap().1.split(']').next().unwrap().split(',').collect();
    left.sort_unstable();
    assert_eq!(left, ["\"here\"", "\"last\"", "\"lays\"", "\"made\"", "\"wide\""], "{said}");
    let two = root.with_file_name("two");
    assert_eq!(built(&two), ["here", "last", "lays", "made", "wide"]);
    let last = |folder: &Path| good(&folder.join("target/debug"), "./last", &[]);
    assert_eq!(last(&two), format!("{} laid made", two.join("parts/here").display()));
    write(&two, "parts/made/text.txt", "new");
    built(&two);
    assert_eq!((last(&two).ends_with(" new"), last(root).ends_with(" made")), (true, true));
}

#[test]
fn a_worktree_with_work_that_would_be_lost_is_not_removed() {
    let one = Repository::new();
    let root = &one.root;
    // Without a build it is a worktree as git makes it.
    says(&tool(root, &["worktree", "two", "--branch", "work"]), &["on the branch `work`", "nothing is built here"]);
    let two = root.with_file_name("two");
    says(&refused(root, &["worktree", "two"]), &["is there already"]);
    let fix = "agentengine worktree three --branch OTHER";
    says(&refused(root, &["worktree", "three", "--branch", "work"]), &["work", "already", fix]);
    says(&refused(root, &["worktree", "--remove", "tow"]), &["no worktree `tow`", "did you mean `two`?"]);
    says(&refused(&two, &["worktree", "--remove", "two"]), &["itself", "call it in"]);
    says(&refused(root, &["worktree", "--remove", "one"]), &["no worktree `one`"]);

    write(&two, "new.txt", "work");
    good(root, "git", &["config", "status.showUntrackedFiles", "no"]);
    says(&refused(root, &["worktree", "--remove", "two"]), &["not committed: new.txt", "commit it"]);
    // Without a branch nobody would find this commit again.
    good(&two, "git", &["checkout", "-q", "--detach"]);
    commit(&two);
    says(&refused(root, &["worktree", "--remove", "two"]), &["1 commit that is on no branch", "git switch -c NAME"]);
    good(&two, "git", &["checkout", "-q", "-B", "work"]);
    says(&tool(root, &["worktree", "--remove", "two"]), &["is gone", "`work` stays", "git branch -D work"]);
    assert!(!two.exists());
    assert_eq!(good(root, "git", &["show", "work:new.txt"]), "work");
    // A branch that only others have begun goes on where they are.
    good(root, "git", &["update-ref", "refs/remotes/origin/far", "work"]);
    says(&tool(root, &["worktree", "far"]), &["`far`, which goes on from `origin` (1 commit ahead of here, 0 behind)"]);
    assert!(root.with_file_name("far").join("new.txt").is_file());
    // Git still knows one that somebody has deleted by hand.
    let said = tool(root, &["worktree", "two", "--branch", "work"]);
    says(&said, &["`work`, which was there already (1 commit ahead of here, 0 behind)"]);
    fs::remove_dir_all(&two).unwrap();
    says(&tool(root, &["worktree", "--remove", "two"]), &["is gone"]);
    tool(root, &["worktree", "two", "--branch", "work"]);
}

#[test]
fn a_name_means_the_worktree_beside_this_one() {
    let one = Repository::new();
    let root = &one.root;
    let (two, far) = (root.with_file_name("two"), root.with_file_name("a").join("two"));
    good(root, "git", &["worktree", "add", "-q", "-b", "far", &far.to_string_lossy()]);
    tool(root, &["worktree", "two"]);
    // Git names the other one first.
    tool(root, &["worktree", "--remove", "two"]);
    assert_eq!((two.exists(), far.exists()), (false, true));
    // A folder of somebody is none, and no reason to take the other one.
    fs::create_dir(&two).unwrap();
    assert!(!refused(root, &["worktree", "two"]).contains("--remove"));
    says(&refused(root, &["worktree", "--remove", "two"]), &["is no worktree", "with its path", "a/two"]);
    fs::remove_dir(&two).unwrap();
    // Of two that are both elsewhere nobody knows which one is meant.
    let other = root.with_file_name("b").join("two");
    good(root, "git", &["worktree", "add", "-q", "-b", "other", &other.to_string_lossy()]);
    says(&refused(root, &["worktree", "--remove", "two"]), &["a/two or ", "b/two"]);
    fs::remove_dir_all(&other).unwrap();
    says(&refused(root, &["worktree", "--remove", "c/two"]), &["no worktree `c/two`"]);
    tool(root, &["worktree", "--remove", "../b/two"]);
    tool(root, &["worktree", "--remove", "two"]);
    assert!(!far.exists());
}

/// A game with the engine in a submodule, and with files that git ignores and cargo reads.
#[test]
fn a_submodule_is_filled_from_here() {
    let one = Repository::new();
    let wheel = Repository::new();
    let (root, url) = (&one.root, wheel.root.to_string_lossy().into_owned());
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q", &url, "wheel"];
    good(root, "git", &add);
    let manifest = "[workspace]\nresolver = \"3\"\nmembers = [\"parts/*\"]\nexclude = [\"wheel\"]\n";
    write(root, "Cargo.toml", manifest);
    one.package("turns", "low = { path = \"../../wheel/parts/low\" }\n", "pub fn n() -> u32 { low::n() }");
    fs::remove_dir_all(root.join("parts/top")).unwrap();
    fs::remove_dir_all(root.join("parts/low")).unwrap();
    commit(root);
    write(root, ".cargo/config.toml", "[env]\nWORD = \"word\"\n");
    write(root, ".git/info/exclude", ".cargo\n");
    assert_eq!(built(root), ["low", "near", "turns"]);

    // Nothing asks the address of the submodule.
    let gone = wheel.root.with_file_name("gone");
    fs::rename(&wheel.root, &gone).unwrap();
    tool(root, &["worktree", "two"]);
    let two = root.with_file_name("two");
    assert!(two.join(".cargo/config.toml").is_file() && two.join("Cargo.lock").is_file());
    assert_eq!(good(&two, "git", &["status", "--porcelain"]), "");
    assert_eq!(good(&two.join("wheel"), "git", &["remote", "get-url", "origin"]), url);
    assert_eq!(built(&two), [""; 0]);

    // A commit in the submodule, on a branch of its own, goes away with it.
    write(&two.join("wheel"), "new.txt", "work");
    says(&refused(root, &["worktree", "--remove", "two"]), &["not committed: wheel"]);
    good(&two.join("wheel"), "git", &["config", "status.showUntrackedFiles", "no"]);
    says(&refused(root, &["worktree", "--remove", "two"]), &["two/wheel has work", "not committed: new.txt"]);
    good(&two.join("wheel"), "git", &["checkout", "-q", "-b", "fix"]);
    commit(&two.join("wheel"));
    commit(&two);
    says(&refused(root, &["worktree", "--remove", "two"]), &["two/wheel has 1 commit that is on no remote", "push"]);
    fs::rename(&gone, &wheel.root).unwrap();
    good(&two.join("wheel"), "git", &["push", "-q", "origin", "fix"]);
    tool(root, &["worktree", "--remove", "two"]);
    assert!(!two.exists());

    // Now the branch `two` needs a commit that the submodule here has never seen.
    fs::rename(&wheel.root, &gone).unwrap();
    says(&tool(root, &["worktree", "two"]), &["wheel is empty", "`origin` did not give it: git submodule update"]);
    assert_eq!(fs::read_dir(two.join("wheel")).unwrap().count(), 0);
    tool(root, &["worktree", "--remove", "two"]);
    fs::rename(&gone, &wheel.root).unwrap();
    tool(root, &["worktree", "two"]);
    assert!(two.join("wheel/new.txt").is_file());
    assert_eq!(good(&two.join("wheel"), "git", &["remote", "get-url", "origin"]), url);
    tool(root, &["worktree", "--remove", "two"]);

    // What nobody but the submodule here has is no work of the new worktree, and does not go away with it.
    good(&root.join("wheel"), "git", &["checkout", "-q", "-b", "own"]);
    write(&root.join("wheel"), "own.txt", "own");
    commit(&root.join("wheel"));
    good(&root.join("wheel"), "git", &["tag", "mine"]);
    commit(root);
    tool(root, &["worktree", "three"]);
    let three = root.with_file_name("three/wheel");
    assert!(three.join("own.txt").is_file());
    assert_eq!(good(&three, "git", &["for-each-ref", "refs/heads"]), "");
    tool(root, &["worktree", "--remove", "three"]);
    tool(root, &["worktree", "three"]);
    write(&three, "more.txt", "more");
    commit(&three);
    good(&root.with_file_name("three"), "git", &["commit", "-qam", "more"]);
    says(&refused(root, &["worktree", "--remove", "three"]), &["three/wheel has 1 commit that is on no remote"]);
}

/// A disposable Cargo build. Age each file and folder, as a rebuild need not touch the top directory.
fn age(path: &Path) {
    if path.is_symlink() {
        return;
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).unwrap() {
            age(&entry.unwrap().path());
        }
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_hours(25);
    fs::File::open(path).unwrap().set_modified(old).unwrap();
}

fn finished(root: &Path, name: &str) -> PathBuf {
    tool(root, &["worktree", name]);
    let tree = root.with_file_name(name);
    write(&tree, "target/debug/.cargo-build-lock", "");
    write(&tree, "target/debug/.cargo-lock", "");
    write(&tree, "target/debug/deps/code.o", "code");
    age(&tree.join("target"));
    tree
}

const CLEAN: &[&str] = &["worktree", "--clean", "two"];

#[test]
fn clean_keeps_tracked_files_even_if_git_spells_target_differently() {
    let one = Repository::new();
    let root = &one.root;
    write(root, "Target/keep", "tracked");
    good(root, "git", &["add", "-f", "Target/keep"]);
    good(root, "git", &["commit", "-qm", "keep"]);
    let two = finished(root, "two");
    assert!(good(&two, "git", &["status", "--porcelain"]).is_empty());
    says(&refused(root, CLEAN), &["kept", "git tracks files in target"]);
    assert_eq!(fs::read_to_string(two.join("Target/keep")).unwrap(), "tracked");
    assert!(two.join("target/debug/deps/code.o").is_file());
}

#[test]
fn clean_rechecks_the_checkout_after_inspecting_the_build() {
    use std::os::unix::fs::PermissionsExt;
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let debug = two.join("target/debug");
    let deps = debug.join("deps");
    let artifact = deps.join("code.o");
    let admin = PathBuf::from(good(&two, "git", &["rev-parse", "--absolute-git-dir"]));
    fs::write(deps.join("sibling.o"), "keep").unwrap();
    age(&deps);
    let tools = root.with_file_name("tools");
    // Change the checkout or the ignored output during a Git check, even
    // after the last worktree list. The target folder's timestamp stays put.
    write(
        &tools,
        "git",
        r#"#!/bin/sh
set -e
PATH="$REAL_PATH"
git "$@"
if [ "$CHANGE" = output ] || [ "$CHANGE" = guard ]; then
    [ "$4" = ls-files ] || exit 0
else
    [ "$3 $4" = "worktree list" ] || exit 0
fi
count=0
if [ -f "$POINT" ]; then
    count=$(cat "$POINT")
    [ "$count" != changed ] || exit 0
fi
count=$((count + 1))
if [ "$count" -lt "$WHEN" ]; then
    echo "$count" > "$POINT"
else
    case "$CHANGE" in
        branch) git -C "$TREE" switch -qc other ;;
        lock) git -C "$TREE" worktree lock . ;;
        dirty) echo changed > "$TREE/note.txt" ;;
        track) git -C "$TREE" add -f target/debug/deps/code.o ;;
        guard)
            test -f "$ADMIN/index.lock"
            if git -C "$TREE" add -f target/debug/deps/code.o 2>"$POINT.failed"; then exit 42; fi
            echo changed > "$TREE/note.txt" ;;
        marker) cp "$TREE/.git" "$TREE/copy" && mv "$TREE/copy" "$TREE/.git" ;;
        output|rewrite) printf redo > "$TREE/target/debug/deps/code.o" ;;
        add|replace)
            deps="$TREE/target/debug/deps"
            touch -r "$deps" "$POINT.stamp"
            if [ "$CHANGE" = add ]; then
                printf new > "$deps/new.o"
            else
                printf swap > "$POINT.new"
                touch -r "$deps/code.o" "$POINT.new"
                mv "$POINT.new" "$deps/code.o"
            fi
            touch -r "$POINT.stamp" "$deps" ;;
        link)
            touch -r "$TREE/target/debug" "$POINT.stamp"
            mv "$TREE/target/debug/deps" "$POINT.saved"
            ln -s missing "$TREE/target/debug/deps"
            touch -r "$POINT.stamp" "$TREE/target/debug" ;;
        job) printf '1\nlong\nRuns\n0\n%s\ncompile\n' "$TREE/parts" > "$RECORD" ;;
    esac
    echo changed > "$POINT"
fi
"#,
    );
    fs::set_permissions(tools.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let with_tools = std::env::join_paths([tools.clone()].into_iter().chain(std::env::split_paths(&path))).unwrap();
    let jobs = root.with_file_name("line").join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let ticket = jobs.join("00000000000000000001-1-0");
    let record = ticket.with_extension("txt");
    let held = fs::File::create(&ticket).unwrap();
    held.lock().unwrap();
    fs::write(&record, format!("1\nlong\nRuns\n0\n{}\ncompile\n", root.display())).unwrap();
    for (change, when) in [
        ("branch", 2),
        ("lock", 2),
        ("dirty", 2),
        ("marker", 2),
        ("output", 2),
        ("output", 3),
        ("lock", 3),
        ("lock", 4),
        ("dirty", 3),
        ("dirty", 4),
        ("track", 4),
        ("guard", 4),
        ("link", 3),
        ("link", 4),
        ("rewrite", 3),
        ("rewrite", 4),
        ("add", 3),
        ("add", 4),
        ("replace", 3),
        ("replace", 4),
        ("job", 4),
    ] {
        // touch -r can copy only whole seconds on some systems. Replacing
        // code.o preserves both its size and timestamp and that of its parent.
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        for path in [&debug, &deps, &artifact] {
            fs::File::open(path).unwrap().set_modified(old).unwrap();
        }
        let point = tools.join(format!("{change}-{when}"));
        let out = command(root, env!("CARGO_BIN_EXE_agentengine"), CLEAN)
            .env("PATH", &with_tools)
            .env("REAL_PATH", &path)
            .env("TREE", &two)
            .env("ADMIN", &admin)
            .env("CHANGE", change)
            .env("WHEN", when.to_string())
            .env("RECORD", &record)
            .env("POINT", &point)
            .output()
            .unwrap();
        assert_eq!(fs::read_to_string(&point).unwrap(), "changed\n");
        assert_eq!(out.status.code(), Some(1), "{change} at {when}: {out:?}");
        let error = String::from_utf8(out.stderr).unwrap();
        says(&error, &["kept"]);
        assert!(!admin.join("index.lock").exists(), "{change} at {when}");
        assert!(debug.join(".cargo-build-lock").is_file() && debug.join(".cargo-lock").is_file());
        if change == "link" {
            says(&error, &["deps is a link or special file"]);
            assert!(deps.is_symlink());
            fs::remove_file(&deps).unwrap();
            fs::rename(point.with_extension("saved"), &deps).unwrap();
        }
        assert_eq!(fs::read_to_string(deps.join("sibling.o")).unwrap(), "keep");
        let expected = match change {
            "output" | "rewrite" => "redo",
            "replace" => "swap",
            _ => "code",
        };
        assert_eq!(fs::read_to_string(&artifact).unwrap(), expected);
        match change {
            "branch" => good(&two, "git", &["switch", "-q", "two"]),
            "lock" => {
                says(&error, &["worktree or build changed"]);
                good(&two, "git", &["worktree", "unlock", "."])
            }
            "track" => {
                says(&error, &["git tracks files in target"]);
                assert_eq!(good(&two, "git", &["ls-files", "target"]), "target/debug/deps/code.o");
                good(&two, "git", &["restore", "--staged", "target"])
            }
            "dirty" | "guard" => {
                if change == "guard" {
                    says(&fs::read_to_string(point.with_extension("failed")).unwrap(), &["index.lock"]);
                    assert!(good(&two, "git", &["ls-files", "target"]).is_empty());
                }
                says(&error, &["not committed"]);
                assert_eq!(fs::read_to_string(two.join("note.txt")).unwrap(), "changed\n");
                good(&two, "git", &["restore", "note.txt"])
            }
            "job" => {
                says(&error, &["still uses this worktree"]);
                continue;
            }
            "output" | "rewrite" | "replace" => {
                if change == "replace" {
                    says(&error, &["code.o", "changed"]);
                } else {
                    says(&error, &["code.o", "last 24 hours"]);
                }
                fs::write(&artifact, "code").unwrap();
                continue;
            }
            "add" => {
                assert_eq!(fs::read_to_string(deps.join("new.o")).unwrap(), "new");
                fs::remove_file(deps.join("new.o")).unwrap();
                continue;
            }
            _ => continue,
        };
    }
    drop(held);
    says(&tool(root, CLEAN), &["removed", "target"]);
    assert!(!admin.join("index.lock").exists());
}

#[test]
fn clean_releases_the_index_and_profile_guards_on_interrupt_and_termination() {
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let admin = PathBuf::from(good(&two, "git", &["rev-parse", "--absolute-git-dir"]));
    let profile = two.join("target/debug");
    let missing = profile.join(".cargo-build-lock");
    fs::remove_file(&missing).unwrap();
    let tools = root.with_file_name("tools");
    // The wrapper is a child of this disposable --clean process. Signal
    // that process alone once it owns both transient names. On TERM, keep
    // its Git pipes open forever. Nobody opens the FIFO for writing.
    write(
        &tools,
        "git",
        r#"#!/bin/sh
set -e
PATH="$REAL_PATH"
git "$@"
[ "$4" = ls-files ] && [ -f "$ADMIN/index.lock" ] || exit 0
test -f "$MISSING"
if [ "$SIGNAL" = TERM ]; then mkfifo "$POINT.wait"; fi
echo "$$" > "$POINT.pid"
echo "$SIGNAL" > "$POINT"
kill -"$SIGNAL" "$PPID"
if [ "$SIGNAL" = INT ]; then exit 130; fi
exec cat "$POINT.wait"
"#,
    );
    fs::set_permissions(tools.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var_os("PATH").unwrap();
    let with_tools = std::env::join_paths([tools.clone()].into_iter().chain(std::env::split_paths(&path))).unwrap();
    for signal in ["TERM", "INT"] {
        age(&profile);
        let point = tools.join(signal);
        let mut child = command(root, env!("CARGO_BIN_EXE_agentengine"), CLEAN)
            .env("PATH", &with_tools)
            .env("REAL_PATH", &path)
            .env("ADMIN", &admin)
            .env("MISSING", &missing)
            .env("SIGNAL", signal)
            .env("POINT", &point)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let wrapper = || {
            let text = fs::read_to_string(point.with_extension("pid")).ok()?;
            Pid::from_raw(text.trim().parse().ok()?)
        };
        let began = Instant::now();
        let mut sent = None;
        while child.try_wait().unwrap().is_none() {
            if point.exists() {
                sent.get_or_insert_with(Instant::now);
            }
            if began.elapsed() > Duration::from_secs(20) || sent.is_some_and(|at| at.elapsed() > Duration::from_secs(3))
            {
                // On a regression, stop only the wrapper still parented by
                // this test's cleanup command. Never leave a FIFO reader.
                if let Some(pid) = wrapper() {
                    let (_, parent) = call(root, "ps", &["-p", &pid.as_raw_pid().to_string(), "-o", "ppid="]);
                    if parent.trim() == child.id().to_string() {
                        let _ = kill_process(pid, Signal::KILL);
                    }
                }
                let _ = child.kill();
                child.wait().unwrap();
                panic!("cleanup stalled on SIG{signal}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(test_kill_process(wrapper().unwrap()), Err(rustix::io::Errno::SRCH));
        assert_eq!(fs::read_to_string(point).unwrap().trim(), signal);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        says(&String::from_utf8(out.stderr).unwrap(), &["kept", &format!("cleanup interrupted by SIG{signal}")]);
        assert!(!admin.join("index.lock").exists() && !missing.exists());
        assert!(profile.join(".cargo-lock").is_file());
        assert_eq!(fs::read_to_string(profile.join("deps/code.o")).unwrap(), "code");
        good(&two, "git", &["add", "-f", "target/debug/deps/code.o"]);
        good(&two, "git", &["restore", "--staged", "target"]);
    }
    age(&profile);
    says(&tool(root, CLEAN), &["removed", "target"]);
    assert!(!admin.join("index.lock").exists());
}

#[test]
fn clean_never_adopts_an_existing_lock_or_a_custom_or_linked_index() {
    use std::os::unix::fs::symlink;
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let admin = PathBuf::from(good(&two, "git", &["rev-parse", "--absolute-git-dir"]));
    let lock = admin.join("index.lock");
    let index = admin.join("index");
    let saved = admin.join("saved");
    let original = fs::read(&index).unwrap();
    let artifact = two.join("target/debug/deps/code.o");
    for bytes in ["", "another writer"] {
        fs::write(&lock, bytes).unwrap();
        says(&refused(root, CLEAN), &["kept", "index.lock"]);
        assert_eq!(fs::read_to_string(&lock).unwrap(), bytes);
        assert!(artifact.is_file());
        fs::remove_file(&lock).unwrap();
    }
    let out = command(root, env!("CARGO_BIN_EXE_agentengine"), CLEAN).env("GIT_INDEX_FILE", &saved).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    says(&String::from_utf8(out.stderr).unwrap(), &["kept", "Git index"]);
    assert!(artifact.is_file() && !saved.exists() && !lock.exists());
    fs::rename(&index, &saved).unwrap();
    symlink(&saved, &index).unwrap();
    says(&refused(root, CLEAN), &["kept"]);
    assert!(index.is_symlink() && artifact.is_file() && !lock.exists());
    assert_eq!(fs::read(&saved).unwrap(), original);
    fs::remove_file(&index).unwrap();
    fs::rename(&saved, &index).unwrap();
    says(&tool(root, CLEAN), &["removed", "target"]);
    assert!(!lock.exists() && !artifact.exists());
    assert_eq!(fs::read(&index).unwrap(), original);
}

#[test]
fn clean_requires_the_complete_squash_and_keeps_the_worktree_and_branch() {
    let one = Repository::new();
    let root = &one.root;
    write(root, ".gitignore", "target\nCargo.lock\n.x\n");
    commit(root);
    let two = finished(root, "two");
    let build = two.join("target/debug/deps/code.o");
    write(&two, ".x/log", "keep");
    write(&two, "added", "first");
    commit(&two);
    write(&two, "second", "second");
    commit(&two);
    let head = good(&two, "git", &["rev-parse", "HEAD"]);
    // An intervening commit and an unrelated later commit do not change the squash.
    write(root, "other", "before");
    commit(root);
    says(&refused(root, CLEAN), &["kept", "merged into main"]);
    good(root, "git", &["merge", "-q", "--squash", "two"]);
    commit(root);
    write(root, "other", "after");
    commit(root);
    // A change that is just a prefix of the squash has no matching commit.
    good(root, "git", &["worktree", "add", "-qb", "first", "../first", "two^"]);
    let first = root.with_file_name("first");
    write(&first, "target/debug/.cargo-lock", "");
    age(&first.join("target"));
    says(&refused(root, &["worktree", "--clean", "first"]), &["merged into main"]);
    assert!(first.join("target").is_dir());
    // A further unmatched commit also refuses the cleanup.
    good(&two, "git", &["switch", "-qc", "extra"]);
    write(&two, "third", "extra");
    commit(&two);
    says(&refused(root, CLEAN), &["merged into main"]);
    assert!(build.is_file());
    good(&two, "git", &["switch", "-q", "two"]);
    let value: serde_json::Value =
        serde_json::from_str(&tool(root, &["worktree", "--clean", "two", "--json"])).unwrap();
    assert_eq!(value["cleaned"], two.join("target").to_str().unwrap());
    assert!(!two.join("target").exists());
    assert_eq!(fs::read_to_string(two.join(".x/log")).unwrap(), "keep");
    assert_eq!(fs::read_to_string(two.join("added")).unwrap(), "first");
    assert_eq!(good(&two, "git", &["branch", "--show-current"]), "two");
    assert_eq!(good(&two, "git", &["rev-parse", "HEAD"]), head);
    assert!(first.join("target").is_dir());
}

#[test]
fn clean_refuses_dirty_recent_locked_or_busy_builds_including_nested_jobs() {
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let build = two.join("target/debug/deps/code.o");
    let kept = |part: &str| {
        says(&refused(root, CLEAN), &["kept", part]);
        assert!(build.is_file());
    };
    for args in [&["worktree", "--clean", "--remove", "two"][..], &["worktree", "--clean", "two", "--branch", "new"]] {
        says(&refused(root, args), &["--clean", "only a name"]);
        assert!(build.is_file());
    }
    refused(root, &["worktree", "--clean=other", "two"]);
    assert!(build.is_file());
    says(&refused(&two, &["worktree", "--clean", "one"]), &["no worktree"]);
    good(root, "git", &["config", "status.showUntrackedFiles", "no"]);
    write(&two, "new", "work");
    kept("not committed");
    fs::remove_file(two.join("new")).unwrap();
    write(&two, "note.txt", "change");
    kept("not committed");
    good(&two, "git", &["restore", "note.txt"]);
    write(&two, "target/debug/deps/code.o", "new");
    kept("last 24 hours");
    age(&build);
    for name in [".cargo-build-lock", ".cargo-lock"] {
        let lock = fs::File::open(two.join("target/debug").join(name)).unwrap();
        lock.lock().unwrap();
        kept("a build holds");
    }
    let mut job = command(
        &two.join("parts/low"),
        env!("CARGO_BIN_EXE_agentengine"),
        &["turn", "--", "sh", "-c", "echo ready; read value || true"],
    )
    .env_remove("AGENTENGINE_TURN")
    .env("AGENTENGINE_TURNS", root.with_file_name("line"))
    .env("AGENTENGINE_FREE_GB", "0")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .spawn()
    .unwrap();
    let ready = BufReader::new(job.stdout.take().unwrap()).lines().next().unwrap().unwrap();
    assert_eq!(ready, "ready");
    kept("still uses this worktree");
    drop(job.stdin.take());
    assert!(job.wait().unwrap().success());
    good(root, "git", &["worktree", "lock", "../two"]);
    kept("locked");
    good(root, "git", &["worktree", "unlock", "../two"]);
    says(&tool(root, CLEAN), &["removed", "target", "worktree and branch stay"]);
    assert!(!build.exists() && two.join("Cargo.toml").is_file());
}

#[test]
fn clean_needs_a_readable_line_and_counts_resting_jobs_too() {
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let build = two.join("target/debug/deps/code.o");
    let out = command(root, env!("CARGO_BIN_EXE_agentengine"), CLEAN).env("AGENTENGINE_TURNS", "off").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    says(&String::from_utf8(out.stderr).unwrap(), &["kept", "line is off"]);
    let jobs = root.with_file_name("line").join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let ticket = jobs.join("00000000000000000001-1-0");
    let lock = fs::File::create(&ticket).unwrap();
    lock.lock().unwrap();
    let record = ticket.with_extension("txt");
    fs::write(&record, "1\nlong\nbroken\n0\n/\nunknown\n").unwrap();
    says(&refused(root, CLEAN), &["kept", "cannot check jobs", "cannot read job"]);
    fs::write(&record, "1\nlong\nRuns\n0\n\nunknown\n").unwrap();
    says(&refused(root, CLEAN), &["kept", "cannot locate"]);
    let folder = two.join("parts");
    fs::write(&record, format!("1\nlong\nRests\n0\n{}\nbuild\n", folder.display())).unwrap();
    says(&refused(root, CLEAN), &["kept", "still uses this worktree"]);
    // -C also selects the base of a relative line when cleanup runs in the foreground.
    let out =
        command(&root.join("parts"), env!("CARGO_BIN_EXE_agentengine"), &["-C", "..", "worktree", "--clean", "two"])
            .env("AGENTENGINE_TURNS", "../line")
            .output()
            .unwrap();
    assert_eq!(out.status.code(), Some(1));
    says(&String::from_utf8(out.stderr).unwrap(), &["kept", "still uses this worktree"]);
    assert!(build.is_file());
    drop(lock);
    says(&tool(root, &["worktree", "--clean=two"]), &["removed", "target"]);
    assert!(!build.exists() && ticket.is_file() && record.is_file());
}

#[test]
fn a_command_owns_its_checkout_even_on_another_line_or_after_quiet_expires() {
    let one = Repository::new();
    let root = &one.root;
    write(root, ".gitignore", "target\nCargo.lock\n.x\n");
    commit(root);
    let two = finished(root, "two");
    let shared = root.with_file_name("line");
    for setting in [Path::new(".x/line"), Path::new("off"), &shared] {
        let quiet = setting == shared.as_path();
        let mut words = vec!["turn"];
        if quiet {
            words.extend(["--quiet", "--for", "1ms"]);
        }
        words.extend(["--", "sh", "-c", "echo ready; read value || true"]);
        let mut job = command(&two.join("parts/low"), env!("CARGO_BIN_EXE_agentengine"), &words)
            .env_remove("AGENTENGINE_TURN")
            .env("AGENTENGINE_TURNS", setting)
            .env("AGENTENGINE_FREE_GB", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let ready = BufReader::new(job.stdout.take().unwrap()).lines().next().unwrap().unwrap();
        assert_eq!(ready, "ready");
        if quiet {
            let line = agentengine_turns::Line::at(&shared, 4).unwrap();
            crate::helper::wait_until("quiet has released its ticket", || line.jobs().is_empty());
        }
        says(&refused(root, CLEAN), &["kept", "still uses this worktree"]);
        assert!(two.join("target/debug/deps/code.o").is_file());
        drop(job.stdin.take());
        assert!(job.wait().unwrap().success());
    }
    // A new job cannot slip in after the cleaner has its exclusive lock.
    let marker = fs::File::open(two.join(".git")).unwrap();
    marker.lock().unwrap();
    let out = command(&two, env!("CARGO_BIN_EXE_agentengine"), &["turn", "--", "echo", "started"])
        .env("AGENTENGINE_TURNS", "off")
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    says(&String::from_utf8(out.stderr).unwrap(), &["worktree is being cleaned"]);
    drop(marker);
    says(&tool(root, CLEAN), &["removed", "target"]);
}

#[test]
fn a_trailing_space_in_the_callers_repository_cannot_select_its_sibling() {
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let other = root.with_file_name("one ");
    write(&other, "note", "other repository");
    good(&other, "git", &["init", "-q", "-b", "main"]);
    commit(&other);
    says(&refused(&other, CLEAN), &["no worktree"]);
    assert!(two.join("target/debug/deps/code.o").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_git_path_is_never_resolved_by_replacing_bytes() {
    use std::os::unix::ffi::OsStringExt;
    let one = Repository::new();
    let root = one.root.with_file_name("one\u{fffd}");
    fs::rename(&one.root, &root).unwrap();
    let two = finished(&root, "two");
    let other = root.with_file_name(std::ffi::OsString::from_vec(b"one\xff".to_vec()));
    fs::create_dir(&other).unwrap();
    good(&other, "git", &["init", "-q", "-b", "main"]);
    good(&other, "git", &["commit", "-q", "--allow-empty", "-m", "other"]);
    says(&refused(&other, CLEAN), &["non-UTF-8"]);
    assert!(two.join("target/debug/deps/code.o").is_file());
}

#[test]
fn clean_checks_untracked_files_in_an_ignored_submodule() {
    let one = Repository::new();
    let inner = Repository::new();
    let root = &one.root;
    let url = inner.root.to_str().unwrap();
    good(root, "git", &["-c", "protocol.file.allow=always", "submodule", "add", "-q", url, "inner"]);
    commit(root);
    let two = finished(root, "two");
    good(&two, "git", &["config", "submodule.inner.ignore", "all"]);
    good(&two.join("inner"), "git", &["config", "status.showUntrackedFiles", "no"]);
    write(&two, "inner/new", "work");
    says(&refused(root, CLEAN), &["kept", "not committed"]);
    assert!(two.join("target/debug/deps/code.o").is_file());
    assert_eq!(fs::read_to_string(two.join("inner/new")).unwrap(), "work");
}

#[test]
fn clean_never_follows_a_link_or_deletes_a_tracked_or_unidentified_target() {
    use std::os::unix::fs::symlink;
    let one = Repository::new();
    let root = &one.root;
    let two = finished(root, "two");
    let target = two.join("target");
    let other = root.with_file_name("other");
    write(&other, "keep", "safe");
    symlink(&other, target.join("link")).unwrap();
    age(&target);
    says(&refused(root, CLEAN), &["link or special file"]);
    fs::remove_file(target.join("link")).unwrap();
    fs::rename(&target, two.join("saved")).unwrap();
    symlink(&other, &target).unwrap();
    says(&refused(root, CLEAN), &["link or special file"]);
    fs::remove_file(&target).unwrap();
    fs::rename(two.join("saved"), &target).unwrap();
    age(&target);
    symlink(&two, root.with_file_name("alias")).unwrap();
    says(&refused(root, &["worktree", "--clean", "alias"]), &["link or special file"]);
    good(root, "git", &["worktree", "add", "-qb", "another", "../sub/two"]);
    says(&refused(root, CLEAN), &["ambiguous", "with its path"]);
    let explicit = &["worktree", "--clean", "../two"];
    good(&two, "git", &["add", "-f", "target/debug/deps/code.o"]);
    says(&refused(root, explicit), &["git tracks files in target"]);
    good(&two, "git", &["restore", "--staged", "target"]);
    for name in [".cargo-build-lock", ".cargo-lock"] {
        fs::remove_file(target.join("debug").join(name)).unwrap();
    }
    age(&target);
    says(&refused(root, explicit), &["no Cargo build lock or cache tag"]);
    assert!(target.join("debug/deps/code.o").is_file());
    assert_eq!(fs::read_to_string(other.join("keep")).unwrap(), "safe");
}

/// A worktree whose build was just made, with a clone and a trial game in its scratch folder.
fn tried(one: &Repository, name: &str) -> PathBuf {
    let tree = finished(&one.root, name);
    let scratch = tree.join("target/scratch");
    write(&scratch, "game/src/main.rs", "fn main() {}");
    write(&scratch, "game/target/debug/.cargo-lock", "");
    write(&scratch, "game/examples/picture.png", "picture");
    good(&one.root, "git", &["clone", "-q", ".", scratch.join("clone").to_str().unwrap()]);
    good(&scratch.join("clone"), "git", &["worktree", "add", "-q", "--detach", "../beside"]);
    tree
}

#[test]
fn an_agent_cleans_its_own_build_with_clones_and_trials_at_once() {
    use std::os::unix::fs::symlink;
    let one = Repository::new();
    let root = &one.root;
    let two = tried(&one, "two");
    let scratch = two.join("target/scratch");
    write(root.parent().unwrap(), "elsewhere/keep", "safe");
    symlink(root.with_file_name("elsewhere"), scratch.join("game/linked")).unwrap();
    symlink(root.with_file_name("elsewhere/keep"), scratch.join("game/file")).unwrap();
    symlink("nowhere", scratch.join("game/broken")).unwrap();
    // Others have to wait for a day, and nobody cleans the main checkout.
    says(&refused(root, CLEAN), &["kept", "last 24 hours"]);
    says(&refused(root, &["worktree", "--clean", "."]), &["main checkout"]);
    // Any program that waits. Of its own, a Mac ends a copy.
    let program = scratch.join("game/program");
    fs::copy(env!("CARGO_BIN_EXE_agentengine"), &program).unwrap();
    // As `cargo run` does, with a relative path.
    let mut game = command(&two, "target/scratch/game/program", &["mcp"]);
    game.stdin(Stdio::piped()).stdout(Stdio::null());
    // Linux refuses it while a child of another test still holds the file that was just written.
    let mut game = loop {
        match game.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::yield_now(),
            game => break game.unwrap(),
        }
    };
    let said = refused(&two, &["worktree", "--clean", "."]);
    assert!(game.try_wait().unwrap().is_none());
    game.kill().unwrap();
    game.wait().unwrap();
    says(&said, &["kept", "still uses", "game/program"]);
    assert!(scratch.join("clone/note.txt").is_file());
    says(&tool(&two.join("parts"), &["worktree", "--clean", "."]), &["removed", "two/target", "branch stay"]);
    assert!(!two.join("target").exists() && two.join("note.txt").is_file());
    assert_eq!(fs::read_to_string(root.with_file_name("elsewhere/keep")).unwrap(), "safe");
}

#[test]
fn what_games_make_again_goes_with_the_build_and_what_they_saved_stays() {
    use std::os::unix::fs::symlink;
    let one = Repository::new();
    let root = &one.root;
    write(root, ".gitignore", "target\n.x/\n");
    write(root, "zoo/game/Cargo.toml", "");
    write(root, "sure/.x/assets/tracked", "safe");
    good(root, "git", &["add", "-f", "sure/.x/assets/tracked"]);
    commit(root);
    let two = finished(root, "two");
    // One before `target` by its name, one after it, and one that hides its folder by itself, as in a new game.
    write(&two, "kits/.x/assets/blobs/1", "cooked");
    write(&two, "zoo/game/.x/start/cards/.x/assets/.cargo-lock", "cooked");
    write(&two, "zoo/game/.x/start/cards/src/main.rs", "copy");
    symlink(root.join("note.txt"), two.join("zoo/game/.x/start/cards/src/linked.rs")).unwrap();
    write(&two, "zoo/game/.x/run.lock", "");
    fs::create_dir_all(two.join("zoo/game/.x/crash")).unwrap();
    let x = [two.join("kits/.x"), two.join("zoo/game/.x")];
    let gone = |is_gone: bool| {
        let parts = [x[0].join("assets"), x[1].join("start")];
        assert!(parts.iter().all(|part| part.exists() != is_gone), "{parts:?}");
    };
    // Others wait for a day, also for a game that ran since the last build.
    says(&refused(root, CLEAN), &["kept", "last 24 hours"]);
    gone(false);
    x.iter().for_each(|x| age(x));
    let row = || -> serde_json::Value {
        let value: serde_json::Value = serde_json::from_str(&tool(root, &["worktree", "--json"])).unwrap();
        value["worktrees"].as_array().unwrap().iter().find(|row| row["branch"] == "two").unwrap().clone()
    };
    assert_eq!(
        row()["build"],
        4 + 6 + 6 + 4 + fs::read_link(x[1].join("start/cards/src/linked.rs")).unwrap().as_os_str().len()
    );
    // Somebody has played one of the copies, and a repository can be anywhere.
    write(&x[1], "start/cards/.x/saves/one.json", "saved");
    write(&x[0], "saves/two.json", "saved");
    write(&x[0], "my.play", "step 5");
    good(&x[0].join("assets"), "git", &["init", "-q", "made"]);
    write(&x[0], "assets/made/idea", "work");
    let clean = &["worktree", "--clean", "."];
    says(&refused(&two, clean), &["assets/made has work that is not committed"]);
    fs::remove_dir_all(x[0].join("assets/made")).unwrap();
    let said = tool(&two, clean);
    says(&said, &["removed", "two/target", "0 MB of it from `.x`", "Left", "kits/.x/my.play, kits/.x/saves, "]);
    says(&said, &["zoo/game/.x/start because of zoo/game/.x/start/cards/.x/saves"]);
    assert!(!said.contains(".x/crash") && !said.contains("run.lock") && !two.join("target").exists(), "{said}");
    assert!(!x[0].join("assets").exists() && x[1].join("start/cards/src/main.rs").is_file());
    assert_eq!(fs::read_to_string(x[0].join("saves/two.json")).unwrap(), "saved");
    // Without the saved game in it, the copy goes too. Nothing is built any more, which is no reason to keep it.
    fs::remove_dir_all(x[1].join("start/cards/.x/saves")).unwrap();
    // A link keeps the time at which it was made.
    fs::remove_file(x[1].join("start/cards/src/linked.rs")).unwrap();
    x.iter().for_each(|x| age(x));
    assert!(row()["clean"].is_string(), "{}", row());
    says(&tool(&two, clean), &["removed", "from `.x` of games in", "Left"]);
    gone(true);
    says(&refused(&two, clean), &["nothing is built", "kits/.x/my.play"]);
    // What a bot needed hours for stays, and the picture that somebody took. What lies beside such a picture is no more.
    write(&x[0], "playtest/1-crash.play", "step 5");
    write(&x[0], "shots/before.png", "");
    write(&x[1], "playtest/report.json", "");
    write(&x[1], "shots/t12.png", "");
    write(&x[1], "start/cards/.x/shots/before.png", "");
    (0..9).for_each(|i| write(&x[1], &format!("new-{i}/file"), ""));
    let said = tool(&two, clean);
    says(&said, &["playtest because of kits/.x/playtest/1-crash.play", "shots because of", "and 5 more"]);
    assert!(x[0].join("playtest/1-crash.play").exists() && x[0].join("shots/before.png").exists(), "{said}");
    assert!(["playtest", "shots", "start"].iter().all(|name| !x[1].join(name).exists()), "{said}");
    assert_eq!(fs::read_to_string(two.join("sure/.x/assets/tracked")).unwrap(), "safe");
    assert!(two.join("zoo/game/Cargo.toml").is_file() && root.join("note.txt").is_file());
}

#[test]
fn a_worktree_with_saved_games_goes_only_with_a_clear_word() {
    let (one, wheel) = (Repository::new(), Repository::new());
    let root = &one.root;
    write(root, ".gitignore", ".x/\npriv/\n");
    write(root, "sure/.x/tracked", "safe");
    good(root, "git", &["add", "-f", "sure/.x/tracked"]);
    let url = wheel.root.to_str().unwrap();
    good(root, "git", &["-c", "protocol.file.allow=always", "submodule", "--quiet", "add", url, "wheel"]);
    commit(root);
    tool(root, &["worktree", "two"]);
    let two = root.with_file_name("two");
    let remove = &["worktree", "--remove", "two"];
    write(&two, "game/.x/assets/blobs/1", "cooked");
    write(&two, "game/.x/run.lock", "");
    write(&two, "game/.x/saves/one.json", "saved");
    write(&two, "game/.x/rounds.jsonl", "{}");
    write(&two, "game/.x/rounds.old.jsonl/mine", "no log");
    write(&two, "game/.x/playtest/1-crash.play", "step 5");
    // A submodule goes away too, and so do its games.
    let info = good(&two.join("wheel"), "git", &["rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]);
    write(Path::new("/"), info.trim().trim_start_matches('/'), ".x/\n");
    write(&two, "wheel/kits/.x/my.play", "step 5");
    let said = refused(root, remove);
    let crash = "game/.x/playtest because of game/.x/playtest/1-crash.play";
    says(&said, &["saved games", crash, ", game/.x/rounds.old.jsonl, game/.x/saves"]);
    says(&said, &[", wheel/kits/.x/my.play", "copy", "--remove two --delete-saves"]);
    assert!(!said.contains("assets") && !said.contains("run.lock") && !said.contains("rounds.jsonl"), "{said}");
    fs::remove_dir_all(two.join("game/.x/rounds.old.jsonl")).unwrap();
    fs::remove_dir_all(two.join("game/.x/saves")).unwrap();
    fs::remove_dir_all(two.join("game/.x/playtest")).unwrap();
    says(&refused(root, remove), &["two has", ": wheel/kits/.x/my.play"]);
    // The word is for games. Work in a repository is told apart from it.
    good(&two.join("game/.x/assets"), "git", &["init", "-q", "made"]);
    write(&two, "game/.x/assets/made/idea", "work");
    let word = &["worktree", "--remove", "two", "--delete-saves"];
    says(&refused(root, word), &["assets/made has work that is not committed"]);
    fs::remove_dir_all(two.join("game/.x/assets/made")).unwrap();
    says(&refused(root, &["worktree", "--clean", "two", "--delete-saves"]), &["is for `--remove`"]);
    assert!(two.join("wheel/kits/.x/my.play").is_file());
    says(&tool(root, word), &["two is gone"]);
    assert!(!two.exists());
    // What is made again is no reason to keep it.
    tool(root, &["worktree", "two"]);
    write(&two, "game/.x/assets/blobs/1", "cooked");
    write(&two, "game/.x/kits/use.txt", "how");
    write(&two, "sure/.x/assets/blobs/1", "cooked");
    write(&two, "priv/game/.x/assets/blobs/1", "cooked");
    says(&tool(root, remove), &["two is gone"]);
    // Git is silent about what lies beside a file that it knows, and in a folder that it ignores as a whole. All is
    // named, however much it is, and once more when it is gone.
    let spaced = "../my games/it's";
    tool(root, &["worktree", spaced, "--branch", "three"]);
    let three = root.with_file_name("my games").join("it's");
    (0..9).for_each(|i| write(&three, &format!("game/.x/new-{i}/file"), ""));
    write(&three, "sure/.x/saves/one.json", "saved");
    write(&three, "priv/game/.x/saves/one.json", "saved");
    let said = refused(root, &["worktree", "--remove", spaced]);
    let all = ["game/.x/new-0", "game/.x/new-8", "priv/game/.x/saves", "sure/.x/saves"];
    says(&said, &all);
    assert!(!said.contains("tracked") && said.contains(r"my games/it'\''s' --delete-saves"), "{said}");
    good(&three.join("priv"), "git", &["init", "-q", "made"]);
    write(&three, "priv/made/idea", "work");
    says(&refused(root, &["worktree", "--remove", spaced, "--delete-saves"]), &["priv/made has work"]);
    fs::remove_dir_all(three.join("priv/made")).unwrap();
    says(&refused(root, &["worktree", "--remove", spaced, "--delete-saves=false"]), &["says too much"]);
    says(
        &tool(root, &["worktree", "--remove", spaced, "--delete-saves"]),
        &[&["is gone", "With it went"], &all[..]].concat(),
    );
    assert!(!three.exists());
}

#[test]
fn work_in_the_scratch_folder_that_is_nowhere_else_stays() {
    let one = Repository::new();
    let root = &one.root;
    let two = tried(&one, "two");
    let scratch = two.join("target/scratch");
    let clone = scratch.join("clone");
    let kept = |part: &str| {
        says(&refused(&two, &["worktree", "--clean", "."]), &["kept", "scratch/", part, "delete /"]);
        says(&refused(root, &["worktree", "--remove", "two"]), &["scratch/", part]);
        assert!(clone.join("note.txt").is_file());
    };
    write(&clone, "new.txt", "work");
    kept("not committed");
    good(&clone, "git", &["add", "-A"]);
    good(&clone, "git", &["stash", "-q"]);
    kept("on no remote");
    good(&clone, "git", &["stash", "drop", "-q"]);
    write(&scratch.join("beside"), "new.txt", "work");
    commit(&scratch.join("beside"));
    kept("1 commit that is on no remote");
    good(&scratch.join("beside"), "git", &["push", "-q", "origin", "HEAD:refs/heads/pushed"]);
    good(root, "git", &["worktree", "add", "-q", "--detach", scratch.join("own").to_str().unwrap()]);
    kept("belongs to the repository");
    good(root, "git", &["worktree", "remove", scratch.join("own").to_str().unwrap()]);
    // A worktree elsewhere would lose its index.
    good(&clone, "git", &["worktree", "add", "-q", "--detach", "../../../../away"]);
    kept("has the worktree");
    good(&clone, "git", &["worktree", "remove", "../../../../away"]);
    // A submodule that was given up leaves its commits in the repository around it.
    let inner = Repository::new();
    let url = inner.root.to_str().unwrap();
    good(&clone, "git", &["-c", "protocol.file.allow=always", "submodule", "add", "-q", url, "inner"]);
    good(&clone.join("inner"), "git", &["switch", "-qc", "idea"]);
    write(&clone.join("inner"), "idea", "work");
    commit(&clone.join("inner"));
    good(&clone, "git", &["submodule", "--quiet", "deinit", "-f", "inner"]);
    good(&clone, "git", &["reset", "-q", "--hard"]);
    kept("modules/inner has 1 commit that is on no remote");
    fs::remove_dir_all(clone.join(".git/modules")).unwrap();
    says(&tool(root, &["worktree", "--remove", "two"]), &["two is gone"]);
    assert!(!two.exists());
}

#[test]
fn a_cleanup_that_was_stopped_goes_on_and_one_inside_another_never_reaches_out() {
    use std::os::unix::fs::PermissionsExt;
    let one = Repository::new();
    let root = &one.root;
    let two = tried(&one, "two");
    // A clone of one tag knows no branch of its remote.
    good(root, "git", &["tag", "v1"]);
    let (url, scratch) = (format!("file://{}", root.display()), two.join("target/scratch"));
    good(&scratch, "git", &["clone", "-q", "--depth", "1", "--branch", "v1", &url, "shallow"]);
    good(root, "git", &["worktree", "add", "-qb", "three", "../two/target/three"]);
    let said = refused(&two.join("target/three"), &["worktree", "--clean", two.to_str().unwrap()]);
    says(&said, &["kept", "holds the current one"]);
    good(root, "git", &["worktree", "remove", "../two/target/three"]);
    let shut = |mode| fs::set_permissions(scratch.join("game/src"), fs::Permissions::from_mode(mode)).unwrap();
    shut(0o555);
    says(&refused(&two, &["worktree", "--clean", "."]), &["main.rs"]);
    assert!(two.join("target/debug/.cargo-lock").is_file());
    shut(0o755);
    says(&tool(&two, &["worktree", "--clean", "."]), &["removed"]);
    // The tests of a crate leave a link to the registry of cargo in the folder that cargo gives them.
    let (tests, registry) = (two.join("target/tmp/kits/home"), root.with_file_name("registry"));
    write(&two, "target/debug/.cargo-lock", "");
    write(&registry, "crate", "safe");
    fs::create_dir_all(&tests).unwrap();
    std::os::unix::fs::symlink(&registry, tests.join("registry")).unwrap();
    good(&tests, "git", &["init", "-q", "made"]);
    write(&tests, "made/idea", "work");
    let clean = &["worktree", "--clean", "."];
    says(&refused(&two, clean), &["tmp/kits/home/made has work that is not committed"]);
    says(&refused(root, &["worktree", "--remove", "two"]), &["tmp/kits/home/made has work"]);
    commit(&tests.join("made"));
    says(&refused(&two, clean), &["tmp/kits/home/made has 1 commit that is on no remote"]);
    fs::remove_file(tests.join("made/.git/HEAD")).unwrap();
    says(&refused(&two, clean), &["tmp/kits/home/made is a repository that git cannot read"]);
    fs::remove_dir_all(tests.join("made")).unwrap();
    // Cargo never makes this folder alone, so what is this?
    fs::rename(two.join("target/debug"), root.with_file_name("debug")).unwrap();
    says(&refused(&two, clean), &["no Cargo build lock or cache tag"]);
    fs::rename(root.with_file_name("debug"), two.join("target/debug")).unwrap();
    says(&tool(&two, clean), &["removed"]);
    assert_eq!(fs::read_to_string(registry.join("crate")).unwrap(), "safe");
    // Whoever has built nothing can still have trials.
    write(&two, "target/scratch/log", "a log");
    says(&tool(&two, &["worktree", "--clean", "."]), &["removed"]);
    assert!(!two.join("target").exists());
}

#[test]
fn the_list_tells_what_is_merged_and_how_to_clean_it() {
    let one = Repository::new();
    let root = &one.root;
    // Git goes on naming the old place of a folder that was moved and left a link.
    let (old, new) = (root.with_file_name("old"), root.with_file_name("new"));
    fs::create_dir(&old).unwrap();
    good(root, "git", &["worktree", "add", "-qb", "merged", "../old/merged"]);
    let open = finished(root, "open");
    for (tree, file) in [(&old.join("merged"), "note.txt"), (&open, "other.txt")] {
        write(tree, file, &format!("note\n{}more\n", "line\n".repeat(9)));
        commit(tree);
    }
    write(&old.join("merged"), "target/debug/.cargo-lock", "lock");
    write(&old.join("merged"), "target/scratch/log", "a log");
    age(&old.join("merged/target"));
    fs::rename(&old, &new).unwrap();
    std::os::unix::fs::symlink(&new, &old).unwrap();
    let list = || -> Vec<serde_json::Value> {
        let value: serde_json::Value = serde_json::from_str(&tool(root, &["worktree", "--json"])).unwrap();
        value["worktrees"].as_array().unwrap().clone()
    };
    let find = |name: &str| list().into_iter().find(|row| row["folder"].as_str().unwrap().ends_with(name)).unwrap();
    assert_eq!((find("/merged")["merged"].as_bool(), find("/open")["merged"].as_bool()), (Some(false), Some(false)));
    good(root, "git", &["merge", "-q", "--squash", "merged"]);
    commit(root);
    // The main checkout changes the same file again, and the squash is still found.
    write(root, "note.txt", "again");
    commit(root);
    let (merged, open) = (find("/merged"), find("/open"));
    assert_eq!((merged["merged"].as_bool(), open["merged"].as_bool()), (Some(true), Some(false)));
    assert_eq!((merged["build"].as_u64(), merged["scratch"].as_u64()), (Some(4), Some(5)));
    assert_eq!(merged["clean"], "agentengine worktree --clean merged");
    assert!(open["clean"].is_null() && open["why"].as_str().unwrap().contains("merged into main"));
    says(&tool(root, &["worktree"]), &["3 worktrees", "1 build can be cleaned", "the main checkout"]);
    // Whether this computer has a card and all else is not the question.
    let (_, said) = call(root, env!("CARGO_BIN_EXE_agentengine"), &["doctor"]);
    says(&said, &["1 build with", "can be cleaned"]);
    says(&tool(root, &["worktree", "--clean", "merged"]), &["removed"]);
    assert!(find("/merged")["clean"].is_null());
}

#[test]
fn a_squash_counts_after_others_changed_the_same_file_but_not_without_a_part() {
    let one = Repository::new();
    let root = &one.root;
    let lines = |change: &[(usize, &str)]| {
        let text = |i| change.iter().find(|(at, _)| *at == i).map_or(format!("line {i}"), |(_, text)| (*text).into());
        (0..30).map(text).collect::<Vec<_>>().join("\n")
    };
    write(root, "note.txt", &lines(&[]));
    commit(root);
    let two = finished(root, "two");
    write(&two, "note.txt", &lines(&[(2, "ours"), (20, "also ours")]));
    commit(&two);
    write(root, "note.txt", &lines(&[(10, "theirs")]));
    commit(root);
    // Somebody takes over a part of it.
    write(root, "note.txt", &lines(&[(10, "theirs"), (2, "ours")]));
    commit(root);
    says(&refused(root, CLEAN), &["merged into main"]);
    good(root, "git", &["merge", "-q", "--squash", "two"]);
    commit(root);
    write(root, "note.txt", "all new");
    commit(root);
    says(&tool(root, CLEAN), &["removed"]);
}

#[test]
fn a_low_disk_only_suggests_eligible_builds_largest_first() {
    let one = Repository::new();
    let root = &one.root;
    for (name, size) in [("small", 10), ("large", 30), ("dirty", 40), ("newer", 50), ("busy", 60)] {
        let two = finished(root, name);
        let file = two.join("target/debug/deps/code.o");
        fs::File::create(&file).unwrap().set_len(size * 1_073_742).unwrap();
        if name != "newer" {
            age(&file);
        }
        if name == "dirty" {
            write(&two, "work", "work");
        }
    }
    let busy = root.join(".git/worktrees/busy/index.lock");
    fs::write(&busy, "held").unwrap();
    let admin = root.join(".git/worktrees/small");
    let profile = root.with_file_name("small").join("target/debug");
    let missing = profile.join(".cargo-build-lock");
    fs::remove_file(&missing).unwrap();
    age(&profile);
    let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    let before = [modified(&admin), modified(&profile)];
    let out = command(root, env!("CARGO_BIN_EXE_agentengine"), &["turn", "--long", "--", "sh", "-c", "echo started"])
        .env("AGENTENGINE_FREE_GB", "10000000")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let said = String::from_utf8(out.stderr).unwrap();
    says(&said, &["large 0.03 GB, small 0.01 GB", "agentengine worktree --clean large"]);
    assert!(!said.contains("dirty") && !said.contains("newer") && !said.contains("busy 0."), "{said}");
    assert_eq!(before, [modified(&admin), modified(&profile)]);
    assert!(!missing.exists() && !admin.join("index.lock").exists());
    assert_eq!(fs::read_to_string(busy).unwrap(), "held");
    for name in ["small", "large", "dirty", "newer", "busy"] {
        assert!(root.with_file_name(name).join("target/debug/deps/code.o").is_file());
    }
}

#[test]
fn a_gate_on_another_line_is_visible_without_writing_either_lock() {
    let one = Repository::new();
    let root = &one.root;
    let path = root.join(".git/agentengine-full.lock");
    fs::write(&path, "unchanged").unwrap();
    let holder = fs::File::open(&path).unwrap();
    holder.lock().unwrap();
    let list = || -> serde_json::Value { serde_json::from_str(&tool(root, &["turn", "--json"])).unwrap() };
    assert_eq!(list()["gates"], serde_json::json!([{"path":path, "holder":null, "waiters":[]}]));
    says(&tool(root, &["turn"]), &["agentengine-full.lock", "held outside this line"]);
    drop(holder);
    assert_eq!(list()["gates"], serde_json::json!([]));
    assert_eq!(fs::read_to_string(path).unwrap(), "unchanged");
    assert!(!root.join(".git/agentengine-check.lock").exists());
    assert!(!root.with_file_name("line").exists());
}

#[test]
fn an_existing_target_of_the_destination_branch_is_never_overwritten() {
    let one = Repository::new();
    let root = &one.root;
    good(root, "git", &["switch", "-qc", "has-target"]);
    write(root, "target/keep", "owned by the branch");
    good(root, "git", &["add", "-f", "target/keep"]);
    good(root, "git", &["commit", "-qm", "keep"]);
    good(root, "git", &["switch", "-q", "main"]);
    built(root);
    let answer = tool(root, &["worktree", "has-target"]);
    says(&answer, &["nothing was copied", "target already exists"]);
    let target = root.with_file_name("has-target").join("target");
    assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "owned by the branch");
    assert!(!target.join("debug").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn linux_probes_once_and_leaves_no_part_of_a_failed_copy() {
    use std::os::unix::fs::PermissionsExt;
    let one = Repository::new();
    let root = &one.root;
    built(root);
    let tools = root.with_file_name("tools");
    let script = |name: &str, code: &str| {
        write(&tools, name, code);
        fs::set_permissions(tools.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    };
    // A tiny loop file can have reflinks but less than the reserve for plain copies.
    script(
        "df",
        r#"#!/bin/sh
if [ "$CASE" = small ]; then free=1000; else free=41943040; fi
printf 'header\ndisk 50000000 5000 %s 10%% /\n' "$free"
"#,
    );
    script(
        "cp",
        r#"#!/bin/sh
test "$LC_ALL" = C || exit 91
test "$1" = -a || exit 92
if [ "$2" = --reflink=always ]; then
    test "$3" = -- || exit 93
    if [ -f "$4" ]; then
        echo probe >> "$CALLS"
        : > "$5"
        if [ "$CASE" = denied ]; then
            echo 'cp: first line: Permission denied' >&2
            echo 'cp: second line' >&2
            exit 1
        fi
        if [ "$CASE" = half ]; then cat "$4" > "$5"; exit 0; fi
        if [ "$CASE" = empty ]; then exit 0; fi
        echo "cp: failed to clone 'b' from 'a': Operation not supported" >&2
    else
        echo unit >> "$CALLS"
        mkdir -p "$5/partial"
        echo incomplete > "$5/partial/output"
        chmod 0555 "$5/partial"
        echo 'cp: first line: No space left on device' >&2
    fi
    exit 1
fi
test "$2" = -- || exit 94
echo plain >> "$CALLS"
exec /bin/cp "$@"
"#,
    );
    let paths = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths([tools.clone()].into_iter().chain(std::env::split_paths(&paths))).unwrap();
    for case in ["denied", "empty", "half", "small", "ordinary"] {
        let calls = tools.join(case);
        let out = command(root, env!("CARGO_BIN_EXE_agentengine"), &["worktree", case])
            .env("PATH", &path)
            .env("CASE", case)
            .env("CALLS", &calls)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let said = String::from_utf8(out.stdout).unwrap();
        let log = fs::read_to_string(calls).unwrap();
        assert_eq!(log.matches("probe").count(), 1, "{log}");
        let new = root.with_file_name(case);
        let clean = |dir: &Path| {
            fs::read_dir(dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".agentengine-"))
        };
        assert!(clean(&new) && clean(&root.join("target")));
        if case == "ordinary" {
            assert!(log.contains("plain") && !log.contains("unit"));
            says(&said, &["Copied", "MB of builds in", "cannot share these files"]);
            assert!(built(&new).is_empty());
            continue;
        }
        assert!(!new.join("target").exists());
        assert!(!log.contains("plain") && !said.contains("cannot share") && !said.contains("second line"), "{said}");
        match case {
            "small" => says(&said, &["nothing was copied", "15 GiB free"]),
            "empty" => says(&said, &["nothing was copied", "probe file is incomplete"]),
            "half" => says(&said, &["nothing was copied", "first line: No space left on device"]),
            _ => says(&said, &["nothing was copied", "first line: Permission denied"]),
        }
    }
}
