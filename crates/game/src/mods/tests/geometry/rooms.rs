//! A room can get an older state of its own, or a save whose mods are not here.
use super::*;
use crate::physics::Collider;
use crate::picture::Pixels;

/// The game alone, and with a mod that has nothing to do with the room.
const RECEIVERS: [&[&str]; 2] = [&[], &["notes"]];

fn open(root: &Path, mods: &[&str]) -> Result<Play<Room>> {
    Play::with_mods(root, 1, None, &selected(mods))
}

fn scene(text: &str) -> Result<tempfile::TempDir> {
    let root = tempdir()?;
    write(root.path(), "assets/scenes/main.toml", text);
    let notes = install(root.path(), "notes", "");
    write(&notes, "notes.txt", "unrelated");
    Ok(root)
}

fn with_platform(root: &Path, parts: &str) -> Result<Play<Room>> {
    let layer = install(root, "bridge", "");
    write(&layer, "scenes/main.add.toml", format!("[entities.platform]\n{parts}"));
    platform(&layer, 3.)?;
    let mut donor = Play::with_mods(root, 1, None, &selected(&["notes", "bridge"]))?;
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    Ok(donor)
}

fn clear(play: &Play<Room>) -> bool {
    play.game().physics.ray(Vec3::new(8.5, 10., 8.25), -Vec3::UP, 20., &Filter::all()).is_none()
}

#[test]
fn recovery_drops_an_explicit_model_pending_at_the_save_tick() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let mut donor = with_platform(root.path(), "collider.shape.model.name='platform.glb'")?;
    platform(&root.path().join("mods/bridge"), 5.)?;
    donor.host.session.reload_scenes().unwrap();
    assert!(!donor.host.session.base().library.gave("platform.glb"));
    let saved = donor.save_bytes();
    for mods in RECEIVERS {
        let mut room = open(root.path(), mods)?;
        assert!(room.load_bytes(&saved).is_err());
        let omissions = room.load_without_missing_mods(&saved)?;
        assert!(clear(&room), "{mods:?}, {omissions:?}");
        assert!(omissions.iter().any(|s| s.contains("platform.glb")), "{omissions:?}");
        let world = &room.game().world;
        assert!(!world.has::<Collider>(world.find("platform").unwrap()));
        assert!(clear(room.step(2)));
    }
    assert!((distance(donor.step(1)) - 5.).abs() < 0.001);
    Ok(())
}

fn remove_hill(parts: &str) -> Result<(tempfile::TempDir, Play<Room>)> {
    let root = scene(&format!("[entities.platform]\nat=[8,0,9]\n{parts}"))?;
    let layer = install(root.path(), "hill", "");
    let change = "scenes/main.add.toml";
    write(
        &layer,
        change,
        "[entities.platform.terrain]\nkind='flat'\nsize=[8,8]\nheight=4\npicture='heights/field.png'\nrough=0\nflat=0",
    );
    fs::create_dir_all(layer.join("heights"))?;
    Pixels { width: 4, height: 4, rgba: vec![255; 64] }.write_png(layer.join("heights/field.png"))?;
    let mut play = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["hill"]))?;
    assert!((distance(play.step(1)) - 6.).abs() < 0.001);
    if !parts.is_empty() {
        let world = &mut play.game_mut().world;
        let id = world.find("platform").unwrap();
        world.get_mut::<Collider>(id).unwrap().friction = 0.25;
    }
    fs::remove_file(layer.join(change))?;
    play.host.session.reload_scenes().unwrap();
    Ok((root, play))
}

#[test]
fn removing_a_terrain_override_restores_the_authored_collider() -> Result<()> {
    let (root, mut play) = remove_hill("collider.shape.box.size=[4,2,4]")?;
    let mut fresh = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["hill"]))?;
    assert!((distance(fresh.step(1)) - 9.).abs() < 0.001);
    assert_eq!(distance(play.step(1)), distance(&fresh));
    let world = &play.game().world;
    assert_eq!(world.get::<Collider>(world.find("platform").unwrap()).unwrap().friction, 0.25);
    Ok(())
}

#[test]
fn removing_the_last_terrain_retires_the_fitted_height_collider() -> Result<()> {
    let (_root, mut play) = remove_hill("")?;
    assert!(clear(play.step(1)));
    let world = &play.game().world;
    assert!(!world.has::<Collider>(world.find("platform").unwrap()));
    Ok(())
}

