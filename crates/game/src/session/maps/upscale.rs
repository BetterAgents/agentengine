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
