//! What entities say about their sounds, and how somebody without ears gets to know it.
use super::*;
use crate::Marks;
use crate::canvas::Draw;
use crate::picture::Composed;
use crate::sound::Ear;

/// The debug events of the log that tell a sound: its name, its volume and by whom.
fn told(host: &Host<Parts>) -> Vec<(u64, String, f64, String)> {
    let log = host.session.log(Tick(0)).into_iter().filter(|(_, event)| event["sound"].is_string());
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    log.map(|(tick, event)| (tick.0, text(&event["sound"]), event["volume"].as_f64().unwrap_or(1.), text(&event["by"])))
        .collect()
}
fn heard(host: &mut Host<Parts>) -> Vec<Value> {
    let seen = host.inspect(&Shot::new(SMALL), 40).unwrap();
    seen["sounds"].as_array().cloned().unwrap_or_default()
}

#[test]
fn inspect_tells_why_a_sound_is_quiet_or_not_heard() {
    let scene = r#"
        [entities.eye]
        at = [0, 1.5, 0]
        camera = {}
        hearing = { doors = true, measure = false }
        [entities.wall]
        at = [0, 1.5, -4]
        collider.shape.box = { size = [60, 30, 0.4] }
        [entities.behind]
        at = [0, 1.5, -8]
        sound = { file = "fire", volume = 0.5 }
        [entities.near]
        at = [0, 1.5, 3]
        sound = { file = "fire", volume = 0.5 }
        [entities.wind]
        sound = { file = "wind", volume = 0.25 }
        [entities.far]
        at = [0, 1.5, 90]
        sound.file = "fire"
        [entities.mute]
        at = [0, 1.5, 3]
        sound = { file = "fire", volume = 0 }
        [entities.off]
        at = [0, 1.5, 3]
        sound = { file = "fire", on = false }
    "#;
    let (_folder, mut host) = game(scene);
    step(&mut host, 2);
    let before = host.session.hash();
    let seen = host.inspect(&Shot::new(SMALL), 40).unwrap();
    assert_eq!(host.session.hash(), before);
    let hearing = &seen["hearing"];
    assert!(hearing["rays"].as_u64() > Some(0) && hearing["of"] == 160, "{hearing}");
    let all = seen["sounds"].as_array().unwrap();
    let by = |name: &str| all.iter().find(|one| one["by"] == name).unwrap_or_else(|| panic!("{all:?}"));
    for name in ["behind", "near", "wind"] {
        let one = by(name);
        let parts = one["db"].as_object().unwrap();
        let sum: f64 = parts.values().map(|db| db.as_f64().unwrap()).sum();
        // What is lost where the parts and `loud` are rounded.
        let lost: f64 = parts.values().map(|db| if db.is_i64() { 0.5 } else { 0.05 }).sum();
        let loud = one["loud"].as_f64().unwrap();
        assert!((sum - 20. * loud.log10()).abs() < lost + 0.0045 / loud, "{one}");
        assert!(one.get("silent").is_none() && one.get("rays").is_none(), "{one}");
    }
    let db = |name: &str, part: &str| by(name)["db"][part].as_f64().unwrap_or(0.);
    // Whole from -10 on, so that all four fit into a table.
    assert!(db("wind", "volume") == -12. && by("wind")["db"]["volume"].is_i64(), "{all:?}");
    assert!(db("behind", "way") < -6. && db("near", "way") == 0., "{all:?}");
    assert!(db("behind", "distance") < db("near", "distance") - 1. && db("near", "volume") == -6., "{all:?}");
    assert_eq!((db("wind", "distance"), by("wind").get("range")), (0., None));
    assert_eq!(by("near")["range"], 40.);
    for (name, why) in [("far", "90 away and heard up to 40"), ("mute", "`volume` is 0"), ("off", "`on` is false")] {
        let one = by(name);
        assert!(one["silent"].as_str().unwrap().contains(why) && one["loud"] == 0. && one.get("db").is_none(), "{one}");
    }

    // What the player has turned off is told as such.
    let quiet = host.session.heard_from(Ear::Nowhere, |around| {
        host.session.now.list(around, host.session.tick, &host.session.base().library, [1., 1., 0., 1.], 40)
    });
    let near = quiet.iter().find(|one| one["by"] == "near").unwrap();
    assert!(near["silent"].as_str().unwrap().contains("volume of sounds at 0"), "{near}");
}

