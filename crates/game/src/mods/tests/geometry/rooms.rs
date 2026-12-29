//! A room can receive an older state, or a state made with different files.
use super::*;
use crate::physics::Collider;
use crate::picture::Pixels;
use crate::{Mesh, Solid};

#[derive(Clone, Copy, Debug)]
enum Files {
    Plain,
    Empty,
    Notes,
}

impl Files {
    fn open(self, root: &Path) -> Result<Play<Room>> {
        match self {
            Self::Plain => Play::in_folder(root, 1, None),
            Self::Empty => Play::with_mods(root, 1, None, &selected(&[])),
            Self::Notes => Play::with_mods(root, 1, None, &selected(&["notes"])),
        }
    }
}

const RECEIVERS: [Files; 3] = [Files::Plain, Files::Empty, Files::Notes];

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
    for files in RECEIVERS {
        let mut room = files.open(root.path())?;
        assert!(room.load_bytes(&saved).is_err());
        let omissions = room.load_without_missing_mods(&saved)?;
        assert!(clear(&room), "{files:?}, {omissions:?}");
        assert!(omissions.iter().any(|s| s.contains("platform.glb")), "{omissions:?}");
        let world = &room.game().world;
        assert!(!world.has::<Collider>(world.find("platform").unwrap()));
        assert!(clear(room.step(2)));
    }
    assert!((distance(donor.step(1)) - 5.).abs() < 0.001);
    Ok(())
}

#[test]
fn a_recovered_room_cannot_hit_a_removed_entity_before_its_first_step() -> Result<()> {
    let root = scene("entities.kept.at=[1,0,2]")?;
    let donor = with_platform(root.path(), "at=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}")?;
    let saved = donor.save_bytes();
    for files in RECEIVERS {
        let mut room = files.open(root.path())?;
        let omissions = room.load_without_missing_mods(&saved)?;
        assert!(room.game().world.find("kept").is_some());
        assert!(room.game().world.find("platform").is_none(), "{omissions:?}");
        assert!(clear(&room), "{files:?}, {omissions:?}");
        assert!(clear(room.step(2)));
    }
    Ok(())
}

#[test]
fn recovery_retires_an_entity_even_when_the_scene_already_removed_its_collider() -> Result<()> {
    let root = scene("entities.kept.at=[1,0,2]")?;
    let mut donor = with_platform(root.path(), "at=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}")?;
    write(
        root.path(),
        "mods/bridge/scenes/main.add.toml",
        "[entities.platform]\nat=[8,0,9]\nmesh.model.file='platform.glb'",
    );
    donor.host.session.reload_scenes().unwrap();
    let world = &donor.game().world;
    assert!(!world.has::<Collider>(world.find("platform").unwrap()));
    // Save between the scene edit and the next physics step.
    let saved = donor.save_bytes();
    for files in RECEIVERS {
        let mut room = files.open(root.path())?;
        let omissions = room.load_without_missing_mods(&saved)?;
        assert!(room.game().world.find("platform").is_none(), "{omissions:?}");
        assert!(clear(&room), "{files:?}, {omissions:?}");
        assert!(clear(room.step(1)));
    }
    Ok(())
}

#[test]
fn a_copied_room_fits_the_receivers_scene_without_the_donors_model() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let donor = with_platform(root.path(), "mesh.model.file='platform.glb'\nsolid={}")?;
    for files in RECEIVERS {
        for session in [false, true] {
            let mut room = files.open(root.path())?;
            let selected = room.file_mods();
            if session {
                room.host.session.go_to(donor.host.session.copy()?)?;
            } else {
                room.back(&donor.copy());
            }
            assert_eq!(room.file_mods(), selected);
            let world = &room.game().world;
            let id = world.find("platform").unwrap();
            assert!(!world.has::<Mesh>(id) && !world.has::<Solid>(id), "{files:?} {session}");
            assert!(!world.has::<Collider>(id));
            assert!(clear(&room));
            assert!(clear(room.step(2)));
            assert!((distance(&donor) - 7.).abs() < 0.001);
        }
    }
    Ok(())
}

