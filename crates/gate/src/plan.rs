//! What a small check has to run for the files that a pull request changes.
use agentengine_core::{Fault, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// These take minutes and build whole games. They run when they are changed themselves, and in every full check.
const HEAVY: [&str; 3] = ["agentengine-cli", "kits", "recipes"];
/// Almost everything meets here. Whoever reaches it runs one fixed set, because Cargo builds the libraries again for
/// each other set of packages with other features.
const HUB: &str = "agentengine-game";

/// Their tests take minutes on a software card, below the crate `game`.
const DRAW: [&str; 4] = ["agentengine-gpu", "agentengine-particles", "agentengine-render", "agentengine-sprite"];

/// Each about a quarter of the time that the tests in the library of `game` take, as the names of tests begin. The last
/// quarter is whatever is not here, so a new module is never left out.
const QUARTERS: [&[&str]; 3] = [
    &["parts::", "probes::"],
    &["picture::", "net::", "sound::"],
    &["water::", "map_shaders::", "bodies::", "critic::", "tune::", "playtest::", "effects::"],
];

/// What GitHub runs. A change of it tries everything.
const CHECKS: [&str; 5] = [
    ".github/workflows/ci.yml",
    ".github/actions/prepare/action.yml",
    "tools/plan-checks.sh",
    "tools/kept-crates.sh",
    "tools/check-features.sh",
];

/// When GitHub asks what to run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// A pull request: all that it reaches.
    Branch,
    /// Before the merge: that everything compiles, and the tests of what has changed itself.
    Queue,
    /// After the merge: all that was reached since `main` last passed.
    Main,
}

#[derive(Default)]
struct Package {
    /// From the top of the workspace, with `/`.
    folder: String,
    needs: BTreeSet<String>,
    documented: bool,
}

/// The packages of the workspace, and the documents that their code includes.
#[derive(Default)]
pub struct Workspace {
    packages: BTreeMap<String, Package>,
    included: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Whether code has changed, so that everything has to compile.
    pub code: bool,
    pub tests: BTreeSet<String>,
    /// Only their documentation has changed.
    pub docs: BTreeSet<String>,
    /// The changed pieces, as the tests of kits name them. Empty if all of kits is in `tests`.
    pub pieces: BTreeSet<String>,
    /// Type check the other systems too.
    pub systems: bool,
    /// The changed packages, without those that only use them.
    changed: BTreeSet<String>,
    /// Test the physics once more, without threads.
    pub threads: bool,
    /// Those of `tests` that use the game crate.
    above: BTreeSet<String>,
    /// A dependency or the checks may have changed. Then all is tested, and GitHub needs new caches.
    everything: bool,
}

impl Workspace {
    /// From `cargo metadata --no-deps`, and the sources in `root`.
    pub fn read(root: &Path, metadata: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Listed {
            workspace_root: PathBuf,
            packages: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            name: String,
            manifest_path: PathBuf,
            dependencies: Vec<Needs>,
            targets: Vec<Target>,
        }
        #[derive(Deserialize)]
        struct Needs {
            name: String,
        }
        #[derive(Deserialize)]
        struct Target {
            doctest: bool,
        }
        let listed: Listed = serde_json::from_slice(metadata)
            .map_err(|e| Fault::new(format!("cannot read the packages: {e}")).fix("try `cargo metadata --no-deps`"))?;
        let mut all = Self::default();
        for item in listed.packages {
            let folder = item.manifest_path.parent().unwrap_or(Path::new(""));
            let folder = slashes(folder.strip_prefix(&listed.workspace_root).unwrap_or(folder));
            let needs = item.dependencies.into_iter().map(|needs| needs.name).collect();
            let documented = item.targets.iter().any(|target| target.doctest);
            all.packages.insert(item.name, Package { folder, needs, documented });
        }
        for (name, package) in &all.packages {
            sources(&root.join(&package.folder), &mut |file, text| {
                let folder = slashes(file.parent().and_then(|at| at.strip_prefix(root).ok()).unwrap_or(Path::new("")));
                for part in text.split("include_str!(\"").skip(1) {
                    if let Some(path) = part.split('"').next().filter(|path| path.ends_with(".md")) {
                        let path = slashes(&Path::new(&folder).join(path));
                        all.included.entry(path).or_default().insert(name.clone());
                    }
                }
            });
        }
        Ok(all)
    }