#[test]
fn many_loud_sounds_do_not_push_out_those_that_nobody_hears() {
    let one = |name: &str, i: i32, volume: i32| {
        format!("[entities.{name}-{i}]\nat = [0, 1, {i}]\nsound = {{ file = \"fire\", volume = {volume} }}\n")
    };
    let eye = "[entities.eye]\nat = [0, 1, 0]\ncamera = {}\n".to_owned();
    let scene = (0..4).fold(eye, |all, i| all + &one("fire", i, 1) + &one("mute", i, 0));
    let (_folder, mut host) = game(&scene);
    step(&mut host, 1);
    let seen = host.inspect(&Shot::new(SMALL), 3).unwrap();
    let silent: Vec<_> = seen["sounds"].as_array().unwrap().iter().map(|one| one["silent"].is_string()).collect();
    assert_eq!(silent, [false, false, false, true, true, true], "{seen}");
    assert_eq!(seen["more"]["sounds"], 2);
    assert!(host.inspect(&Shot::new(SMALL), 40).unwrap()["more"].get("sounds").is_none());
}

#[test]
fn music_that_nobody_hears_says_why() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", "[entities.sky]\nmusic = { name = \"calm\", heat = 0 }");
    files(folder.path(), &["music/drums.wav"]);
    let piece = "tempo = 90\n[layers.drums]\nfile = \"drums.wav\"\nheat = [0.5, 1]\n";
    write(folder.path(), "music/calm.toml", piece);
    let mut host = host(folder.path());
    step(&mut host, 1);
    let mut why = |name: &str, heat: f32, volume: f32, loudness: [f32; 4]| {
        let world = &mut host.session.state.game.world;
        let sky = world.find("sky").unwrap();
        *world.get_mut::<crate::Music>(sky).unwrap() =
            crate::Music { name: name.into(), heat, volume, ..Default::default() };
        step(&mut host, 1);
        let session = &host.session;
        let all = session.heard_from(Ear::Nowhere, |around| {
            session.now.list(around, session.tick, &session.base().library, loudness, 40)
        });
        assert_eq!((all.len(), all[0]["loud"] == 0.), (1, all[0]["silent"].is_string()), "{all:?}");
        all[0]["silent"].as_str().map(str::to_owned)
    };
    assert_eq!(why("calm", 1., 1., [1.; 4]), None);
    assert_eq!(why("wind", 0., 1., [1.; 4]), None);
    for (name, heat, volume, loudness, part) in [
        ("calm", 0., 1., [1.; 4], "at this `heat`"),
        ("calm", 1., 0., [1.; 4], "its `volume` is 0"),
        ("calm", 1., 1., [1., 0., 1., 1.], "volume of music at 0"),
        ("wind", 1., 1., [0., 1., 1., 1.], "volume of everything at 0"),
        ("clam", 1., 1., [1.; 4], "no music `clam`, did you mean `calm`?"),
    ] {
        let told = why(name, heat, volume, loudness);
        assert!(told.as_deref().is_some_and(|told| told.contains(part)), "{part}: {told:?}");
    }
}

const PERSON: &str = r#"
[entities.eye]
at = [0, 2, 8]
camera = {}
[entities.ground]
at = [0, -0.5, 0]
mesh.box.size = [40, 1, 40]
solid = {}
[entities.person]
at = [0, 0, 0]
character = {}
animator = { model = "mannequin", graph = "person" }
sounds = {}
"#;

#[test]
fn a_figure_that_walks_jumps_and_lands_is_heard() {
    let (_folder, mut host) = game(PERSON);
    step(&mut host, 60);
    assert_eq!(told(&host), [], "who stands still makes no noise");

    let person = |host: &mut Host<Parts>, change: &dyn Fn(&mut Character)| {
        let world = &mut host.session.state.game.world;
        let entity = world.find("person").unwrap();
        change(world.get_mut::<Character>(entity).unwrap());
    };
    let walk = |host: &mut Host<Parts>, speed: f32, ticks: u32| {
        let from = host.session.tick.0;
        for _ in 0..ticks {
            person(host, &|one| one.walk = Vec3::new(speed, 0., 0.));
            step(host, 1);
        }
        let new: Vec<_> = told(host).into_iter().filter(|(tick, ..)| *tick > from).collect();
        assert!(new.iter().all(|(_, name, _, by)| name == "step" && by == "person"), "{new:?}");
        // Without the first ones, while the figure still changes its pace.
        let last = new.last().map_or(0., |(_, _, volume, _)| *volume);
        (new.len(), last)
    };
    let ((slow, quiet), (fast, loud)) = (walk(&mut host, 1.4, 180), walk(&mut host, -4.5, 180));
    // Two steps a second and some more, as people do.
    assert!((4..=8).contains(&slow) && (7..=12).contains(&fast), "{slow} and {fast} steps in three seconds");
    assert!(loud > quiet * 1.4, "{loud} and {quiet}");

    person(&mut host, &|one| one.walk = Vec3::ZERO);
    step(&mut host, 60);
    let mut landings = Vec::new();
    for speed in [3., 7.] {
        let from = host.session.tick.0;
        person(&mut host, &|one| one.jump = speed);
        step(&mut host, 120);
        let new: Vec<_> = told(&host).into_iter().filter(|(tick, ..)| *tick > from).collect();
        let names: Vec<_> = new.iter().map(|(_, name, ..)| name.as_str()).collect();
        assert_eq!(names, ["jump", "land"], "{new:?}");
        landings.push(new[1].2);
    }
    assert!(landings[1] > landings[0] * 1.5, "{landings:?}");
    assert_eq!(faults(&host).iter().filter(|text| *text != "null").count(), 0, "{:?}", faults(&host));
}

