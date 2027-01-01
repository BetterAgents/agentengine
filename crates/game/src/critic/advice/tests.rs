use super::*;
use crate::critic::Part;
use crate::{Game, Play, Start, Step};
use agentengine_core::Result;
use agentengine_reflect::{Reflect, json};

#[derive(Clone, Reflect)]
struct Pond {
    world: World,
}
impl Game for Pond {
    const NAME: &str = "pond";
    type Command = ();
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("main")? })
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut crate::Frame) {
        if self.world.find("override").is_some() {
            frame.sky.style = Some(crate::Style::Naturalistic);
        }
        if self.world.find("turn").is_some()
            && frame.tick.0 < 2
            && let Some(eye) = &mut frame.eye
        {
            let at = eye.place.origin;
            *eye = crate::Eye::looking(at, at - Vec3::FORWARD, eye.lens);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
}

const POND: &str = r#"
[entities.morning]
sky.mood = "day"
[entities.eye]
at = [0, 1.5, 4]
transform.rotation = [-12, 0, 0]
camera = {}
[entities.path]
at = [0, -0.2, 0]
mesh.plane.size = [12, 12]
[entities.pool]
water.size = [4, 4]
[entities.post]
mesh.box.size = [0.6, 2, 0.6]
[entities.bulb]
at = [1, 1.3, 1]
light = { energy = 0.001, range = 6 }
"#;

fn pond(text: &str) -> Play<Pond> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("assets/scenes");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("main.toml"), text).unwrap();
    let prefabs = folder.path().join("assets/prefabs");
    std::fs::create_dir_all(&prefabs).unwrap();
    std::fs::write(prefabs.join("light.toml"), r#"sky = { mood = "day" }"#).unwrap();
    let materials = folder.path().join("assets/materials");
    std::fs::create_dir_all(&materials).unwrap();
    std::fs::write(materials.join("clay.toml"), "roughness = 0.8").unwrap();
    let mut play = Play::<Pond>::in_folder(folder.path(), 1, None).unwrap();
    play.host.size = [240, 160];
    play
}