    fn owner(&self, file: &str) -> Option<&str> {
        let inside = |folder: &str| file.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'));
        let owners = self.packages.iter().filter(|(_, package)| inside(&package.folder));
        owners.max_by_key(|(_, package)| package.folder.len()).map(|(name, _)| name.as_str())
    }

    /// `changed` and all that use them.
    fn users<'a>(&'a self, changed: &BTreeSet<&'a str>) -> BTreeSet<&'a str> {
        let mut reached = changed.clone();
        loop {
            let more = self.packages.iter().filter(|(_, package)| package.needs.iter().any(|n| reached.contains(&**n)));
            let more: BTreeSet<&str> = more.map(|(name, _)| name.as_str()).chain(reached.iter().copied()).collect();
            if more.len() == reached.len() {
                return reached;
            }
            reached = more;
        }
    }

    /// `text` reads a changed file, or gives nothing for one that is gone. With `fixed`, what reaches the game crate
    /// runs one set of packages.
    pub fn plan(&self, files: &[String], fixed: bool, text: impl Fn(&str) -> String) -> Plan {
        let mut plan = Plan::default();
        let mut changed = BTreeSet::new();
        for file in files {
            plan.everything |= file.ends_with("Cargo.toml");
            if let Some(piece) = piece(file) {
                plan.code |= !file.ends_with(".md");
                plan.pieces.insert(piece);
            } else if file.starts_with("docs/recipes/") {
                changed.insert("recipes");
            } else if file.ends_with(".md") {
                for name in self.included.get(file).into_iter().flatten() {
                    if self.packages[name].documented {
                        plan.docs.insert(name.clone());
                    } else {
                        changed.insert(name);
                    }
                }
            } else if let Some(name) = self.owner(file) {
                changed.insert(name);
                if file.ends_with(".rs") && other_systems(&text(file)) {
                    plan.systems = true;
                }
            } else if CHECKS.contains(&file.as_str()) {
                changed.extend(HEAVY);
                (plan.everything, plan.threads) = (true, true);
            } else if file.starts_with("tools/check-") {
                plan.systems = true;
            } else if !file.contains('/') && !file.starts_with("LICENSE") && !file.starts_with(".git")
                || file.starts_with("vendor/")
                || file.starts_with(".cargo/")
            {
                (plan.everything, plan.systems) = (true, true);
            }
        }
        plan.threads |= changed.contains("agentengine-physics");
        plan.code |= plan.everything || !changed.is_empty();
        plan.changed = changed.iter().map(|&name| name.to_owned()).collect();
        let mut reached = self.users(&changed);
        if plan.everything || fixed && reached.contains(HUB) {
            reached = self.packages.keys().map(String::as_str).collect();
        }
        let wanted = reached.into_iter().filter(|name| changed.contains(name) || !HEAVY.contains(name));
        plan.tests = wanted.filter(|name| self.packages.contains_key(*name)).map(str::to_owned).collect();
        let above = self.users(&BTreeSet::from([HUB]));
        plan.above = plan.tests.iter().filter(|name| above.contains(&***name)).cloned().collect();
        plan.docs.retain(|name| !plan.tests.contains(name));
        if plan.tests.contains("kits") {
            plan.pieces.clear();
        }
        plan
    }
}

impl Plan {
    /// What both plans run. If one is for the files since a commit that has passed and the other for those since another
    /// one, a test that is missing in either has already run with the same files.
    pub fn both(mut self, other: &Self) -> Self {
        fn common<T: Ord + Clone>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> BTreeSet<T> {
            a.intersection(b).cloned().collect()
        }
        let documented = |plan: &Self| plan.docs.union(&plan.tests).cloned().collect();
        let docs: BTreeSet<String> = self.docs.union(&other.docs).cloned().collect();
        self.docs = common(&common(&docs, &documented(&self)), &documented(other));
        self.pieces = match (self.tests.contains("kits"), other.tests.contains("kits")) {
            (true, _) => other.pieces.clone(),
            (_, true) => self.pieces,
            _ => common(&self.pieces, &other.pieces),
        };
        self.tests = common(&self.tests, &other.tests);
        self.docs.retain(|name| !self.tests.contains(name));
        self.above = common(&self.above, &other.above);
        self.changed = common(&self.changed, &other.changed);
        self.code &= other.code;
        self.systems &= other.systems;
        self.threads &= other.threads;
        self.everything &= other.everything;
        self
    }