#[test]
fn a_body_is_heard_as_hard_as_it_hits_and_only_once() {
    let scene = r#"
        [entities.ground]
        at = [0, -0.5, 0]
        mesh.box.size = [40, 1, 40]
        solid = {}
        [entities.low]
        at = [-3, 0.7, 0]
        prefab = "box"
        [entities.high]
        at = [3, 4.5, 0]
        prefab = "box"
        [entities.heavy]
        at = [6, 4.5, 0]
        prefab = "box"
        body.density = 5000
        sounds = { hit = "", events = {} }
        [entities.gate]
        at = [3, 2, 0]
        collider = { shape.box.size = [2, 0.2, 2], sensor = true }
        sounds = { touch = "coin" }
    "#;
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", scene);
    write(folder.path(), "prefabs/box.toml", "mesh.box.size = [1, 1, 1]\nsolid = {}\nbody = {}\nsounds = {}");
    let mut host = host(folder.path());
    step(&mut host, 240);
    let all = told(&host);
    let of = |who: &str| all.iter().filter(|(.., by)| by == who).map(|one| (one.1.as_str(), one.2)).collect::<Vec<_>>();
    let (low, high) = (of("low"), of("high"));
    assert!(low.len() == 1 && low[0].0 == "thud" && low[0].1 < 0.35, "{all:?}");
    // It may jump once more, a little.
    assert!(high[0].1 > low[0].1 * 2. && high.iter().skip(1).all(|(_, volume)| *volume < high[0].1 / 2.), "{all:?}");
    assert_eq!(of("heavy"), [], "it is told to be silent");
    assert_eq!(of("gate"), [("coin", 1.)]);
}

#[test]
fn sounds_that_go_on_are_told_with_their_place_and_loudness() {
    let (folder, mut host) = game(
        r#"
        [entities.eye]
        at = [0, 1, 5]
        camera = {}
        [entities.fire]
        at = [-3, 1, 1]
        sound = { file = "fire", volume = 0.8 }
        [entities.far]
        at = [300, 1, 1]
        sound.file = "engine"
        [entities.music]
        sound = { file = "wind", range = 0, volume = 0.3 }
        [entities.bell]
        at = [2, 1, 5]
        sound = { file = "coin", repeat = false }
        [entities.typo]
        sound.file = "fier"
        [entities.gone]
        sound.file = "bark.ogg"
    "#,
    );
    step(&mut host, 1);
    let heard = |host: &mut Host<Parts>, name: &str| heard(host).into_iter().find(|one| one["sound"] == name).unwrap();
    let fire = heard(&mut host, "fire");
    assert!(fire["by"] == "fire" && fire["goes_on"] == true && fire["side"] == "left", "{fire}");
    assert_eq!(fire["distance"], 5.);
    let loud = |one: &Value| one["loud"].as_f64().unwrap();
    assert!(loud(&fire) > 0.3 && loud(&fire) <= 0.8, "{fire}");
    assert_eq!((loud(&heard(&mut host, "engine")), loud(&heard(&mut host, "wind"))), (0., 0.3));
    // What cannot be played is not heard.
    let [typo, gone] = ["fier", "bark.ogg"].map(|name| heard(&mut host, name));
    assert!(typo["loud"] == 0. && typo["silent"].as_str().unwrap().contains("did you mean `fire`?"), "{typo}");
    assert!(gone["loud"] == 0. && gone["silent"] == "there is no such file", "{gone}");
    let bell = heard(&mut host, "coin");
    assert!(bell["ticks_ago"] == 0 && bell["side"] == "right" && bell["distance"] == 2., "{bell}");

    // Both mistakes are told once, with whose they are and what to write instead.
    let all = faults(&host).into_iter().filter(|text| text != "null").collect::<Vec<_>>();
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all.iter().any(|text| text.contains("`typo`") && text.contains("`fire`")), "{all:?}");
    assert!(all.iter().any(|text| text.contains("`gone`") && text.contains("bark.ogg")), "{all:?}");

    // The log has beginnings and ends, and nothing in between. A change of the file is a new sound.
    step(&mut host, 100);
    let count = told(&host).len();
    assert_eq!(count, 6, "{:?}", told(&host));
    let world = &mut host.session.state.game.world;
    let fire = world.find("fire").unwrap();
    world.get_mut::<crate::SoundSource>(fire).unwrap().on = false;
    step(&mut host, 1);
    let last = host.session.log(Tick(101)).last().cloned().unwrap().1;
    assert!(last["sound"] == "fire" && last["ends"] == true, "{last}");
    let all = super::sounds::heard(&mut host);
    assert!(all.iter().all(|one| one["sound"] != "coin"), "{all:?}");
    let fire = all.iter().find(|one| one["sound"] == "fire").unwrap();
    assert_eq!((&fire["silent"], &fire["loud"]), (&json!("its `on` is false"), &json!(0.)));

    // A state that was saved goes on without ringing the bell again. A new beginning rings it.
    let bytes = host.session.save();
    host.session.load(&bytes).unwrap();
    step(&mut host, 1);
    assert_eq!(told(&host).len(), count + 1);
    host.session.restart(None).unwrap();
    step(&mut host, 1);
    assert_eq!(told(&host).iter().filter(|(_, name, ..)| name == "coin").count(), 2);
    drop(folder);
}

