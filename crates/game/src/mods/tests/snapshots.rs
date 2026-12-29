//! Values and images used by an isolated run must belong to the same accepted revision.
use super::*;
use agentengine_core::{Color, Rect2, Vec2};

#[test]
fn a_retained_tick_reports_the_file_identities_in_its_own_save() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "edit", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let mut live = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["edit"]))?;
    remember_all(&mut live);
    let before = live.file_mods();
    live.step(2);
    write(&layer, "tune.add.toml", "rate = 11");
    live.host.session.reload_scenes().unwrap();
    live.step(1);
    assert_ne!(live.file_mods(), before);

    let tape = live.host.history.get::<crate::tape::Tape<Sample>>().unwrap();
    let mut retained = Play::from_session(tape.stretches()[0].start.copy()?).still();
    retained.step(1);
    assert_eq!((retained.tick().0, retained.game().points), (1, 3));
    assert_eq!(retained.host.session.base().file_mods(), before);
    assert_eq!(retained.file_mods(), before);
    let saved: Value = serde_json::from_slice(&retained.save_bytes()).unwrap();
    assert_eq!(saved["file_mods"], json!(retained.file_mods()));
    assert_ne!(live.file_mods(), retained.file_mods());
    Ok(())
}

#[test]
fn a_rejected_new_scene_is_absent_from_both_lookup_and_read() -> Result<()> {
    let root = tempdir()?;
    stock(root.path());
    let layer = install(root.path(), "blue", "");
    write(&layer, "tune.add.toml", "rate = 3");
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&["blue"]))?;
    let extra = "assets/scenes/extra.toml";
    let text = "entities.pen.ink.amount = 42";
    let read = |run: &Play<Sample>| Start::new(1, None, run.host.session.base(), &Default::default()).read(extra);
    assert!(read(&play).is_err());
    write(root.path(), extra, text);
    write(&layer, "tune.add.toml", "rate = 'bad'");
    assert!(play.host.session.reload_scenes().is_err());
    assert!(!play.host.session.base().has_scene("extra"));
    let fault = read(&play).unwrap_err();
    assert!(!fault.fix.is_empty(), "{fault}");
    write(&layer, "tune.add.toml", "rate = 11");
    play.host.session.reload_scenes().unwrap();
    assert!(play.host.session.base().has_scene("extra"));
    assert_eq!(read(&play)?, text);
    Ok(())
}

#[derive(Clone, Reflect)]
pub(super) struct Card {}
impl Game for Card {
    const NAME: &str = "sample";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = allow();
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self {})
    }
    fn step(&mut self, _: &mut Step<()>) {}
    fn draw(&self, frame: &mut crate::Frame) {
        frame.image("card.png", Rect2::new(Vec2::ZERO, frame.size), Color::WHITE);
    }
}

#[test]
fn a_copied_canvas_uses_its_own_stock_image_even_with_the_same_layers() -> Result<()> {
    use crate::picture::{Pixels, Shot};

    let root = tempdir()?;
    let assets = root.path().join("assets");
    fs::create_dir_all(&assets)?;
    let paint =
        |color: [u8; 4]| Pixels { width: 4, height: 4, rgba: color.repeat(16) }.write_png(assets.join("card.png"));
    let layer = install(root.path(), "notes", "");
    write(&layer, "notes.txt", "no image");
    paint([20, 30, 200, 255])?;
    let mut live = Play::<Card>::with_mods(root.path(), 1, None, &selected(&["notes"]))?;
    let shot = Shot::new([80, 45]);
    let blue = live.host.take(&shot)?;
    let old = live.host.session.copy()?;
    let library = live.host.session.base().library.clone();
    paint([200, 30, 20, 255])?;
    library.cook_now();
    live.step(1);
    let red = live.host.take(&shot)?;
    assert!(red.mismatches(&blue)? > 0);
    assert_eq!(live.host.draw(&old, &shot)?.mismatches(&blue)?, 0);
    assert_eq!(live.host.take(&shot)?.mismatches(&red)?, 0);
    Ok(())
}
