//! What every piece has to pass. `build.rs` makes a test for each, so `cargo test -p kits health` runs one alone, with
//! the tests in its `demo.rs`.
use crate::reader::closest::closest;
use crate::reader::kit::{self, Kit};
use crate::stage::Stage;
use crate::{Work, lay, third_party};
use agentengine_game::physics::Physics;
use agentengine_game::prelude::{Reflect, Start, Step, World};
use agentengine_game::{Game, Play};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

/// In bytes.
const PICTURE: u64 = 150_000;
const ALL: u64 = 150_000_000;
const TICKS: u64 = 120;

fn all() -> &'static [Kit] {
    static ALL: OnceLock<Vec<Kit>> = OnceLock::new();
    ALL.get_or_init(|| {
        lay::lay(Path::new(lay::KITS), &lay::of_all()).unwrap();
        let (kits, flaws) = kit::all(Path::new(lay::KITS));
        let told: Vec<String> = flaws.iter().map(ToString::to_string).collect();
        assert!(told.is_empty(), "{}", told.join("\n"));
        kits
    })
}

/// The errors and warnings of a game, without those about the files of other pieces.
#[track_caller]
fn no_faults<G: Game>(play: &Play<G>, piece: &str, what: &str) {
    let needs = kit::with_needs(all(), &[piece.to_owned()]);
    let mut own: Vec<String> = needs.iter().flat_map(|kit| kit.files()).map(|file| file.to).collect();
    own.extend(lay::scenes(piece).iter().map(|scene| format!("assets/scenes/{scene}.toml")));
    let bad = |line: &String| {
        let is_of_a_piece = ["assets/", "shaders/"].iter().any(|place| line.contains(place));
        let foreign = is_of_a_piece && !own.iter().any(|file| line.contains(file.as_str()));
        (line.starts_with("error") || line.starts_with("warn")) && !foreign
    };
    let told: Vec<String> = play.log().into_iter().filter(bad).collect();
    assert!(told.is_empty(), "{what}:\n{}", told.join("\n"));
}

/// Every demo scene of a piece plays for a while without a fault, and the same twice.
#[track_caller]
pub fn scenes(piece: &str) {
    for scene in lay::scenes(piece) {
        all();
        let mut play = Play::<Stage>::scene(1, &scene).unwrap_or_else(|fault| panic!("{scene}: {fault}"));
        play.step(TICKS);
        no_faults(&play, piece, &scene);
        play.check().unwrap_or_else(|fault| panic!("{scene}: {fault}"));
    }
}

/// The same for the small game of a piece.
#[track_caller]
pub fn demo<G: Game>(piece: &str) {
    let kits = all();
    let mut play = if crate::is_start(piece) {
        let folder = lay::folder_of_start(piece);
        lay::lay(&folder, &lay::of_start(kits, piece)).unwrap();
        Play::<G>::in_folder(folder, 1, None).map(Play::still)
    } else {
        Play::<G>::new(1)
    }
    .unwrap_or_else(|fault| panic!("{piece}: {fault}"));
    play.step(TICKS);
    no_faults(&play, piece, piece);
    play.check().unwrap_or_else(|fault| panic!("{piece}: {fault}"));
}

/// What the log says about the order of systems.
fn order<G: Game>(play: &Play<G>) -> Vec<String> {
    play.log().into_iter().filter(|line| line.contains(", and has to come ")).collect()
}