#[test]
fn a_flat_world_is_heard_from_the_middle_of_the_picture() {
    let (_folder, mut host) = game(
        r#"
        [entities.camera]
        at = [10, 5]
        camera2 = { height = 10 }
        [entities.ground]
        at = [10, -0.5]
        collider2.shape.box.size = [60, 1]
        [entities.near]
        at = [10, 5]
        sound.file = "hum"
        [entities.left]
        at = [2, 5]
        sound.file = "water"
        [entities.box]
        at = [15, 3]
        shape2.form.rect.size = [1, 1]
        solid = {}
        body2 = {}
        sounds = { hit = "hit" }
    "#,
    );
    step(&mut host, 60);
    let all = heard(&mut host);
    let one = |name: &str| all.iter().find(|one| one["sound"] == name).unwrap_or_else(|| panic!("{all:?}")).clone();
    let (near, left, hit) = (one("hum"), one("water"), one("hit"));
    assert!((near["loud"].as_f64().unwrap() - 1.).abs() < 0.1 && near["side"] == "middle", "{near}");
    assert!(left["side"] == "left" && left["loud"].as_f64() < near["loud"].as_f64(), "{left}");
    assert!(hit["side"] == "right" && hit["by"] == "box" && hit["ticks_ago"].as_u64() < Some(60), "{hit}");
}

/// Files of a tenth of a second, which nobody has to listen to.
fn files(root: &Path, names: &[&str]) {
    names.iter().for_each(|name| write(root, name, crate::sound::wav(8000, &[900; 800])));
}
/// Which file each sound of the log has taken.
fn taken(host: &Host<Parts>) -> Vec<(String, String)> {
    let log = host.session.log(Tick(0)).into_iter().filter(|(_, event)| event["sound"].is_string());
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    log.map(|(_, event)| (text(&event["sound"]), text(&event["file"]))).collect()
}

#[test]
fn feet_sound_like_the_ground_and_files_take_turns() {
    let folder = tempfile::tempdir().unwrap();
    write(
        folder.path(),
        "scenes/main.toml",
        PERSON.replace("size = [40, 1, 40]\nsolid", "size = [40, 1, 40]\nsurface = \"wood\"\nsolid"),
    );
    files(folder.path(), &["feet/step-wood-1.wav", "feet/step-wood-2.wav", "feet/step-wood-3.wav"]);
    let mut host = host(folder.path());
    let walk = |host: &mut Host<Parts>, ticks: u32| {
        for _ in 0..ticks {
            let world = &mut host.session.state.game.world;
            let entity = world.find("person").unwrap();
            world.get_mut::<Character>(entity).unwrap().walk = Vec3::new(3., 0., 0.);
            step(host, 1);
        }
    };
    walk(&mut host, 240);
    let all = taken(&host);
    assert!(all.len() > 8 && all.iter().all(|(name, _)| name == "step-wood"), "{all:?}");
    assert!(all.windows(2).all(|pair| pair[0].1 != pair[1].1) && all[0].1.starts_with("feet/step-wood-"), "{all:?}");
    // The same game takes the same files.
    let mut again = super::host(folder.path());
    walk(&mut again, 240);
    assert_eq!(taken(&again), all);

    // The engine has a step for snow, nobody has one for cheese, and only a file has a landing on snow.
    let surface = |host: &mut Host<Parts>, name: &str| {
        let world = &mut host.session.state.game.world;
        let ground = world.find("ground").unwrap();
        world.get_mut::<crate::Surface>(ground).unwrap().0 = name.into();
        let from = taken(host).len();
        walk(host, 60);
        let new = taken(host).split_off(from);
        assert!(!new.is_empty() && new.iter().all(|one| *one == new[0]), "{new:?}");
        new[0].0.clone()
    };
    assert_eq!([surface(&mut host, "snow"), surface(&mut host, "cheese")], ["step-snow", "step"]);

    // Whoever jumps has left the ground, and still sounds like it.
    files(folder.path(), &["feet/jump-cheese-1.wav"]);
    let mut host = super::host(folder.path());
    surface(&mut host, "cheese");
    let world = &mut host.session.state.game.world;
    let person = world.find("person").unwrap();
    world.get_mut::<Character>(person).unwrap().jump = 4.;
    step(&mut host, 2);
    assert_eq!(taken(&host).last().unwrap().0, "jump-cheese");
    assert_eq!(faults(&host).iter().filter(|text| *text != "null").count(), 0, "{:?}", faults(&host));
}

