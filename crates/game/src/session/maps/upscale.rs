use super::*;
use crate::{Upscale, host::Host, picture::Shot};
use agentengine_reflect::json;

/// The world shows its first sky, which is the one at the eye.
fn base(height: u32) -> String {
    let sky = format!("sky = {{ mood = 'day', render_height = {height}, upscale = 'fsr' }}");
    assert!(BASE.contains("sky.motion_blur = 1"));
    BASE.replace("sky.motion_blur = 1", &sky)
}

#[test]
fn a_window_can_grow_and_shrink_without_compiling_the_map_again() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    write(root.path(), "scenes/base.toml", &base(90));
    // The cell also brings the first mist.
    let mist = "[entities.mist]\nat = [8, 1, 8]\nair = { size = [6, 2, 6], density = 0.2 }\n";
    write(root.path(), ROW, &format!("{CELL}\nmesh = 'box'\n{mist}"));
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    let (small, large) = (Shot::new([160, 90]), Shot::new([320, 180]));
    host.show(&small)?;
    assert!(host.painter()?.drawn().get("upscale").is_none());
    let made = host.painter()?.gpu.pipelines_made();
    advance(&mut host.session, 3);
    assert!(host.session.world().unwrap().find("mist").is_some());
    for (shot, scene) in [(&large, true), (&small, false), (&large, true)] {
        host.show(shot)?;
        let drawn = host.painter()?.drawn();
        assert_eq!(drawn["scene_size"], json!([160, 90]));
        assert_eq!(drawn.get("upscale").is_some(), scene, "{drawn}");
        assert_eq!(drawn["pipelines"], made);
    }
    Ok(())
}

#[test]
fn a_method_that_is_not_there_gives_the_window_its_samples_back() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    // More than four times as large is too much where MetalFX runs, and elsewhere it is not there.
    write(root.path(), "scenes/base.toml", &base(40));
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    host.session.player.profile.preferences.upscale = Some(Upscale::Metalfx);
    let shot = Shot::new([320, 180]);
    host.show(&shot)?;
    let drawn = host.painter()?.drawn();
    assert_eq!((&drawn["upscale"]["requested"], &drawn["upscale"]["used"]), (&json!("metalfx"), &json!("spatial")));
    let made = host.painter()?.gpu.pipelines_made();
    for _ in 0..2 {
        host.show(&shot)?;
        let painter = host.painter()?;
        assert!(painter.drawn().get("upscale").is_none());
        assert_eq!(painter.drawn()["scene_size"], json!([71, 40]));
        assert!(painter.take_upscale_warning().is_none());
        assert_eq!(painter.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_function_for_the_picture_is_ready_before_the_first_one_and_its_lines_do_not_tremble() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    let ink =
        "//! numbers width=3\nfn screen(at: Pixel) -> vec3f { return at.color * (1.0 - outline(at, at.my.width)); }";
    write(root.path(), "scenes/base.toml", &base(90));
    write(root.path(), ROW, &format!("{CELL}\nmesh = 'box'\n"));
    std::fs::create_dir_all(root.path().join("shaders"))?;
    std::fs::write(root.path().join("shaders/ink.wgsl"), ink)?;
    let name = |host: &mut Host<Walk>, shader: Option<&str>| {
        let world = Game::world_mut(&mut host.session.state.game).unwrap();
        let one = world.find("look").unwrap_or_else(|| world.spawn("look"));
        world.insert(one, crate::PostProcess { shader: shader.map(str::to_owned), ..Default::default() });
    };
    let (small, large) = (Shot::new([160, 90]), Shot::new([320, 180]));
    // Nobody named it while the game loaded, and then somebody did.
    for first in [None, Some("ink")] {
        let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
        name(&mut host, first);
        host.show(&small)?;
        let made = host.painter()?.gpu.pipelines_made();
        advance(&mut host.session, 3);
        for shader in [Some("ink"), None, Some("ink")] {
            name(&mut host, shader);
            for shot in [&large, &small, &large] {
                host.show(shot)?;
                let drawn = host.painter()?.drawn();
                let rests = shader.is_some() || shot.size == small.size;
                assert_eq!(drawn.get("upscale").is_none(), rests, "{first:?} {shader:?} {drawn}");
                assert_eq!(drawn["pipelines"], made, "{first:?} {shader:?}");
            }
        }
        let log = host.session.log(Tick(0));
        assert!(log.iter().any(|(_, event)| event.to_string().contains("`upscale` rests")));
    }
    Ok(())
}