#[test]
fn a_room_cannot_import_a_missing_scene_with_a_file_only_model() -> Result<()> {
    let root = scene("entities.kept.at=[1,0,2]")?;
    let layer = install(root.path(), "bridge", "");
    write(&layer, "scenes/extra.toml", "[entities.platform]\nat=[8,0,9]\ncollider.shape.model.name='platform.glb'");
    platform(&layer, 3.)?;
    let mut donor = Play::<Room>::with_mods(root.path(), 1, Some("extra"), &selected(&["bridge"]))?;
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    for files in RECEIVERS {
        let mut room = files.open(root.path())?;
        let before = room.save_bytes();
        let fault = room.host.session.go_to(donor.host.session.copy()?).unwrap_err();
        assert!(fault.to_string().contains("platform.glb") && !fault.fix.is_empty(), "{fault}");
        assert_eq!(room.save_bytes(), before);
        room.back(&donor.copy());
        assert_eq!(room.save_bytes(), before);
        assert!(clear(&room) && clear(room.step(2)), "{files:?}");
        assert!(room.game().world.find("kept").is_some());
    }
    assert!((distance(&donor) - 7.).abs() < 0.001);
    Ok(())
}

// Use the same name and scene for a model supplied by the game, one
// delivered by stock, and one that came from a now absent layer.
fn request_platform(play: &mut Play<Room>) {
    let world = &mut play.game_mut().world;
    let id = world.find("platform").unwrap();
    world.insert(id, Collider::model("platform.glb"));
}

#[test]
fn a_runtime_only_collider_can_move_from_stock_to_a_layered_room() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let mut donor = Files::Plain.open(root.path())?;
    request_platform(&mut donor);
    let points = [(0., 0.), (2., 0.), (2., -2.), (0., -2.)].map(|(x, z)| Vec3::new(x, 3., z));
    donor.game_mut().physics.add_model("platform.glb", points.into(), vec![[0, 1, 2], [0, 2, 3]]);
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    for session in [true, false] {
        let mut room = Files::Notes.open(root.path())?;
        let selected = room.file_mods();
        if session {
            room.host.session.go_to(donor.host.session.copy()?)?;
        } else {
            room.back(&donor.copy());
        }
        assert_eq!(room.tick(), donor.tick(), "session {session}");
        assert_eq!(room.file_mods(), selected);
        assert!((distance(&room) - 7.).abs() < 0.001);
        assert!((distance(room.step(2)) - 7.).abs() < 0.001);
    }
    Ok(())
}

fn refuse_platform(moment: &crate::session::Moment<Room>, branch: Session<Room>) -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let mut room = Files::Notes.open(root.path())?;
    let before = room.save_bytes();
    room.back(moment);
    assert_eq!(room.save_bytes(), before);
    let fault = room.host.session.go_to(branch).unwrap_err();
    assert!(fault.to_string().contains("platform.glb") && !fault.fix.is_empty(), "{fault}");
    assert_eq!(room.save_bytes(), before);
    assert!(clear(room.step(2)));
    Ok(())
}

#[test]
fn a_pinned_layer_model_is_still_a_file_after_removing_its_source() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let layer = install(root.path(), "bridge", "");
    platform(&layer, 3.)?;
    let mut donor = Play::<Room>::with_mods(root.path(), 1, None, &selected(&["bridge"]))?;
    request_platform(&mut donor);
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    let (moment, branch) = (donor.copy(), donor.host.session.copy()?);
    fs::remove_file(layer.join("platform.glb"))?;
    refuse_platform(&moment, branch)
}

#[test]
fn a_stock_model_deleted_just_before_copying_is_still_a_file() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let assets = root.path().join("assets");
    platform(&assets, 3.)?;
    let mut donor = Files::Plain.open(root.path())?;
    request_platform(&mut donor);
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    // The manifest can change between ticks while the solver still
    // contains the previously delivered triangles.
    fs::remove_file(assets.join("platform.glb"))?;
    let library = &donor.host.session.base().library;
    library.cook_now();
    assert!(library.path(agentengine_assets::Kind::Model, "platform.glb").is_none());
    refuse_platform(&donor.copy(), donor.host.session.copy()?)
}