/// A cellar with a door to a cave, and a bell in each. The ear is that of the player, not of the camera.
const CELLAR: &str = r#"
[entities.eye]
at = [0, 2, 30]
camera = {}
[entities.sky]
sky = { mood = "day" }
hearing = { ear = "player" }
music = { name = "deep", heat = 0.75 }
[entities.player]
at = [0, 1.5, 0]
[entities.cellar]
at = [0, 2, 0]
room = { size = [8, 4, 8], kind = "small_room", edge = 0.5 }
[entities.cave]
at = [14, 2, 0]
room = { size = [20, 4, 30], kind = "cave", edge = 0.5 }
[entities.wall]
at = [4, 2, 0]
mesh.box.size = [0.5, 20, 40]
solid = {}
[entities.near]
at = [2, 1, 0]
sound = { file = "bell", range = 60 }
[entities.far]
at = [8, 1, 0]
sound = { file = "bell", range = 60 }
"#;

#[test]
fn who_cannot_hear_reads_rooms_walls_and_layers() {
    let folder = tempfile::tempdir().unwrap();
    write(folder.path(), "scenes/main.toml", CELLAR);
    files(folder.path(), &["bell-1.wav", "bell-2.wav", "music/low.wav", "music/drums.wav", "music/choir.wav"]);
    let piece = "tempo = 90\n[layers.low]\nfile = \"low.wav\"\n[layers.drums]\nfile = \"drums.wav\"\nheat = [0.5, 1]\n\
                 [layers.choir]\nfile = \"music/choir.wav\"\nheat = [0.9, 1]\n";
    write(folder.path(), "music/deep.toml", piece);
    let mut host = host(folder.path());
    step(&mut host, 2);
    let before = host.session.hash();
    let seen = host.inspect(&Shot::new(SMALL), 40).unwrap();
    let all = seen["sounds"].as_array().unwrap();
    let by = |name: &str| all.iter().find(|one| one["by"] == name).unwrap_or_else(|| panic!("{all:?}")).clone();
    let (near, far) = (by("near"), by("far"));
    assert!(near.get("muffled").is_none() && far["muffled"].as_f64() > Some(0.8), "{near} {far}");
    let loud = |one: &Value| one["loud"].as_f64().unwrap();
    assert!(loud(&far) < loud(&near) * 0.4, "{near} {far}");
    let music = all.iter().find(|one| one["music"] == "deep").unwrap();
    assert_eq!((&music["heat"], &music["layers"]), (&json!(0.75), &json!({"low": 1.0, "drums": 0.5, "choir": 0.0})));
    let echo = seen["echo"].as_array().unwrap();
    assert!(echo.len() == 1 && echo[0]["room"] == "cellar" && echo[0]["part"] == 1., "{echo:?}");
    // In the door both are heard.
    let world = &mut host.session.state.game.world;
    let player = world.find("player").unwrap();
    world.get_mut::<Transform>(player).unwrap().position.x = 4.;
    let echo = host.inspect(&Shot::new(SMALL), 40).unwrap()["echo"].clone();
    assert!(echo[0]["part"] == 0.5 && echo[1]["part"].as_f64() > Some(0.2) && echo[1]["room"] == "cave", "{echo}");
    host.session.state.game.world.get_mut::<Transform>(player).unwrap().position.x = 0.;
    assert_eq!(host.session.hash(), before, "to ask what is heard changes nothing");
    assert_eq!(faults(&host).iter().filter(|text| *text != "null").count(), 0, "{:?}", faults(&host));
}

#[test]
fn mistakes_in_music_are_told_with_their_line() {
    let folder = tempfile::tempdir().unwrap();
    let scene = "[entities.sky]\nmusic = { name = \"forst\" }";
    write(folder.path(), "scenes/main.toml", scene);
    files(folder.path(), &["music/calm.wav", "music/drums.wav"]);
    write(folder.path(), "music/short.wav", crate::sound::wav(8000, &[900; 400]));
    let piece = |more: &str| format!("tempo = 90\n[layers.calm]\nfile = \"calm.wav\"\n{more}");
    write(folder.path(), "music/forest.toml", piece(""));
    let mut host = host(folder.path());
    step(&mut host, 1);
    let told = |host: &Host<Parts>| faults(host).into_iter().filter(|text| text != "null").collect::<Vec<_>>();
    let all = told(&host);
    assert!(all.len() == 1 && all[0].contains("`forst`") && all[0].contains("`forest`"), "{all:?}");

    let wrong = piece(
        "[layers.drums]\nfile = \"short.wav\"\nheat = [0.6, 0.3]\n[layers.choir]\nfile = \"chior.wav\"\nvolum = 1\n",
    );
    write(folder.path(), "music/forest.toml", wrong);
    write(folder.path(), "scenes/main.toml", scene.replace("forst", "forest"));
    let faults = host.reload();
    let text = faults.iter().map(|fault| fault.to_string()).collect::<Vec<_>>().join("\n");
    for wanted in ["forest.toml:5", "drift apart", "forest.toml:6", "[0.6, 0.3]", "chior.wav", "`volum`"] {
        assert!(text.contains(wanted), "no `{wanted}` in\n{text}");
    }
}

