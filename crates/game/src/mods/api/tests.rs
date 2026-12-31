//! What a game says of itself. `town.json` is what this one says, and the tests of `agentengine` read the same file.
use super::*;
use crate::Settings;
use crate::mods::told;
use crate::prelude::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// It gives light.
#[derive(Clone, Reflect, Component)]
struct Lamp {
    /// How bright it is.
    #[reflect(min = 0., max = 5.)]
    power: f32,
    #[reflect(default)]
    mood: Mood,
    #[reflect(transient, default)]
    flicker: f32,
}
#[derive(Clone, Default, Reflect)]
enum Mood {
    #[default]
    Calm,
    Angry,
}
/// No mod may see it.
#[derive(Clone, Reflect, Component)]
struct Secret {
    word: String,
}
#[derive(Clone, Reflect)]
struct Hero {
    /// Without any the game is lost.
    #[reflect(min = 0., max = 100.)]
    health: f32,
    name: String,
    bag: BTreeMap<String, Thing>,
}
#[derive(Clone, Reflect)]
struct Thing {
    count: u32,
    #[reflect(transient, default)]
    shown: bool,
}
/// Only a question has it.
#[derive(Clone, Reflect)]
struct Trade {
    price: u32,
    #[reflect(transient, default)]
    shown: bool,
}
#[derive(Clone, Reflect)]
struct Town {
    world: World,
    hero: Hero,
    score: u32,
    chest: u32,
    torch: Lamp,
    pet: Option<Hero>,
    luck: Option<f32>,
    pair: (f32, u8),
    small: u8,
    way: Way,
}
#[derive(Clone, Reflect)]
enum Way {
    Rest,
    Run { speed: f32 },
}
#[derive(Clone, Reflect)]
enum Command {
    /// Take health from the hero.
    Hit(f32),
    Leave,
    Build {
        what: String,
        at: [f32; 3],
    },
    Allow(String),
    BigHit(f32),
}