    /// Without the tests of packages that only use a changed one. They run on `main` after the merge.
    pub fn queue(mut self) -> Self {
        if self.everything {
            return self;
        }
        // Those that use `game` stay together: another selection builds the libraries of others once more.
        let above = !self.above.is_disjoint(&self.changed);
        self.tests.retain(|name| self.changed.contains(name) || above && self.above.contains(name));
        self.above.retain(|name| self.tests.contains(name));
        self
    }

    /// The names and the words for cargo of a short check before a push: clippy for what was changed, and the tests that
    /// most often fail on GitHub because nobody thinks of them after a change somewhere else.
    pub fn quick(&self, files: &[String], text: impl Fn(&str) -> String) -> Vec<(&'static str, String)> {
        let mut steps = Vec::new();
        let mut changed: Vec<_> = self.changed.iter().map(|name| format!("-p {name}")).collect();
        // A piece is no package of its own, and clippy on GitHub reads it with all the others.
        if self.code && !self.pieces.is_empty() {
            changed.push("-p kits".into());
        }
        if !changed.is_empty() {
            steps.push(("clippy", format!("clippy {} --all-targets -- -D warnings", changed.join(" "))));
        }
        // A new field of a component can make old saves unreadable.
        let code = |file: &&String| file.starts_with("crates/") && file.ends_with(".rs");
        if self.above.contains(HUB) && files.iter().filter(code).any(|file| text(file).contains("Reflect")) {
            steps.push(("saves", format!("test -p {HUB} --lib brief::")));
        }
        // They read the sources and the pieces of the engine. The others take minutes and seldom fail.
        if self.code {
            steps.push(("cli", "test -p agentengine-cli -- told:: kits::".into()));
        }
        steps
    }

    /// Whether anything that is built has changed.
    pub fn builds(&self) -> bool {
        self.code
    }

    /// The builds that `main` keeps for all, with the commands that make them. For a plan of the whole workspace.
    pub fn keep(&self) -> String {
        let mut builds: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        let parts = self.parts(When::Main);
        for (part, packages, _) in parts.iter().filter(|(part, ..)| *part != "kits") {
            for packages in packages.lines().filter(|packages| !packages.ends_with("--doc")) {
                let (commands, command) =
                    (builds.entry(build(part)).or_default(), format!("cargo test {packages} --no-run"));
                if !commands.contains(&command) {
                    commands.push(command);
                }
            }
        }
        for (name, system) in [("lint-linux", "linux"), ("lint-windows", "windows")] {
            builds.insert(name, vec![format!("sh tools/check-{system}.sh")]);
        }
        builds.insert("features", vec!["tools/check-features.sh keep".into()]);
        let all = builds.iter().map(|(build, commands)| json!({"build": build, "commands": commands.join("\n")}));
        Value::Array(all.collect()).to_string()
    }

    /// The outputs of the first job in `ci.yml`, one in a line.
    pub fn jobs(&self, when: When) -> String {
        let parts = self.parts(when);
        let linux = parts.iter().map(
            |(part, packages, only)| json!({"part": part, "build": build(part), "packages": packages, "only": only}),
        );
        // Rooms, voice and mods, which the other jobs build without. Any crate below `game` can break them.
        let features = self.tests.contains(HUB);
        let linux = Value::Array(linux.collect());
        format!("code={}\nthreads={}\nfeatures={features}\nlinux={linux}\n", self.code, self.threads)
    }