/// What the overlay draws: the lines, and the labels with their inks.
fn ways(host: &Host<Parts>, ear: Ear, own: bool) -> Marks {
    let mut marks = Marks::default();
    crate::overlays::sound::draw(&host.session, ear, own, &host.session.base().library, &mut marks);
    marks
}
/// What the label of an entity says.
fn says<'a>(marks: &'a Marks, who: &str) -> &'a str {
    let of = |text: &&String| text.split([':', ' ', ',']).next() == Some(who);
    marks.labels.iter().map(|(_, text, _)| text).find(of).unwrap_or_else(|| panic!("{who}: {:?}", marks.labels))
}
/// The ends of the ways, by whether they are green, yellow and red.
fn inked<T: Copy>(lines: &[(T, T, Color)]) -> [Vec<(T, T)>; 3] {
    let is = |color: &Color, ink: usize| match ink {
        0 => color.g > color.r * 1.5,
        1 => color.r > color.b * 2.5 && color.g > color.r * 0.7,
        _ => color.r > color.g * 2.,
    };
    [0, 1, 2].map(|ink| lines.iter().filter(|(.., color)| is(color, ink)).map(|(a, b, _)| (*a, *b)).collect())
}
/// The lines of a picture in its pixels, and its labels with the ground they lie on.
fn on_paper(picture: &Composed) -> (Vec<(Vec2, Vec2, Color)>, Vec<(String, Rect2)>) {
    let (mut lines, mut labels, mut ground) = (Vec::new(), Vec::new(), Rect2::default());
    for one in picture.canvas.resolved() {
        match one.draw {
            Draw::Line { from, to, color, .. } => lines.push((from, to, color)),
            Draw::Style { rect, .. } => ground = rect,
            Draw::Text { .. } => labels.push((one.text.to_owned(), ground)),
            _ => {}
        }
    }
    (lines, labels)
}
/// Both ends of the only way, which is green, if the ear stands at its beginning.
fn only_way(picture: &Composed) -> (Vec2, Vec2) {
    let (lines, labels) = on_paper(picture);
    let [straight, around, wall] = inked(&lines);
    assert_eq!((straight.len(), around.len(), wall.len()), (1, 0, 0), "{labels:?}");
    let (from, to) = straight[0];
    let ear = labels.iter().find(|(text, _)| text == "ear").unwrap_or_else(|| panic!("{labels:?}")).1;
    let foot = ear.position + Vec2::new(ear.size.x * 0.5, ear.size.y);
    assert!((foot - from).length() < 2., "the ear is at {foot:?}, and the way begins at {from:?}");
    (from, to)
}

/// Straight, through a door, through a wall, too far away, as loud everywhere, and without a place.
const WAYS: &str = r#"
[entities.sky]
sky = { mood = "day" }
sound = { file = "wind", volume = 0.2 }
[entities.eye]
at = [0, 1.5, 0]
camera = {}
hearing = { doors = true, measure = false }
[entities.hall]
at = [0, 1.5, -14]
room = { size = [60, 30, 20] }
[entities.left]
at = [-14, 1.5, -4]
mesh.box.size = [32, 30, 0.4]
solid = {}
[entities.right]
at = [17, 1.5, -4]
mesh.box.size = [26, 30, 0.4]
solid = {}
[entities.lintel]
at = [3, 9.5, -4]
mesh.box.size = [2, 14, 0.4]
solid = {}
[entities.sill]
at = [3, -6.75, -4]
mesh.box.size = [2, 13.5, 0.4]
solid = {}
[entities.door]
at = [3, 0, -4]
opening = { size = [2, 2.5], rooms = ["hall"] }
[entities.back]
at = [0, 1.5, 6]
mesh.box.size = [60, 30, 0.4]
solid = {}
[entities.rain]
at = [0, 1.5, -8]
sound.file = "rain"
[entities.fire]
at = [-14, 1.5, 1]
sound.file = "fire"
[entities.mill]
at = [0, 1.5, 9]
sound.file = "engine"
[entities.bell]
at = [0, 1.5, -90]
sound.file = "hum"
[entities.crowd]
at = [14, 1.5, 1]
sound = { file = "hum", range = 0 }
"#;

