//! Values and images used by an isolated run must belong to the same accepted revision.
use super::*;
use agentengine_core::{Color, Rect2, Vec2};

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