fn delivered(mods: &[&str]) -> Result<(tempfile::TempDir, Play<Room>)> {
    let root = scene("[entities.platform]\nat=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}")?;
    platform(&root.path().join("assets"), 1.)?;
    let mut play = open(root.path(), mods)?;
    assert!((distance(play.step(1)) - 9.).abs() < 0.001);
    Ok((root, play))
}

#[test]
fn resuming_a_room_uses_the_live_box_after_deleting_the_model() -> Result<()> {
    for stock in [false, true] {
        let (_root, folder, mut play) = if stock {
            let (root, play) = delivered(&["notes"])?;
            let assets = root.path().join("assets");
            (root, assets, play)
        } else {
            room()?
        };
        let first = play.copy();
        remember_all(&mut play);
        play.step(2);
        let third = play.host.session.copy()?;
        fs::remove_file(folder.join("platform.glb"))?;
        write(&folder, "scenes/main.toml", "[entities.platform]\nat=[8,0,9]\nmesh.box.size=[4,4,4]\nsolid={}");
        if stock {
            play.host.session.base().library.cook_now();
        }
        play.host.session.reload_scenes().unwrap();
        let accepted = play.file_mods();
        let check = |play: &mut Play<Room>| {
            assert_eq!(play.file_mods(), accepted);
            assert!((distance(play.step(1)) - 8.).abs() < 0.001, "stock {stock}");
        };
        check(&mut play);
        assert_eq!(play.host.back(2)?.0, 2);
        check(&mut play);
        play.back(&first);
        assert_eq!(play.tick().0, 1);
        check(&mut play);
        play.host.session.go_to(third)?;
        assert_eq!(play.tick().0, 3);
        check(&mut play);
    }
    Ok(())
}

#[test]
fn a_rewound_room_gets_the_accepted_stock_model() -> Result<()> {
    let (root, mut play) = delivered(&["notes"])?;
    let old = play.copy();
    let branch = play.host.session.copy()?;
    platform(&root.path().join("assets"), 3.)?;
    play.host.session.base().library.cook_now();
    assert!((distance(play.step(1)) - 7.).abs() < 0.001);
    assert!((distance(play.back(&old).step(1)) - 7.).abs() < 0.001);
    play.host.session.go_to(branch)?;
    assert!((distance(play.step(1)) - 7.).abs() < 0.001);
    Ok(())
}

#[test]
fn own_triangles_with_the_name_of_a_model_file_are_told_once_and_are_the_reason_of_a_replay() -> Result<()> {
    for mods in RECEIVERS {
        let (_root, mut play) = delivered(mods)?;
        let (mut points, faces) = crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        points.iter_mut().for_each(|point| point.y += 2.);
        play.game_mut().physics.add_model("platform.glb", points, faces);
        // The session looks for problems every 30 ticks.
        assert!((distance(play.step(60)) - 7.).abs() < 0.001, "{mods:?}");
        let told = play.log().iter().filter(|line| line.contains("own:platform")).count();
        assert_eq!(told, mods.len(), "{:?}", play.log());
        // Without mods it is as ever: nothing knows of the triangles.
        let fault = play.check().err().map(|fault| fault.to_string()).unwrap_or_default();
        assert_eq!(fault.contains("its own triangles for `platform.glb`"), !mods.is_empty(), "{fault}");
        assert_eq!(fault.contains("own:platform"), !mods.is_empty(), "{fault}");
    }
    Ok(())
}

#[test]
fn creating_the_stock_assets_folder_can_repair_a_rejected_deletion() -> Result<()> {
    let (root, layer, mut play) = room()?;
    let assets = root.path().join("assets");
    assert!(!assets.exists());
    let before = play.file_mods();
    fs::remove_file(layer.join("platform.glb"))?;
    assert!(play.host.session.files.read(false).is_empty());
    assert!((distance(play.step(1)) - 9.).abs() < 0.001);
    assert!(play.host.session.files.retry.is_some());
    assert_eq!(play.file_mods(), before);
    fs::create_dir(&assets)?;
    platform(&assets, 3.)?;
    play.host.session.base().library.poll_next();
    assert!((distance(play.step(1)) - 7.).abs() < 0.001);
    assert!(play.host.session.files.retry.is_none());
    assert_ne!(play.file_mods(), before);
    Ok(())
}