    /// The jobs on Linux with their packages, a line for each call of cargo, and the names of the tests to run.
    fn parts(&self, when: When) -> Vec<(&'static str, String, String)> {
        fn packages<'a>(names: impl Iterator<Item = &'a str>) -> String {
            names.map(|name| format!("-p {name}")).collect::<Vec<_>>().join(" ")
        }
        let tests = || self.tests.iter().map(String::as_str);
        let light = |above| tests().filter(move |n| !HEAVY.contains(n) && self.above.contains(*n) == above);
        // One selection of packages for all parts of `game`, or cargo builds the engine with other features. `uses` has
        // what is not in the one large program of `game`.
        let above = packages(light(true));
        let part = |targets: &str| if above.is_empty() { String::new() } else { format!("{above} {targets}") };
        let uses = [part("--bins --examples --test *"), part("--doc")].join("\n").trim().to_owned();
        let (mut draw, low): (BTreeSet<_>, BTreeSet<_>) = light(false).partition(|name| DRAW.contains(name));
        if draw.contains("agentengine-render") {
            // Without it the libraries of others get other features, and the kept ones are of no use.
            draw.insert("agentengine-gpu");
        }
        // The tests of `cli` read the sources of the engine, so any code can break them, and they take 3 minutes.
        let cli = if self.code { "-p agentengine-cli" } else { "" };
        // New caches for all. And the games and pieces of `kits` are where a change of how the engine plays shows first.
        let whole = when == When::Main && (self.everything || self.tests.contains(HUB));
        let heavy = |name: &&str| whole || self.tests.contains(*name);
        let mut jobs = vec![
            ("game 1", part("--lib"), QUARTERS[0].join(" ")),
            ("game 2", part("--lib"), QUARTERS[1].join(" ")),
            ("game 3", part("--lib"), QUARTERS[2].join(" ")),
            (
                "game 4",
                part("--lib"),
                QUARTERS.concat().iter().map(|name| format!("--skip {name}")).collect::<Vec<_>>().join(" "),
            ),
            ("uses", uses, String::new()),
            ("draw", packages(draw.into_iter()), String::new()),
            ("crates", packages(low.into_iter()), String::new()),
            (
                "docs",
                if self.docs.is_empty() {
                    String::new()
                } else {
                    format!("--doc {}", packages(self.docs.iter().map(String::as_str)))
                },
                String::new(),
            ),
            ("cli", cli.to_owned(), String::new()),
            ("kits", packages(HEAVY[1..].iter().copied().filter(heavy)), String::new()),
        ];
        if !whole && !self.pieces.is_empty() {
            let pieces: String = self.pieces.iter().map(|piece| format!(" pieces::{piece}")).collect();
            let all = jobs.pop().map(|(_, packages, _)| packages).unwrap_or_default();
            jobs.push(("kits", "-p kits".into(), format!("tests::{pieces}")));
            // A piece often comes with a recipe. Those names choose tests of the kits, so the recipes are a job of their own.
            jobs.push(("recipes", all, String::new()));
        }
        jobs.retain(|(_, packages, _)| !packages.is_empty());
        jobs
    }
}

/// The parts with the same packages go on from one build.
fn build(part: &str) -> &str {
    match part {
        "uses" | "docs" => "game",
        "recipes" => "kits",
        part if part.starts_with("game") => "game",
        part => part,
    }
}

/// `kits/move/car/src/car.rs` belongs to the piece that the tests call `move_car`.
fn piece(file: &str) -> Option<String> {
    let mut parts = file.strip_prefix("kits/")?.split('/');
    let (group, name, _) = (parts.next()?, parts.next()?, parts.next()?);
    (group != "src").then(|| format!("{group}_{name}").replace('-', "_"))
}

fn other_systems(code: &str) -> bool {
    ["target_os", "target_family", "(windows", "(unix", "std::os::"].iter().any(|word| code.contains(word))
}

