use super::*;
use crate::{Material, host::Host, picture::Shot};

const HALL: &str = r##"
[entities.runner]
at = [8, 0, 8]
anchor = {}
[entities.door]
at = [250, 0, 8]
[entities.eye]
at = [20, 1.3, 30]
camera = {}
[entities.sky]
sky = { mood = "dusk", reflections = { screen = true } }
[entities.stone]
at = [21.8, 0.4, 25]
mesh.box.size = [0.6, 0.8, 0.6]
material = { color = "#596374", roughness = 0.53, mapping = "world", wet = 0.94 }
[entities.post]
at = [23, 1, 24]
mesh.box.size = [0.5, 2, 0.5]
material = { color = "#cd3720", emission = "#ff3015", energy = 2.5 }
"##;

const FLOOR: &str = r##"
[entities.paving]
at = [23, -0.05, 25]
mesh.box.size = [12, 0.1, 9]
material = { color = "#596374", roughness = 0.53, mapping = "world", wet = 0.94, polish = true }
"##;

#[test]
fn a_wet_polished_floor_can_arrive_in_a_loaded_map() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    write(root.path(), "scenes/base.toml", HALL);
    write(root.path(), ROW, FLOOR);
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    let shot = Shot::new([240, 160]);
    // The stone has the constants of the floor, and no polish.
    host.take(&shot)?;
    let made = host.painter()?.gpu.pipelines_made();
    assert!(host.painter()?.drawn().get("polish").is_none());
    advance(&mut host.session, 3);
    let wet = host.take(&shot)?;
    assert_eq!(host.painter()?.drawn()["polish"]["draws"], 1, "{}", host.painter()?.drawn());
    let paving = host.session.world().unwrap().find("paving").unwrap();
    let mut repaint = |change: &dyn Fn(&mut Material)| {
        change(host.session.state.game.map.world.get_mut::<Material>(paving).unwrap());
        let picture = host.take(&shot);
        assert_eq!(host.painter().unwrap().gpu.pipelines_made(), made);
        picture
    };
    let matt = repaint(&|look| look.polish = false)?;
    assert!(wet.mismatches(&matt)? > 200, "the post is in the floor");
    // It dries, and gets wet again in play.
    let dry = repaint(&|look| (look.polish, look.wet) = (true, 0.))?;
    assert_eq!(dry.mismatches(&repaint(&|look| look.polish = false)?)?, 0, "too rough to mirror");
    assert_eq!(wet.mismatches(&repaint(&|look| (look.polish, look.wet) = (true, 0.94))?)?, 0);
    Ok(())
}