#[test]
fn an_unreadable_stock_blob_does_not_turn_a_delivery_into_a_runtime_model() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    platform(&root.path().join("assets"), 3.)?;
    let mut donor = Files::Plain.open(root.path())?;
    request_platform(&mut donor);
    assert!((distance(donor.step(1)) - 7.).abs() < 0.001);
    let cooked = root.path().join(".x/assets");
    let assets = agentengine_assets::Assets::open(&cooked)?;
    let blob = assets.blob("platform.glb").unwrap();
    fs::remove_file(cooked.join("blobs").join(&blob))?;
    assert!(assets.get::<agentengine_assets::Model>("platform.glb").is_err());
    assert_eq!(assets.blob("platform.glb"), Some(blob));
    refuse_platform(&donor.copy(), donor.host.session.copy()?)
}

#[test]
fn a_room_with_an_unusable_receiving_mesh_is_refused_before_install() -> Result<()> {
    let root = scene("entities.platform.at=[8,0,9]")?;
    let donor = with_platform(root.path(), "mesh.model.file='platform.glb'\nsolid={}")?;
    let receiver = install(root.path(), "receiver", "");
    write(
        &receiver,
        "scenes/main.add.toml",
        "entities.platform.mesh.model.file='absent.glb'\nentities.platform.solid={}",
    );
    let mut play = Play::<Room>::with_mods(root.path(), 7, None, &selected(&["receiver"]))?;
    let before = play.save_bytes();
    let fault = play.host.session.go_to(donor.host.session.copy()?).unwrap_err();
    assert!(fault.to_string().contains("absent.glb") && !fault.fix.is_empty(), "{fault}");
    assert_eq!(play.save_bytes(), before);
    play.back(&donor.copy());
    assert_eq!(play.save_bytes(), before);
    assert!(clear(&play));
    assert!((distance(&donor) - 7.).abs() < 0.001);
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

fn delivered(files: Files) -> Result<(tempfile::TempDir, Play<Room>)> {
    let root = scene("[entities.platform]\nat=[8,0,9]\nmesh.model.file='platform.glb'\nsolid={}")?;
    platform(&root.path().join("assets"), 1.)?;
    let mut play = files.open(root.path())?;
    assert!((distance(play.step(1)) - 9.).abs() < 0.001);
    Ok((root, play))
}

#[test]
fn resuming_a_room_uses_the_live_box_after_deleting_the_model() -> Result<()> {
    for stock in [false, true] {
        let (_root, folder, mut play) = if stock {
            let (root, play) = delivered(Files::Empty)?;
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
fn a_room_rewind_rechecks_deliveries_against_the_accepted_stock_model() -> Result<()> {
    for files in [Files::Empty, Files::Notes, Files::Plain] {
        let (root, mut play) = delivered(files)?;
        let old = play.copy();
        let branch = play.host.session.copy()?;
        platform(&root.path().join("assets"), 3.)?;
        play.host.session.base().library.cook_now();
        assert!((distance(play.step(1)) - 7.).abs() < 0.001, "{files:?}");
        assert!((distance(play.back(&old).step(1)) - 7.).abs() < 0.001, "{files:?}");
        play.host.session.go_to(branch)?;
        assert!((distance(play.step(1)) - 7.).abs() < 0.001, "{files:?}");
    }
    Ok(())
}

#[test]
fn recording_the_last_ticks_keeps_an_already_delivered_runtime_model() -> Result<()> {
    for files in [Files::Empty, Files::Notes, Files::Plain] {
        let (_root, mut play) = delivered(files)?;
        let (mut points, faces) = crate::bodies::triangles("platform.glb", &play.host.session.base().library).unwrap();
        for point in &mut points {
            point.y += 2.;
        }
        play.game_mut().physics.add_model("platform.glb", points, faces);
        remember_all(&mut play);
        assert!((distance(play.step(2)) - 7.).abs() < 0.001);
        let history = play.host.history.get::<crate::tape::Tape<Room>>().unwrap();
        let replay = history.record_last(&play.host.session, 2, || Ok(()))?()?;
        assert_eq!((replay.from.0, replay.until.0), (1, 3));
        if !matches!(files, Files::Notes) {
            assert!(crate::recording::unwrap(&replay.start).unwrap().file_models()?.is_none());
        }
        play.host.session.play(replay)?;
        assert!((distance(play.step(2)) - 7.).abs() < 0.001, "{files:?}");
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