impl Game for Town {
    const NAME: &str = "town";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.mods = Mods {
            version: "1.5.0",
            files: true,
            code: true,
            reads: &[
                "world/*/lamp/**",
                "world/*/transform/position",
                "hero/**",
                "score",
                // The rest reaches into everything that a state can have.
                "world/*/transform/position/x",
                "torch",
                "pet/health",
                "pet/bag/axe/count",
                "pet/bag/sword/count",
                "luck",
                "pair/0",
                "small",
                "way/run/speed",
                "gone",
            ],
            sends: &["Hit", "leave", "build", "big*", "small*"],
            does: &[
                "write:world/h*/lamp/power",
                "write:world/*/transform/position",
                "write:world/*/parent",
                "write:hero/bag/*/count",
                "spawn:fire*",
                "remove:*",
                "tell",
                "write:torch/power",
                "write:torch",
                "write:pair/1",
                "spawn:old*lamp",
                "spawn:fog*",
                "play",
                // No game can give these.
                "write:world/*/freeze/**",
                "write:world/*/animator/fired",
            ],
            answers: &[("damage", f32::describe), ("trade", Trade::describe), ("price*", u32::describe)],
            bodies: 96,
            ..Mods::off()
        };
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
        types.add::<Secret>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let hero = Hero { health: 100., name: "Ada".into(), bag: BTreeMap::new() };
        let torch = Lamp { power: 1., mood: Mood::Calm, flicker: 0. };
        let world = start.load("main")?;
        let (pair, way) = ((0., 0), Way::Rest);
        Ok(Self { world, hero, score: 0, chest: 7, torch, pet: None, luck: None, pair, small: 0, way })
    }
    fn step(&mut self, _: &mut Step<Command>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

fn folder() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let scene = "[entities.sky]\nsecret.word = 'open'\n[entities.hall]\nat = [1, 2.3, 3]\nlamp.power = 1\n";
    let prefabs = ["firefly", "old lamp", "leaf"].map(|name| (format!("prefabs/{name}"), "lamp.power = 2"));
    for (file, text) in [("scenes/main".to_owned(), scene)].into_iter().chain(prefabs) {
        let file = root.path().join("assets").join(format!("{file}.toml"));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    root
}

/// JSON with a line for each path, command and type.
fn lines(value: &Value, depth: usize) -> String {
    let Some(map) = value.as_object().filter(|map| depth < 2 && !map.is_empty()) else { return value.to_string() };
    let space = "  ".repeat(depth);
    let all: Vec<_> =
        map.iter().map(|(key, one)| format!("{space}  {}: {}", json!(key), lines(one, depth + 1))).collect();
    format!("{{\n{}\n{space}}}", all.join(",\n"))
}

fn api(more: &str) -> Value {
    told::<Town>(&format!("{{\"do\":\"api\"{more}}}"), folder().path(), || Ok(None)).unwrap()
}

#[test]
fn a_game_tells_what_a_mod_can_do_and_nothing_else() {
    let says = api("");
    let text = lines(&says, 0);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/mods/api/town.json");
    if std::env::var_os("AGENTENGINE_WRITE_TOWN").is_some() {
        fs::write(&file, text.clone() + "\n").unwrap();
        panic!("written, run again without it");
    }
    let known: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    let advice = "if this is right, AGENTENGINE_WRITE_TOWN=1 writes it into town.json. Then run the tests of the cli";
    assert!(says == known, "{advice}:\n{text}");
    for hidden in ["secret", "Secret", "chest", "flicker", "shown", "allow", "leaf"] {
        assert!(!text.contains(hidden), "{hidden}");
    }
}

#[test]
fn a_mod_hears_of_the_parts_that_it_names() {
    let of = |code: &str| {
        let text = format!("name='a'\nversion='1.0.0'\ngame='town'\n[code]\nfile='a.wasm'\n{code}");
        api(&format!(",\"mod\":{}", json!({"name": "a", "text": text})))
    };
    let at = "world/*/transform/position";
    assert!(api("")["paths"][at]["engine"] == true);
    assert!(of("reads=[]")["paths"].get(at).is_none() && api(",\"engine\":false")["paths"].get(at).is_none());
    let named = of("reads=['world/hall/transform/position']");
    assert!(named.get("faults").is_none(), "{named}");
    assert!(named["paths"].get(at).is_some() && named["paths"].get("hero/health").is_some());
}

#[test]
fn a_game_that_runs_no_code_says_so() {
    #[derive(Clone, Reflect)]
    struct Plain {}
    impl Game for Plain {
        const NAME: &str = "plain";
        type Command = u32;
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self {})
        }
        fn step(&mut self, _: &mut Step<u32>) {}
    }
    let fault = told::<Plain>("{\"do\":\"api\"}", folder().path(), || Ok(None)).unwrap_err();
    assert!(fault.cause.contains("runs no code") && fault.fix.contains("settings.mods.code = true"), "{fault}");
}

#[test]
fn a_right_of_the_game_can_be_narrower_than_a_path() {
    for (right, path, wanted) in [
        ("world/*/lamp/**", "world/*/lamp/power", Some("world/*/lamp/power")),
        ("world/h*/lamp/power", "world/*/lamp/power", Some("world/h*/lamp/power")),
        ("world/**", "world/*/lamp", Some("world/*/lamp")),
        ("world/*/lamp", "world/*/lamp/power", None),
        ("world/*/lamp/power/x", "world/*/lamp/power", None),
        ("world/*/fog/**", "world/*/lamp/power", None),
    ] {
        assert_eq!(narrow(right, path).as_deref(), wanted, "{right} for {path}");
    }
}

#[test]
fn each_right_of_a_game_is_told_with_its_function_or_the_reason_why_there_is_none() {
    let (says, allowed) = (api(""), Settings::of::<Town>().mods);
    let list = |key: &str| says[key].as_object().unwrap().values().collect::<Vec<_>>();
    let mut told: Vec<String> = Vec::new();
    for one in [list("paths"), list("prefabs")].concat() {
        let rights = |key: &str| one[key].as_array().cloned().unwrap_or_default();
        told.extend(rights("read").iter().map(|right| format!("reads {}", right.as_str().unwrap())));
        told.extend(rights("write").iter().map(|right| format!("does write:{}", right.as_str().unwrap())));
        told.extend(one["right"].as_str().map(|right| format!("does {right}")));
    }
    for one in says["others"].as_array().unwrap() {
        assert!(!one["why"].as_str().unwrap().is_empty(), "{one}");
        told.push(format!("{} {}", one["in"].as_str().unwrap(), one["right"].as_str().unwrap()));
    }
    let does = allowed.does.iter().map(|right| format!("does {right}"));
    for right in allowed.reads.iter().map(|right| format!("reads {right}")).chain(does) {
        assert!(told.iter().any(|one| covers(&right, one)), "{right} is missing in {told:#?}");
    }
    assert!(told.contains(&"sends small*".into()), "{told:?}");
    // What holds for a whole value holds for its parts too, if somebody only looks.
    assert_eq!(says["paths"]["torch/power"]["read"], json!(["torch"]));
    assert_eq!(says["paths"]["torch/power"]["write"], json!(["torch/power"]));
    assert_eq!(says["paths"]["torch"]["write"], json!(["torch"]));
    assert_eq!(says["paths"]["pet/bag/*/count"]["read"], json!(["pet/bag/axe/count", "pet/bag/sword/count"]));
    assert_eq!(says["paths"]["pet/health"]["schema"]["maximum"], 100.);
    assert_eq!(says["paths"]["small"]["schema"]["maximum"], 255.);
    assert_eq!(says["prefabs"]["old lamp"]["right"], "spawn:old*lamp");
    assert_eq!(says["commands"]["big_hit"]["takes"]["type"], "number");
}

