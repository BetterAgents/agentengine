use super::*;
use crate::{Hidden, Opening, host::Host, picture::Shot};

const SHELL: &str = r#"
[entities.runner]
at = [0, 0, 0]
anchor = {}
[entities.eye]
at = [-4, 1.25, 5]
camera = {}
sky.mood = "day"
[entities.door]
opening = { size = [2.1, 2.6], open = false }
[entities.panel]
at = [0, 1.25, 0]
mesh.box.size = [2.2, 2.6, 0.15]
[entities.walls]
at = [[-2.5, 1.25, 0], [2.5, 1.25, 0]]
mesh.box.size = [3, 2.6, 0.2]
"#;

const INTERIOR: &str = r##"
[entities.chamber]
at = [0, 1.25, -3]
room = { size = [8.1, 3, 6.2], level = 0 }
parts.jar = { mesh.ball.radius = 0.75, material.color = "#ee250c" }
"##;

#[test]
fn opening_a_place_changes_camera_visibility_and_keeps_its_shadows() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    write(root.path(), "scenes/base.toml", SHELL);
    write(root.path(), "scenes/inside.toml", INTERIOR);
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    // Measure room clipping independently of solid walls.
    host.session.settings.map_occlusion = false;
    advance(&mut host.session, 4);
    let place = Cell::Place("room".into());
    assert!(host.session.state.game.map.fully_present(&place));
    let door = host.session.world().unwrap().find("door").unwrap();
    let panel = host.session.world().unwrap().find("panel").unwrap();
    assert!(host.session.state.game.map.entrances(&place).eq([door]));
    let shot = Shot::new([160, 90]);
    let mut closed = None;
    for open in [false, true, false] {
        let world = &mut host.session.state.game.map.world;
        world.get_mut::<Opening>(door).unwrap().open = open;
        if open {
            world.with(panel, Hidden);
        } else {
            world.remove::<Hidden>(panel);
        }
        host.session.settings.cull_rooms = false;
        let all = host.take(&shot)?;
        let reference = host.painter()?.counted()?;
        host.session.settings.cull_rooms = true;
        let clipped = host.take(&shot)?;
        let report = host.painter()?.counted()?;
        assert!(clipped == all);
        assert_eq!(report["shadow_triangles"], reference["shadow_triangles"]);
        assert_eq!(report["triangles"] == reference["triangles"], open, "{report}");
        if let Some(previous) = &closed {
            assert_eq!(*previous == clipped, !open);
        } else {
            closed = Some(clipped);
        }
    }
    Ok(())
}

#[test]
fn a_named_room_needs_its_opening_and_all_its_references() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    let outside = SHELL.replace("open = false", "open = false, rooms = ['chamber']");
    write(root.path(), "scenes/base.toml", &format!("{outside}{INTERIOR}"));
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    // Measure room clipping independently of solid walls.
    host.session.settings.map_occlusion = false;
    advance(&mut host.session, 4);
    let shot = Shot::new([160, 90]);
    let before = host.take(&shot)?;
    let hidden = host.painter()?.counted()?["triangles"].as_u64().unwrap();
    let door = host.session.world().unwrap().find("door").unwrap();
    let world = &mut host.session.state.game.map.world;
    world.get_mut::<Opening>(door).unwrap().rooms.push("absent".into());
    assert!(before == host.take(&shot)?);
    let all = host.painter()?.counted()?["triangles"].as_u64().unwrap();
    assert!(all > hidden);
    host.session.state.game.map.world.remove::<Opening>(door);
    assert!(before == host.take(&shot)?);
    assert_eq!(host.painter()?.counted()?["triangles"], all);
    Ok(())
}