/// Each level of a starting point plays for a second, and no system comes in a wrong order. `demo` sees only the title,
/// behind which most systems rest. One without any files for that plays from its beginning.
#[track_caller]
pub fn levels<G: Game>(piece: &str) {
    let folder = lay::folder_of_start(piece);
    lay::lay(&folder, &lay::of_start(all(), piece)).unwrap();
    // A start that makes its levels itself takes the names of its own files for `--scene`.
    // A map is one playable level. Its scenes also include cells and rooms
    // that need the permanent scene and the map's links to be meaningful.
    let kinds = ["levels", "battles", "duels", "maps", "scenes"].map(|kind| folder.join("assets").join(kind));
    let files = kinds.iter().find(|kind| kind.is_dir()).map(|kind| kit::files_in(kind)).unwrap_or_default();
    let mut names: Vec<_> = files.iter().filter_map(|(file, _)| file.strip_suffix(".toml")).map(Some).collect();
    if names.is_empty() {
        names.push(None);
    }
    let has_menus = all().iter().any(|kit| kit.name == piece && kit.needs.iter().any(|need| need == "system/menus"));
    let mut told = Vec::new();
    for scene in names {
        let name = scene.unwrap_or("the beginning");
        let play = Play::<G>::in_folder(&folder, 1, scene).map(Play::still);
        let mut play = play.unwrap_or_else(|fault| panic!("{piece} {name}: {fault}"));
        // Where cards wait to be chosen, the key takes the first one. Nothing else moves until then.
        play.step(20).press("1").step(40);
        // On a page of the menus the systems rest, and this would find nothing.
        let is_played = !has_menus || name == "title" || play.get("menus/played").unwrap() > 0.;
        assert!(is_played, "{piece} {name} is not played");
        told.extend(order(&play).into_iter().map(|line| format!("{name}: {line}")));
    }
    assert!(told.is_empty(), "{piece}:\n{}", told.join("\n"));
}

/// `order` looks for words of the engine, so it has to find them where something is wrong.
#[test]
fn a_piece_in_a_wrong_order_is_told() {
    #[derive(Clone, Default, Reflect)]
    struct Late {
        world: World,
        physics: Physics,
    }
    impl Game for Late {
        const NAME: &str = "late";
        type Command = ();
        fn new(_: &mut Start) -> agentengine_game::prelude::Result<Self> {
            Ok(Self::default())
        }
        fn step(&mut self, step: &mut Step<()>) {
            crate::kit::pickup::step(&mut self.world, step);
            step.physics(&mut self.world, &mut self.physics);
        }
    }
    let mut play = Play::<Late>::new(1).unwrap();
    let told = order(play.step(2));
    // The place is the line above and not one of the piece.
    let is_here = |line: &String| line.contains("`pickup`") && line.matches("tests.rs:").count() == 2;
    assert!(told.len() == 1 && is_here(&told[0]), "{:?}", play.log());
}

#[test]
fn every_piece_is_valid_and_in_this_program() {
    let names: Vec<&str> = all().iter().map(|kit| kit.name.as_str()).collect();
    assert_eq!(names, crate::PIECES, "`touch kits/build.rs`, and cargo builds the program with all pieces");
    // Something shows it, and somebody can run that.
    for kit in all() {
        let shown = match &kit.picture.scene {
            Some(scene) => lay::scenes(&kit.name).contains(&lay::scene_name(&kit.name, scene)),
            None => crate::demo(&kit.name, crate::Has).is_some(),
        };
        assert!(shown, "{} has nothing to show: it needs demo/demo.toml or demo/demo.rs", kit.name);
        // The demo is the only place for the tests of a piece with code.
        assert!(kit.code().is_none() || crate::demo(&kit.name, crate::Has).is_some(), "{}: demo/demo.rs", kit.name);
    }
}

/// `Has` tells whether there is a demo.
#[test]
fn only_what_has_a_demo_is_a_game() {
    struct Name;
    impl Work for Name {
        type Done = String;
        fn with<G: Game>(self, _: &str) -> String {
            G::NAME.to_owned()
        }
    }
    assert!(crate::demo("no/such", Name).is_none());
    for piece in crate::PIECES {
        let Some(name) = crate::demo(piece, Name) else { continue };
        // By its name a starting point finds its files in its own tests, and `new` puts another there.
        assert!(!crate::is_start(piece) || format!("start/{name}") == *piece, "{piece} is called {name}");
        // A demo with the name of a starting point would get the files of that one.
        let taken = crate::PIECES.contains(&format!("start/{name}").as_str());
        assert!(crate::is_start(piece) || !taken, "{piece}: give its demo another NAME than {name}");
    }
}