#[test]
fn the_game_judges_a_mod_and_names_only_what_it_allows() {
    let root = folder();
    let of = |text: &str| -> Vec<Value> {
        let text = text.replace('\'', "\"");
        let asked = json!({"do": "api", "mod": {"name": "dim", "text": text}});
        told::<Town>(&asked.to_string(), root.path(), || Ok(None)).unwrap()["faults"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let head = "name = 'dim'\nversion = '1.0.0'\ngame = 'town'\n[code]\nfile = 'dim.wasm'\n";
    assert_eq!(
        of(&format!("{head}reads = ['hero/health', 'world/hall/lamp/**']\nsends = ['hit']")),
        Vec::<Value>::new()
    );
    for (text, cause) in [
        (format!("{head}every = 0"), "at least one tick"),
        (format!("{head}reads = ['score', 'score']"), "different texts"),
        (format!("{head}does = ['spawn:fire fly']"), "other characters"),
        (head.replace("'dim'", "'dum'"), "`dum`"),
        (head.replace("'town'", "'city'"), "not `town`"),
        (head.replace("[code]\nfile = 'dim.wasm'\n", ""), "no `[code]`"),
        (format!("{head}raeds = []"), "raeds"),
    ] {
        let faults = of(&text);
        assert!(faults.len() == 1 && faults[0]["cause"].as_str().unwrap().contains(cause), "{cause}: {faults:?}");
        assert!(!faults[0]["fix"].as_str().unwrap().is_empty(), "{faults:?}");
    }
    let wrong = "reads = ['hero/helth', 'world/*/secre/word', 'chst']\nsends = ['alow', 'hti']\ndoes = ['spawn:laef']";
    let faults = of(&format!("{head}{wrong}"));
    let fixes: Vec<_> = faults.iter().map(|one| one["fix"].as_str().unwrap()).collect();
    assert_eq!(fixes.len(), 6, "{fixes:?}");
    assert!(fixes[0].contains("`hero/health`") && fixes[4].contains("`hit`"), "{fixes:?}");
    assert!([1, 2, 3, 5].iter().all(|at| fixes[*at].contains("agentengine mod api")), "{fixes:?}");
    for hidden in ["secret", "chest", "`allow", "leaf"] {
        assert!(!json!(faults).to_string().contains(hidden), "{hidden}: {faults:?}");
    }
}

/// It allows all that a star can stand for, and more by its name.
#[derive(Clone, Reflect)]
struct Yard {
    world: World,
    chance: Random,
    flat: crate::Navigation2,
    score: u32,
}
impl Game for Yard {
    const NAME: &str = "town";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = Mods {
            files: true,
            code: true,
            does: &[
                "write:world/*/*/**",
                "write:world/*/hidden",
                "write:chance/**",
                "write:flat/**",
                "write:flat/grid",
                "write:score",
            ],
            ..Mods::off()
        };
    }
    fn types(types: &mut Types) {
        Town::types(types);
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world(), chance: Random::new(1), flat: crate::Navigation2::default(), score: 0 })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

/// What the game says to a mod with these rights and files.
fn judged<G: Game>(does: &[String], files: &[&str]) -> Vec<String> {
    let text = format!("name='dim'\nversion='1.0.0'\ngame='town'\n[code]\nfile='dim.wasm'\ndoes={}", json!(does));
    let asked = json!({"do": "api", "mod": {"name": "dim", "text": text, "files": files}});
    let says = told::<G>(&asked.to_string(), folder().path(), || Ok(None)).unwrap();
    let text = |one: &Value, key: &str| one[key].as_str().unwrap().to_owned();
    let faults = says["faults"].as_array().into_iter().flatten();
    faults.map(|one| format!("{} (fix: {})", text(one, "cause"), text(one, "fix"))).collect()
}

#[test]
fn what_the_engine_refuses_is_not_offered() {
    let says = told::<Yard>("{\"do\":\"api\"}", folder().path(), || Ok(None)).unwrap();
    let paths = says["paths"].as_object().unwrap();
    let written = paths.values().filter_map(|one| one["write"].as_array()).flatten();
    let written: Vec<_> = written.map(|right| format!("write:{}", right.as_str().unwrap())).collect();
    for there in ["world/*/light/", "world/*/hidden", "world/*/transform/", "world/*/emitter/", "flat/grid", "score"] {
        assert!(written.iter().any(|right| right[6..].starts_with(there)), "{there}: {written:#?}");
    }
    // The first ones no mod writes. Then come those that the game has not named, and one that needs `play`.
    let refused = [
        "freeze",
        "origin",
        "emitter/remove_at",
        "animator/fired",
        "walker/memory",
        "camera",
        "parent",
        "sky",
        "sound",
        "music",
    ];
    for gone in refused.map(|name| format!("world/*/{name}")).iter().map(String::as_str).chain(["chance", "flat/made"])
    {
        let is_in = |right: &String| right[6..] == *gone || right[6..].starts_with(&format!("{gone}/"));
        assert!(!written.iter().any(is_in), "{gone}: {written:#?}");
    }
    // A mod that asks for all of it can have it. A list of rights has a limit, so it comes in parts.
    for some in written.chunks(200) {
        assert_eq!(judged::<Yard>(some, &[]), Vec::<String>::new());
    }
    assert_eq!(paths["world/*/hidden"]["named"], "It can hide things");
    assert!(paths["flat/grid"]["named"].is_string() && paths["world/*/transform/position"]["body"] == true, "{says}");
    assert!(paths["score"].get("named").is_none() && paths["score"].get("body").is_none(), "{says}");
    // Whoever makes the game sees which of its rights are for nothing.
    let others = says["others"].to_string();
    assert!(others.contains("no mod writes `chance/**`: the chance of the game") && others.contains("names `grid`"));
}

#[test]
fn a_mod_hears_in_the_words_of_the_engine_what_it_cannot_have() {
    for (right, cause, fix) in [
        ("world/*/freeze/**", "no mod writes `freeze`: it stops the whole world", "with a command of its own"),
        ("world/*/emitter/remove_at", "no mod writes `emitter/remove_at`", "write the other fields alone"),
        (
            "world/*/walker/memory",
            "no mod writes `walker/memory`: the engine remembers",
            "write the other fields alone",
        ),
        ("world/*/camera/**", "a right that names `camera`, and `*` does not", "the game has to name it in `settings"),
        ("world/*/sound/**", "`sound` is heard, so it needs the right `play`", "write `play` into `does`"),
        ("chance/**", "no mod writes `chance/**`: the chance of the game", "with a command of its own"),
        ("flat/**", "`flat/**` needs a right that names `grid`", "write `grid` in place of `*`"),
        ("scor", "there is no `scor`", "did you mean `write:score`"),
    ] {
        let says = judged::<Yard>(&[format!("write:{right}"), "write:score".into()], &[]);
        assert!(says.len() == 1 && says[0].contains(cause) && says[0].contains(fix), "{right}: {says:?}");
        assert!(says[0].starts_with("`does` in its mod.toml: "), "{says:?}");
    }
}

#[test]
fn a_mod_can_bring_the_prefab_that_it_adds() {
    let of = |right: &str, file: &str| judged::<Town>(&[right.to_owned()], &["mod.toml", file]);
    assert_eq!(of("spawn:fog-bank", "prefabs/fog-bank.toml"), Vec::<String>::new());
    // This file only changes one, and there is none.
    assert!(of("spawn:fog-bank", "prefabs/fog-bank.add.toml")[0].contains("there is no prefab `fog-bank`"));
    assert!(of("spawn:moon", "prefabs/moon.toml")[0].contains("this game lets no mod do `spawn:moon`"));
}