/// Without `.` and `..`, which a path in `include_str!` has.
fn slashes(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in path.components() {
        match part {
            Component::ParentDir => _ = parts.pop(),
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    parts.join("/")
}

fn sources(folder: &Path, each: &mut impl FnMut(&Path, &str)) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if entry.file_name() != "target" {
                sources(&path, each);
            }
        } else if path.extension().is_some_and(|end| end == "rs")
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            each(&path, &text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> Workspace {
        let mut all = Workspace::default();
        for (name, folder, needs) in [
            ("agentengine-core", "crates/core", &[][..]),
            ("agentengine-turns", "crates/turns", &[]),
            ("agentengine-video", "crates/video", &[]),
            ("agentengine-physics", "crates/physics", &["agentengine-core"]),
            ("agentengine-render", "crates/render", &["agentengine-core"]),
            ("agentengine-game", "crates/game", &["agentengine-core", "agentengine-physics", "agentengine-render"]),
            ("agentengine-cli", "crates/cli", &["agentengine-core", "agentengine-turns"]),
            ("agentengine-gate", "crates/gate", &["agentengine-core", "agentengine-turns"]),
            ("kits", "kits", &["agentengine-game"]),
            ("recipes", "docs/recipes/proof", &["agentengine-game"]),
            ("ember", "games/ember", &["agentengine-game"]),
        ] {
            let needs = needs.iter().map(|&name| name.to_owned()).collect();
            let documented = name != "agentengine-cli";
            all.packages.insert(name.into(), Package { folder: folder.into(), needs, documented });
        }
        all.included.insert("docs/Interface.md".into(), ["agentengine-game".to_owned()].into());
        all
    }

    fn planned(files: &[&str], fixed: bool) -> Plan {
        let files: Vec<_> = files.iter().map(|&file| file.to_owned()).collect();
        let text = |file: &str| if file.contains("window") { "#[cfg(windows)]".into() } else { String::new() };
        workspace().plan(&files, fixed, text)
    }

    fn plan(files: &[&str]) -> Plan {
        planned(files, true)
    }

    fn names(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn a_report_needs_no_build_and_a_page_with_examples_only_those() {
        assert_eq!(
            plan(&["docs/benchmarks/2026-12-28-agent-loop.md", "ROADMAP.md", "crates/gate/README.md"]),
            Plan::default()
        );
        assert_eq!(plan(&["docs/Interface.md"]), Plan { docs: names(&["agentengine-game"]), ..Plan::default() });
        assert_eq!(plan(&["docs/recipes/dash.md"]).tests, names(&["recipes"]));
    }

    #[test]
    fn a_crate_brings_those_that_use_it_but_not_what_takes_minutes() {
        assert_eq!(plan(&["crates/video/src/lib.rs"]).tests, names(&["agentengine-video"]));
        assert_eq!(plan(&["crates/turns/src/lib.rs"]).tests, names(&["agentengine-gate", "agentengine-turns"]));
        assert_eq!(plan(&["crates/cli/src/main.rs"]).tests, names(&["agentengine-cli"]));
        let physics = plan(&["crates/physics/src/lib.rs"]);
        assert!(physics.threads && physics.code && !physics.systems);
        for name in HEAVY {
            assert!(!physics.tests.contains(name), "{name}");
        }
        // The same set for everything that reaches the crate `game`.
        assert_eq!(physics.tests, plan(&["crates/game/shaders/sky.wgsl"]).tests);
        assert_eq!(physics.tests, plan(&["Cargo.lock"]).tests);
        assert!(physics.tests.contains("ember") && physics.tests.contains("agentengine-video"));
    }

    #[test]
    fn a_piece_runs_its_own_tests_and_the_program_around_it_runs_all() {
        let one = plan(&["kits/move/first-person/src/first-person.rs", "kits/move/first-person/README.md"]);
        assert_eq!((one.pieces, one.tests, one.code), (names(&["move_first_person"]), names(&[]), true));
        let all = plan(&["kits/move/car/kit.toml", "kits/src/stage.rs"]);
        assert_eq!((all.pieces, all.tests), (names(&[]), names(&["kits"])));
    }

    #[test]
    fn github_runs_only_what_a_file_reaches() {
        let jobs = |file: &str, when| match when {
            When::Queue => planned(&[file], false).queue().jobs(when),
            _ => planned(&[file], false).jobs(when),
        };
        let nothing = "code=false\nthreads=false\nfeatures=false\nlinux=[]\n";
        for file in ["docs/Design.md", "AGENTS.md", ".github/workflows/nightly.yml"] {
            for when in [When::Branch, When::Queue, When::Main] {
                assert_eq!(jobs(file, when), nothing, "{file}");
            }
        }
        let parts = |jobs: &str| {
            let line = jobs.lines().find_map(|line| line.strip_prefix("linux=")).unwrap();
            let all: Vec<Value> = serde_json::from_str(line).unwrap();
            all.iter().map(|job| job["part"].as_str().unwrap().to_owned()).collect::<Vec<_>>().join(" ")
        };
        let all = "game 1 game 2 game 3 game 4 uses draw crates cli";
        for (file, branch, queue) in [
            ("docs/Interface.md", "docs", "docs"),
            ("crates/cli/src/main.rs", "cli", "cli"),
            ("kits/move/car/src/car.rs", "cli kits", "cli kits"),
            ("crates/physics/src/lib.rs", "game 1 game 2 game 3 game 4 uses crates cli", "crates cli"),
            ("crates/game/src/lib.rs", "game 1 game 2 game 3 game 4 uses cli", "game 1 game 2 game 3 game 4 uses cli"),
            ("crates/render/src/lib.rs", "game 1 game 2 game 3 game 4 uses draw cli", "draw cli"),
            ("games/ember/src/main.rs", "game 1 game 2 game 3 game 4 uses cli", "game 1 game 2 game 3 game 4 uses cli"),
            ("Cargo.lock", all, all),
        ] {
            let ran = [When::Branch, When::Queue, When::Main].map(|when| parts(&jobs(file, when)));
            let engine = jobs(file, When::Main).contains("features=true");
            let main = if engine { format!("{branch} kits") } else { branch.to_owned() };
            assert_eq!(ran, [branch.to_owned(), queue.to_owned(), main], "{file}");
        }
        for file in CHECKS {
            assert_eq!(parts(&jobs(file, When::Branch)), format!("{all} kits"), "{file}");
        }
        let video = jobs("crates/video/src/lib.rs", When::Branch);
        assert!(video.contains(r#""packages":"-p agentengine-video""#) && video.contains("threads=false"), "{video}");
        let car = jobs("kits/move/car/src/car.rs", When::Branch);
        assert!(car.contains("tests:: pieces::move_car"), "{car}");
        // With a recipe, neither takes the place of the other.
        let both = planned(&["kits/move/car/src/car.rs", "docs/recipes/proof/src/lib.rs"], false).jobs(When::Branch);
        assert_eq!(parts(&both), "cli kits recipes", "{both}");
        assert!(both.contains("tests:: pieces::move_car") && both.contains(r#""packages":"-p recipes""#), "{both}");
        // All of the kits has that piece too.
        let all = planned(&["kits/move/car/src/car.rs", "crates/game/src/lib.rs"], false).jobs(When::Main);
        assert!(all.contains(r#""packages":"-p kits -p recipes""#) && !all.contains("pieces::"), "{all}");
        let physics = jobs("crates/physics/src/lib.rs", When::Queue);
        assert!(physics.starts_with("code=true\nthreads=true\nfeatures=false\n"), "{physics}");
        assert!(physics.contains(r#""-p agentengine-physics""#), "{physics}");
        let features = |file: &str, when| jobs(file, when).contains("features=true");
        assert!(features("crates/physics/src/lib.rs", When::Branch) && features("Cargo.lock", When::Main));
        assert!(
            !features("crates/cli/src/main.rs", When::Branch) && !features("games/ember/src/main.rs", When::Branch)
        );
        // One selection of packages, whether `game` was changed or only reached.
        let game = |jobs: String| {
            jobs.split("\"packages\":").find(|part| part.contains("agentengine-game")).map(|part| part.to_owned())
        };
        assert_eq!(
            game(jobs("crates/game/src/lib.rs", When::Queue)),
            game(jobs("crates/physics/src/lib.rs", When::Branch))
        );
    }

    #[test]
    fn a_quick_check_has_clippy_and_the_tests_that_nobody_thinks_of() {
        let quick = |file: &str, text: &str| {
            let steps = planned(&[file], false).quick(&[file.to_owned()], |_| text.to_owned());
            steps.into_iter().map(|(name, words)| format!("{name}: {words}")).collect::<Vec<_>>().join(", ")
        };
        let clippy = "clippy: clippy -p agentengine-physics --all-targets -- -D warnings";
        let cli = "cli: test -p agentengine-cli -- told:: kits::";
        let physics = "crates/physics/src/lib.rs";
        assert_eq!(quick(physics, "fn step() {}"), format!("{clippy}, {cli}"));
        let saves = "saves: test -p agentengine-game --lib brief::";
        assert_eq!(quick(physics, "#[derive(Reflect)]"), format!("{clippy}, {saves}, {cli}"));
        let kits = "clippy: clippy -p kits --all-targets -- -D warnings";
        assert_eq!(quick("kits/move/car/src/car.rs", "Reflect"), format!("{kits}, {cli}"));
        assert_eq!(quick("docs/Design.md", "Reflect"), "");
    }

    #[test]
    fn main_keeps_each_build_once_and_with_the_packages_of_the_jobs() {
        let kept: Vec<Value> = serde_json::from_str(&planned(&["Cargo.lock"], false).keep()).unwrap();
        let names: Vec<_> = kept.iter().map(|build| build["build"].as_str().unwrap()).collect();
        assert_eq!(names, ["cli", "crates", "draw", "features", "game", "lint-linux", "lint-windows"]);
        let game: Vec<_> = kept[4]["commands"].as_str().unwrap().lines().collect();
        assert!(game.len() == 2 && game.iter().all(|command| command.ends_with(" --no-run")), "{game:?}");
        // The same selection as in the job, or cargo would choose other features.
        let jobs = planned(&["crates/game/src/lib.rs"], false).jobs(When::Branch);
        assert!(jobs.contains(game[0].trim_start_matches("cargo test ").trim_end_matches(" --no-run")), "{jobs}");
    }

    #[test]
    fn the_queue_tests_only_what_two_changes_reach_together() {
        let both = |mine: &[&str], since: &[&str]| planned(mine, false).both(&planned(since, false));
        let nothing = Plan::default().jobs(When::Queue);
        // `main` stands where it stood, or has got only a report.
        assert_eq!(both(&["crates/physics/src/lib.rs"], &[]).jobs(When::Queue), nothing);
        assert_eq!(both(&["Cargo.lock"], &["docs/Design.md"]).jobs(When::Queue), nothing);
        // `game` meets both. Physics was tested as it is, and so was `video`.
        let met = both(&["crates/physics/src/lib.rs"], &["crates/game/src/lib.rs", "crates/video/src/lib.rs"]);
        assert_eq!((met.tests, met.code, met.threads), (names(&["agentengine-game", "ember"]), true, false));
        // The queue leaves `game` to `main`, because only what it uses was changed here. Both changed `video`.
        let since = planned(&["crates/game/src/lib.rs", "crates/video/src/lib.rs"], false);
        let queued = planned(&["crates/physics/src/lib.rs", "crates/video/src/lib.rs"], false).queue().both(&since);
        assert_eq!((queued.tests, queued.code), (names(&["agentengine-video"]), true));
        // Any code can break the tests that read the sources.
        assert!(both(&["crates/video/src/lib.rs"], &["crates/turns/src/lib.rs"]).code);
        // All of the kits, and one piece of them.
        let kits = both(&["kits/src/stage.rs"], &["kits/move/car/src/car.rs", "docs/Interface.md"]);
        assert_eq!((kits.pieces, kits.tests, kits.docs), (names(&["move_car"]), names(&[]), names(&[])));
        // An example in a document, and the crate that it calls.
        let docs = both(&["docs/Interface.md"], &["crates/physics/src/lib.rs"]);
        assert_eq!((docs.docs, docs.tests), (names(&["agentengine-game"]), names(&[])));
    }

    #[test]
    fn code_for_one_system_is_checked_for_the_others() {
        assert!(plan(&["crates/video/src/window.rs"]).systems);
        assert!(plan(&["Cargo.toml"]).systems);
        assert!(!plan(&["crates/video/src/lib.rs"]).systems);
    }

    #[test]
    fn the_documents_of_this_workspace_are_found() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let listed = std::process::Command::new("cargo")
            .args(["metadata", "--no-deps", "--format-version=1", "--offline"])
            .current_dir(&root)
            .output()
            .unwrap();
        let all = Workspace::read(&root, &listed.stdout).unwrap();
        assert!(all.included["docs/Interface.md"].contains(HUB));
        assert!(HEAVY.iter().chain([&HUB]).all(|name| all.packages.contains_key(*name)));
    }
}
