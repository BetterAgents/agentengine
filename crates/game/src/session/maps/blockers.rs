use super::*;
use crate::{Material, host::Host, picture::Shot};

const FILE: &str = r##"
[entities.runner]
at = [8, 0, 8]
anchor = {}
[entities.eye]
at = [-4, 1.25, 5]
camera = {}
sky.mood = "day"
[entities.door]
at = [250, 0, 8]
[entities.wall]
at = [0, 1.25, 0]
mesh.box.size = [5, 4, 0.2]
material.color = "#2e596e"
[entities.near]
at = [0, 1.25, -4]
mesh.ball.radius = 0.5
material.color = "#ee250c"
"##;

#[test]
fn walls_hide_only_while_opaque_and_in_the_current_view() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    write(root.path(), "scenes/base.toml", FILE);
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    advance(&mut host.session, 4);
    let shot = Shot::new([160, 90]);
    let wall = host.session.world().unwrap().find("wall").unwrap();
    let compare = |host: &mut Host<Walk>, hides| -> Result {
        host.session.settings.map_occlusion = false;
        let all = host.take(&shot)?;
        let before = host.painter()?.counted()?;
        host.session.settings.map_occlusion = true;
        let clipped = host.take(&shot)?;
        let after = host.painter()?.counted()?;
        assert!(clipped == all);
        assert_eq!(after["shadow_triangles"], before["shadow_triangles"]);
        assert_eq!(after["triangles"] != before["triangles"], hides, "{before} to {after}");
        Ok(())
    };
    compare(&mut host, true)?;
    host.session.state.game.map.world.with(wall, crate::Movable);
    compare(&mut host, false)?;
    host.session.state.game.map.world.remove::<crate::Movable>(wall);
    host.session.state.game.map.world.get_mut::<Material>(wall).unwrap().cut = 0.2;
    compare(&mut host, false)?;
    host.session.state.game.map.world.get_mut::<Material>(wall).unwrap().cut = 0.;
    compare(&mut host, true)?;
    host.session.state.game.map.world.get_mut::<Transform>(wall).unwrap().position.x = 8.;
    compare(&mut host, false)?;
    Ok(())
}