/// The same in a flat world, seen from the side: the hall is above.
const FLAT_WAYS: &str = r##"
[entities.eye]
at = [0, 0]
camera2 = { height = 14 }
hearing = { doors = true, measure = false }
[entities.hall]
at = [0, 7]
room = { size = [60, 10, 0] }
[entities.left]
at = [-14, 2]
shape2 = { form.rect.size = [32, 0.4], fill = "#445566" }
solid = {}
[entities.right]
at = [17, 2]
shape2 = { form.rect.size = [26, 0.4], fill = "#445566" }
solid = {}
[entities.door]
at = [3, 2]
opening = { size = [2, 0], rooms = ["hall"] }
[entities.floor]
at = [0, -3]
shape2 = { form.rect.size = [60, 0.4], fill = "#445566" }
solid = {}
[entities.rain]
at = [0, 5]
sound.file = "rain"
[entities.fire]
at = [-5, -1]
sound.file = "fire"
[entities.mill]
at = [0, -5]
sound.file = "engine"
[entities.bell]
at = [90, 0]
sound.file = "hum"
[entities.crowd]
at = [5, -1]
sound = { file = "hum", range = 0 }
"##;

#[test]
fn the_overlay_draws_what_inspect_tells() {
    for (scene, view) in [(WAYS, Some("top")), (FLAT_WAYS, None)] {
        let (_folder, mut host) = game(scene);
        step(&mut host, 2);
        let before = host.session.hash();
        let told = heard(&mut host);
        let by = |name: &str| told.iter().find(|one| one["by"] == name).unwrap_or_else(|| panic!("{told:?}"));
        assert!(by("fire").get("via").is_none() && by("fire").get("muffled").is_none(), "{told:?}");
        assert!(by("rain")["via"] == "door" && by("mill")["muffled"].as_f64() > Some(0.5), "{told:?}");

        let world = host.session.world().unwrap();
        let place = |name: &str| {
            let entity = world.find(name).unwrap();
            let flat = world.get::<Transform2>(entity).map(|at| Vec3::new(at.position.x, at.position.y, 0.));
            flat.unwrap_or_else(|| world.global(entity).origin)
        };
        let ear = match view {
            Some(_) => Ear::Space(world.global(world.find("eye").unwrap())),
            None => Ear::Flat { center: Vec2::ZERO, height: 14. },
        };
        let marks = ways(&host, ear, false);
        let [straight, around, wall] = inked(&marks.lines);
        assert_eq!(straight, [(place("eye"), place("fire"))]);
        assert_eq!(wall, [(place("eye"), place("mill"))]);
        assert!(around.len() >= 2, "{around:?}");
        assert_eq!((around[0].0, around[around.len() - 1].1), (place("eye"), place("rain")));
        assert!(around.windows(2).all(|two| two[0].1 == two[1].0), "{around:?}");
        // The cross at the ear is all that is left.
        assert_eq!(marks.lines.len(), 2 + around.len() + 3);

        for name in ["fire", "rain", "mill"] {
            let text = says(&marks, name);
            let db = text.split(" dB").next().and_then(|text| text.rsplit(' ').next()).map(str::parse::<f64>);
            let db = db.unwrap().unwrap_or_else(|_| panic!("{text}"));
            let loud = by(name)["loud"].as_f64().unwrap();
            assert!((db - 20. * loud.log10()).abs() < 0.7, "{text} and {loud}");
        }
        assert!(says(&marks, "bell").ends_with(", too far"), "{:?}", marks.labels);
        assert!(says(&marks, "crowd").contains(" dB"), "{:?}", marks.labels);
        let turn = |name: &str| marks.labels.iter().position(|(_, text, _)| text == says(&marks, name));
        assert!(["fire", "rain", "mill", "crowd"].iter().all(|name| turn("bell") < turn(name)), "{:?}", marks.labels);
        assert_eq!((says(&marks, "door"), says(&marks, "ear")), ("door", "ear"));
        for (name, of) in [("door", "door"), ("ear", "eye"), ("rain", "rain"), ("fire", "fire")] {
            let text = says(&marks, name);
            let at = marks.labels.iter().find(|(_, label, _)| label == text).unwrap().0;
            assert_eq!(at, place(of), "{text}");
        }
        assert!(!marks.labels.iter().any(|(_, text, _)| text.contains("wind")), "{:?}", marks.labels);
        // Nothing in the way of the player's own eye. In a flat world the ear is in the picture.
        let own = ways(&host, ear, true).labels.iter().any(|(_, text, _)| text == "ear");
        assert_eq!(own, view.is_none());

        let sight = view.map_or(Sight::Game, |view| Sight::parse(&json!(view), host.session.world()).unwrap());
        let size = [960, 540];
        let plain = host.take(&Shot { sight: sight.clone(), size, ..with(&[]) }).unwrap();
        let drawn = host.take(&Shot { sight: sight.clone(), size, ..with(&["sound"]) }).unwrap();
        keep(&drawn, if view.is_some() { "sound-space" } else { "sound-flat" });
        // In the middle of a way there is its ink and no label.
        let (lines, labels) = on_paper(&host.compose(&Shot { sight, size, ..with(&["sound"]) }).unwrap());
        let inks: [fn([i32; 3]) -> bool; 3] = [
            |[r, g, b]| g > r + 60 && g > b + 60,
            |[r, g, b]| r > b + 100 && g > b + 80,
            |[r, g, b]| r > g + 80 && r > b + 80,
        ];
        for (ways, is) in inked(&lines).iter().zip(inks) {
            for (from, to) in ways {
                let middle = (*from + *to) * 0.5;
                assert!(!labels.iter().any(|(_, ground)| ground.grow(4.).has_point(middle)), "{middle:?} {labels:?}");
                let has = |picture: &Pixels| {
                    let near = (-2..3).flat_map(|y| (-2..3).map(move |x| [middle.x as i32 + x, middle.y as i32 + y]));
                    near.map(|[x, y]| (y * size[0] as i32 + x) as usize * 4)
                        .any(|at| is([0, 1, 2].map(|i| i32::from(picture.rgba[at + i]))))
                };
                assert!(has(&drawn) && !has(&plain), "{middle:?}");
            }
        }
        assert_eq!(host.session.hash(), before, "a picture changes nothing");
    }
}