#[test]
fn pictures_are_there_and_small() {
    for kit in all() {
        let file = kit.picture_file();
        let how = format!("cargo run -p kits -- --pictures {}", kit.name);
        let size = file.metadata().unwrap_or_else(|_| panic!("{} has no picture.jpg: {how}", kit.name)).len();
        assert!(size <= PICTURE, "{}: {size} bytes are more than {PICTURE}: {how}", kit.name);
        let (width, height) = image::image_dimensions(&file).unwrap();
        assert!(width <= 1280 && height <= 720 && width >= 640, "{}: {width} x {height}: {how}", kit.name);
        assert!(kit.cost.is_some(), "{} has no cost.toml: {how}", kit.name);
    }
}

#[test]
fn all_pieces_together_stay_small() {
    let files = all().iter().flat_map(|kit| kit::files_in(&kit.folder));
    let sizes: Vec<(u64, String)> =
        files.map(|(path, file)| (file.metadata().map_or(0, |data| data.len()), path)).collect();
    let sum: u64 = sizes.iter().map(|(size, _)| size).sum();
    assert!(sum <= ALL, "{sum} bytes are more than {ALL}. The largest: {:?}", sizes.iter().max());
}

#[test]
fn third_party_md_names_everybody() {
    let old = std::fs::read_to_string(third_party::file()).unwrap().replace("\r\n", "\n");
    let new = third_party::with(&old, all()).unwrap();
    assert!(old == new, "THIRD-PARTY.md is out of date: cargo run -p kits -- --third-party");
}

/// `add` would leave such a file alone, and the piece would miss it.
#[test]
fn no_piece_has_a_file_that_every_new_game_has() {
    let templates = Path::new(lay::KITS).join("../crates/cli/templates");
    for kit in all().iter().filter(|kit| !kit.is_start()) {
        for file in kit.files() {
            let taken = ["common", "flat", "space"].iter().any(|kind| templates.join(kind).join(&file.to).exists());
            assert!(!taken, "{}: a new game has another {}", kit.name, file.to);
        }
    }
}