#[test]
fn a_dry_post_and_a_weak_lamp_get_notes_and_edits_in_their_own_tables() {
    agentengine_testkit::at_night!();
    let mut play = pond(POND);
    let judge = |play: &mut Play<Pond>| {
        let report = play
            .critic_of(&[Part::Look], |p| {
                p.step(2);
            })
            .unwrap();
        report
            .flaws
            .into_iter()
            .filter(|f| ["contact pass", "dry edge", "weak lamp"].contains(&f.fault.as_str()))
            .collect::<Vec<_>>()
    };
    let notes = judge(&mut play);
    assert_eq!(notes.len(), 3, "{notes:#?}");
    for (who, what, fix) in [
        ("pool", "`post`", "water.contact = true"),
        ("morning", "contact pass", "sky.occlusion = 0.75"),
        ("bulb", "under 2%", "in `light` on `bulb`, set `energy = "),
    ] {
        assert!(
            notes.iter().any(|f| !f.is_bad() && f.entity == who && f.what.contains(what) && f.fix.contains(fix)),
            "{notes:#?}"
        );
    }
    assert!(notes.iter().filter(|f| f.fault != "contact pass").all(|f| f.at.is_some()));
    let turned = judge(&mut pond(&(POND.to_owned() + "\n[entities.turn]\nat = [0, 0, 0]\n")));
    assert!(turned.iter().any(|f| f.fault == "weak lamp" && f.tick >= 2), "{turned:#?}");
    // Only the second of two players sees the pool and the lamp, in the right half.
    let away = "\n[entities.away]\nat = [0, 1.5, 4]\ntransform.rotation = [0, 180, 0]\ncamera.player = 1\n";
    let mut play = pond(&(POND.replace("camera = {}", "camera.player = 2") + away));
    let half = play.host.size[0] as i32 / 2;
    let second = judge(&mut play);
    for fault in ["weak lamp", "dry edge"] {
        let one = second.iter().find(|f| f.fault == fault).unwrap_or_else(|| panic!("{fault}: {second:#?}"));
        assert!(one.at.is_some_and(|[x, ..]| x >= half), "{one:#?}");
    }
    let inherited = pond(&POND.replace(r#"sky.mood = "day""#, r#"prefab = "light""#));
    let host = &inherited.host;
    let fix = edit(host, host.session.world().unwrap(), "morning", "sky", "occlusion", "0.75");
    assert!(!fix.written);
    assert!(fix.fix.contains("sky.occlusion = 0.75"), "{}", fix.fix);
    let own = POND
        .replace("sky.mood", "sky.occlusion = 0\nsky.mood")
        .replace("water.size", "water.contact = false\nwater.size")
        .replace("energy = 0.001", "energy = 2");
    assert_eq!(judge(&mut pond(&own)), []);

    // The post overlaps the bounding box of the pool but misses its round edge.
    let edge = POND
        .replace("sky.mood", "sky.reset = [\"occlusion\"]\nsky.mood")
        .replace("water.size = [4, 4]", "at = [-1, 0, -1]\nwater = { round = true, size = [1.7, 1.7] }")
        .replace("light = {", "light = { automatic = false, ");
    let cases = r#"
[entities.deck]
at = [-1, 0.65, -1]
mesh.box.size = [1.8, 0.1, 0.3]
[entities.dry]
at = [-1.45, 0, -1]
mesh.box.size = [0.2, 1, 0.2]
material = { like = "clay", reset = ["waterline"] }
[entities.pane]
at = [-0.55, 0, -1]
mesh.box.size = [0.2, 1, 0.2]
material.finish = "glass"
[entities.float]
at = [-1, 0, -0.7]
mesh.box.size = [0.2, 1, 0.2]
movable = {}
"#;
    assert_eq!(judge(&mut pond(&(edge + cases))), []);
}

#[test]
fn a_style_explains_itself_without_changing_the_state() {
    agentengine_testkit::at_night!();
    let mut play = pond(&POND.replace("sky.mood", "sky.style = \"naturalistic\"\nsky.mood"));
    let before = play.host.session.hash();
    let settings = play.host.appearance_verb(&json!({})).unwrap();
    assert_eq!(settings, play.host.appearance_verb(&json!({})).unwrap());
    let measured = play.host.appearance_verb(&json!({"measure":true})).unwrap();
    assert!(measured["view"]["focus_m"].as_f64().unwrap() > 0.);
    assert!(measured["view"]["exposure_gain"].as_f64().unwrap() > 0.);
    assert_eq!(before, play.host.session.hash());
    assert_eq!(settings["entity"], "morning");
    let inline = POND.replace(r#"sky.mood = "day""#, r#"sky = { style = "naturalistic" }"#);
    let inline = pond(&inline).host.appearance_verb(&json!({})).unwrap();
    assert_eq!(inline["edit_inside"], "sky");
    assert!(inline["restore_defaults"].as_array().unwrap().iter().any(|line| line == "motion_blur = 0"));
    assert_eq!(settings["view"]["contact_pass"], false);
    assert!(settings["view"]["sun_energy"].as_f64().unwrap() > 0.);
    assert_eq!(settings["sky"]["water_contact"], true);
    assert_eq!(settings["sky"]["tone"], "agx");
    let lines = settings["restore_defaults"].as_array().unwrap();
    let overrides = lines.iter().map(|line| line.as_str().unwrap()).collect::<Vec<_>>().join("\n");
    assert!(overrides.contains("sky.motion_blur = 0"));
    let reset = pond(&POND.replace("sky.mood", &format!("{overrides}\nsky.style = \"naturalistic\"\nsky.mood")));
    let lit = reset.game().world.first::<Sky>().unwrap().1.styled();
    assert_eq!((lit.occlusion, lit.tone, lit.water_contact), (0., None, Some(false)));
}

#[test]
fn appearance_follows_a_lone_camera_and_a_sky_supplied_by_the_game() {
    agentengine_testkit::at_night!();
    let bare =
        POND.replace("[entities.morning]\nsky.mood = \"day\"", "").replace("camera = {}", "camera.autofocus = true");
    let lens = pond(&bare).host.appearance_verb(&json!({})).unwrap();
    assert!(lens["entity"].is_null());
    assert_eq!(lens["view"]["autofocus"], true);
    let mut game = pond(&(POND.to_owned() + "\n[entities.override]\nat = [0, 0, 0]\n"));
    let info = game.host.appearance_verb(&json!({})).unwrap();
    assert_eq!(info["source"], "Game::draw");
    assert_eq!(info["style"], "naturalistic");
    assert_eq!(info["sky"]["water_contact"], true);
    assert_eq!(info["scene"]["entity"], "morning");
    assert!(info["scene"]["style"].is_null());
    let report = game
        .critic_of(&[Part::Look], |p| {
            p.step(2);
        })
        .unwrap();
    assert!(!report.flaws.iter().any(|f| f.fault == "dry edge"));
}