/// A flat world that the game draws by itself.
#[derive(Clone, Reflect)]
struct Pond {
    world: World,
}
impl Game for Pond {
    const NAME: &str = "pond";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let frog = world.spawn("frog");
        world.with(frog, Transform2::at(vec2(5., 3.))).with(frog, SoundSource::new("fire"));
        Ok(Self { world })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut Frame) {
        frame.flat(vec2(1., 2.), 10.);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

#[test]
fn a_flat_world_that_the_game_draws_has_an_ear_too() {
    let folder = tempfile::tempdir().unwrap();
    let mut host = Host::<Pond>::new(Session::new(1, None, folder.path().into()).unwrap());
    host.session.step();
    let (from, to) = only_way(&host.compose(&with(&["sound"])).unwrap());
    let unit = f64::from(SMALL[1]) / 10.;
    let middle = Vec2::new(SMALL[0] as f32, SMALL[1] as f32) * 0.5;
    assert!((from - middle).length() < 0.5, "{from:?}");
    assert!((to - middle - vec2(4., -1.) * unit).length() < 0.5, "{to:?}");
}

#[test]
fn a_scene_without_a_camera_has_the_ear_of_its_usual_view() {
    let ground = "[entities.ground]\nmesh.box.size = [8, 0.4, 8]\n";
    let (_folder, mut host) = game(&format!("{ground}[entities.fire]\nat = [1, 1, 0]\nsound.file = \"fire\""));
    step(&mut host, 1);
    let told = heard(&mut host)[0]["distance"].as_f64().unwrap();
    let Ear::Space(ear) = host.compose(&with(&[])).unwrap().ears()[0] else { panic!("no ear") };
    assert!((ear.origin.distance_to(vec3(1., 1., 0.)) - told).abs() < 0.01, "{told}");

    let top = Sight::parse(&json!("top"), host.session.world()).unwrap();
    let picture = host.compose(&Shot { sight: top, ..with(&["sound"]) }).unwrap();
    let from = picture.eye.unwrap().project(ear.origin, Vec2::new(SMALL[0] as f32, SMALL[1] as f32)).unwrap();
    assert!((only_way(&picture).0 - from).length() < 0.5, "{from:?}");
}

/// The camera of a player from behind is above what a plan cuts off.
#[test]
fn a_plan_shows_the_ways_up_to_the_ear() {
    let (_folder, mut host) = game(
        r#"
        [entities.player]
        at = [0, 0, 0]
        [entities.eye]
        at = [0, 6, 5]
        camera = {}
        [entities.ground]
        mesh.box.size = [20, 0.2, 20]
        [entities.fire]
        at = [3, 1, -3]
        sound.file = "fire"
    "#,
    );
    step(&mut host, 1);
    let plan = Sight::parse(&json!("plan"), host.session.world()).unwrap();
    let (from, to) = only_way(&host.compose(&Shot { sight: plan, ..with(&["sound"]) }).unwrap());
    let middle = Vec2::new(SMALL[0] as f32, SMALL[1] as f32) * 0.5;
    assert!((from.x - middle.x).abs() < 0.5 && from.y > middle.y + 40., "{from:?}");
    assert!(to.x > middle.x + 20. && to.y < middle.y - 20., "{to:?}");
}