/// `cargo fmt` follows the modules of a package, and nothing in here names those of the pieces.
#[test]
fn the_code_of_every_piece_is_formatted() {
    let workspace = Path::new(lay::KITS).join("..");
    let mut told = Command::new("rustfmt");
    told.args(["--edition", "2024", "--check", "-l"]).current_dir(&workspace);
    for piece in lay::pieces() {
        for part in ["src", "demo"] {
            let folder = Path::new("kits").join(&piece).join(part);
            let files = std::fs::read_dir(workspace.join(&folder)).into_iter().flatten().flatten();
            let names = files.map(|file| folder.join(file.file_name()));
            told.args(names.filter(|name| name.extension().is_some_and(|kind| kind == "rs")));
        }
    }
    let told = told.output().expect("`rustfmt` starts: `rustup component add rustfmt`");
    let text = [told.stdout, told.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
    assert!(told.status.success(), "run `rustfmt --edition 2024 kits/*/*/*/*.rs` for\n{text}");
}

/// What a piece says about its order is only as good as the names in it: one that nobody has is never told.
#[test]
fn every_piece_says_its_name_and_knows_those_around_it() {
    let mut known: Vec<String> = ["physics", "physics2", "navigate", "navigate2"].map(String::from).into();
    let mut said = Vec::new();
    let mut told = Vec::new();
    for kit in all() {
        let Some(code) = kit.code().map(|file| std::fs::read_to_string(file).unwrap().replace("\r\n", "\n")) else {
            continue;
        };
        let Some((above, step)) = code.split_once("pub fn step<") else { continue };
        let (name, body) = (kit.module(), step.split_once("{\n").map_or("", |(_, body)| body.trim_start()));
        let first = format!("step.system(world, \"{name}\")");
        if !above.trim_end().ends_with("#[track_caller]") {
            told.push(format!(
                "{}: `step` needs `#[track_caller]`, so that the log names the line of the game",
                kit.name
            ));
        }
        match body.strip_prefix(&first) {
            Some(rules) => said.push((&kit.name, rules.split(';').next().unwrap_or_default().to_owned())),
            None => told.push(format!("{}: the first line of `step` has to be `{first}` with its rules", kit.name)),
        }
        known.push(name);
    }
    assert!(!said.is_empty(), "no piece has a `step` any more, or this test does not find it");
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    for (piece, rules) in &said {
        // What stands between quotes.
        for name in rules.split('"').skip(1).step_by(2).filter(|name| !known.contains(name)) {
            told.push(format!("{piece}: there is no system `{name}`: {}", closest(name, &known)));
        }
    }
    assert!(told.is_empty(), "{}", told.join("\n"));
}

/// Also the prefabs that no demo uses.
#[test]
fn every_scene_file_and_prefab_passes_the_checks() {
    all();
    let play = Play::<Stage>::new(1).unwrap();
    let told: Vec<String> = play.log().into_iter().filter(|line| !line.starts_with("info")).collect();
    assert!(told.is_empty(), "{}", told.join("\n"));
    let absent: Vec<String> = play.mistakes().iter().map(ToString::to_string).collect();
    assert!(absent.is_empty(), "{}", absent.join("\n"));
}

/// Sines and roots of the system differ in the last bit from one system to the next, and then a recording from a Mac
/// fails on Windows. `math::real` has its own.
#[test]
fn nothing_that_decides_the_state_asks_the_system_for_maths() {
    const ASKS: [&str; 18] = [
        ".sin()",
        ".cos()",
        ".tan()",
        ".sin_cos()",
        ".asin()",
        ".acos()",
        ".atan()",
        ".atan2(",
        ".exp()",
        ".exp2()",
        ".ln()",
        ".log2()",
        ".log10()",
        ".powf(",
        ".hypot(",
        ".cbrt()",
        ".tanh()",
        ".mul_add(",
    ];
    let engine = Path::new(lay::KITS).join("..");
    let state = ["core", "sim", "reflect", "world", "scene", "physics", "nav", "land", "animation"];
    let mut folders: Vec<_> = state.iter().map(|name| engine.join("crates").join(name).join("src")).collect();
    folders.extend(lay::pieces().iter().map(|name| Path::new(lay::KITS).join(name)));
    let mut told = Vec::new();
    for folder in folders {
        for (name, file) in kit::files_in(&folder) {
            // The first has the maths itself. Tests may compare with whatever they like.
            if !name.ends_with(".rs") || name.starts_with("math/") || name.ends_with("tests.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&file).unwrap();
            let own = text.split("#[cfg(test)]").next().unwrap_or_default();
            for (at, line) in own.lines().enumerate().filter(|(_, line)| !line.trim_start().starts_with("//")) {
                if ASKS.iter().any(|ask| line.contains(ask)) {
                    told.push(format!("{}:{}: {}", file.display(), at + 1, line.trim()));
                }
            }
        }
    }
    assert!(told.is_empty(), "use `math::real` here:\n{}", told.join("\n"));
}

/// A piece that names a sound, a material or a prefab of another one has to need it, or it is silent, magenta or gone
/// in a new game, though all is there in this one.
#[test]
fn every_piece_finds_what_it_names_in_a_new_game() {
    let mut told = Vec::new();
    for kit in all().iter().filter(|kit| !kit.is_start()) {
        let folder = Path::new(lay::KITS).join(".x/alone");
        lay::lay(&folder, &lay::of_one(all(), &kit.name)).unwrap();
        let play = Play::<Stage>::in_folder(folder, 1, None).unwrap_or_else(|fault| panic!("{}: {fault}", kit.name));
        let absent = play.mistakes().iter().map(ToString::to_string).collect::<Vec<_>>();
        let log = play.log().into_iter().filter(|line| line.starts_with("error") || line.starts_with("warn"));
        told.extend(absent.into_iter().chain(log).map(|line| format!("{}: {line}", kit.name)));
    }
    assert!(told.is_empty(), "name the piece that has it in `needs`:\n{}", told.join("\n"));
}

/// `engines/skid` and `car/skid`: when two pieces have a sound of one name, the bare name is silent in a game with both.
#[test]
fn a_sound_that_two_pieces_have_is_called_with_its_folder() {
    let mut owners: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for kit in all() {
        for file in kit.files().into_iter().filter(|file| file.to.starts_with("assets/sounds/")) {
            let name = Path::new(&file.to).file_stem().unwrap().to_string_lossy().into_owned();
            owners.entry(name).or_default().insert(&kit.name);
        }
    }
    let shared: Vec<&String> = owners.iter().filter(|(_, own)| own.len() > 1).map(|(name, _)| name).collect();
    for kit in all() {
        for (path, file) in kit::files_in(&kit.folder.join("src")) {
            let code = std::fs::read_to_string(file).unwrap();
            // Where a name is given to play it. A figure can have a movement of that name too.
            let plays =
                |name: &str| ["sound(", "((", "[("].iter().any(|call| code.contains(&format!("{call}\"{name}\"")));
            let bare = shared.iter().find(|name| plays(name));
            assert!(bare.is_none(), "{}/src/{path}: {bare:?} is in {:?}", kit.name, owners[bare.unwrap().as_str()]);
        }
    }
}

/// A game that takes nothing must not notice the pieces, so nothing that games are made of may know this package.
/// A list and no fault: `cargo test -p kits in_a_start -- --nocapture`. A piece that no whole game uses has been
/// judged only on its own stage.
#[test]
fn which_pieces_are_in_a_start() {
    let starts: Vec<String> = all().iter().filter(|kit| kit.is_start()).map(|kit| kit.name.clone()).collect();
    let used: Vec<&str> = kit::with_needs(all(), &starts).iter().map(|kit| kit.name.as_str()).collect();
    let unused: Vec<&str> = all().iter().map(|kit| kit.name.as_str()).filter(|name| !used.contains(name)).collect();
    println!("{} of {} pieces are in no start: {}", unused.len(), all().len(), unused.join(", "));
}

#[test]
fn nothing_depends_on_this_package() {
    let workspace = Path::new(lay::KITS).join("..");
    for folder in ["crates", "games"] {
        for item in std::fs::read_dir(workspace.join(folder)).unwrap().flatten() {
            let Ok(text) = std::fs::read_to_string(item.path().join("Cargo.toml")) else { continue };
            let manifest: toml::Table = text.parse().unwrap();
            for part in ["dependencies", "dev-dependencies", "build-dependencies"] {
                let needs = manifest.get(part).and_then(|part| part.as_table()).into_iter().flatten();
                let own = |(name, how): (&String, &toml::Value)| {
                    name == "kits" || how.get("package").and_then(|name| name.as_str()) == Some("kits")
                };
                assert!(!needs.into_iter().any(own), "{}", item.path().display());
            }
        }
    }
}

/// Seen from above, where the dots had no direction once, and with shadows that were as light as the grays beside them.
#[test]
fn a_darker_gray_has_more_ink_in_a_print() {
    all();
    let mut play = Play::<Stage>::scene(1, "screen/print-grays").unwrap();
    play.step(2);
    no_faults(&play, "screen/print", "grays");
    let picture = play.pixels().unwrap();
    let [width, height] = [picture.width, picture.height].map(|n| n as usize);
    let light =
        |x: usize, y: usize| picture.rgba[(y * width + x) * 4..][..3].iter().map(|n| u64::from(*n)).sum::<u64>();
    // Of each gray the middle, without its border. All are as wide together as the picture is high times 16 / 9.
    let grays = (0..8).map(|i| {
        let middle = width as f64 / 2. + (f64::from(i) * 2. - 7.) * height as f64 / 9.;
        let half = 0.7 * height as f64 / 9.;
        let (from, to) = ((middle - half) as usize, (middle + half) as usize);
        let all: Vec<u64> = (height / 4..height * 3 / 4)
            .flat_map(|y| (from..to).map(move |x| (x, y)))
            .map(|(x, y)| light(x, y))
            .collect();
        (all.iter().sum::<u64>() / all.len() as u64 / 3, all.iter().max().unwrap() - all.iter().min().unwrap())
    });
    let grays: Vec<_> = grays.collect();
    assert!(grays.windows(2).all(|pair| pair[1].0 + 8 < pair[0].0), "the light of each: {grays:?}");
    assert!(grays[1..7].iter().all(|(_, dots)| *dots > 200), "no dots: {grays:?}");
}
