//! Values and images used by an isolated run must belong to the same accepted revision.
use super::*;
use agentengine_core::{Color, Rect2, Vec2};

#[test]
fn editing_an_empty_selection_changes_only_its_own_tuning() -> Result<()> {
    use crate::tune::Spot;

    let root = tempdir()?;
    stock(root.path());
    let mut plain = Play::<Sample>::in_folder(root.path(), 1, None)?.still();
    let mut isolated = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[]))?.still();
    let mut sibling = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[]))?.still();
    let rate = Spot::File("tune.toml".into(), "rate".into());
    let host = &mut isolated.host;
    host.tune.set(&mut host.session, &rate, &json!(11))?;
    assert_eq!(host.tune.value(&host.session, &rate), Some(json!(11)));
    let points = |run: &mut Play<Sample>| run.step(1).game().points;
    assert_eq!((points(&mut isolated), points(&mut plain), points(&mut sibling)), (11, 2, 2));
    assert_eq!(fs::read_to_string(root.path().join("tune.toml"))?, "rate = 2\nextra = 5");
    Ok(())
}

#[test]
fn table_drafts_follow_the_session_through_undo_copy_reload_and_save() -> Result<()> {
    use crate::tune::Spot;
    let root = tempdir()?;
    stock(root.path());
    let sibling = Play::<Sample>::in_folder(root.path(), 1, None)?.still();
    let mut play = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[]))?.still();
    let rate = Spot::File("tune.toml".into(), "rate".into());
    let host = &mut play.host;
    host.tune.set(&mut host.session, &rate, &json!(11))?;
    assert!(host.tune.set(&mut host.session, &rate, &json!("invalid")).is_err());
    let old = host.session.copy()?;
    host.tune.undo(&mut host.session)?;
    assert_eq!(rates(&play).0, 2);
    {
        let _scope = old.base().tables();
        assert_eq!(RULES.rate, 11);
    }
    let host = &mut play.host;
    host.tune.redo(&mut host.session)?;
    write(root.path(), "assets/cost.toml", "rate=41\nextra=8");
    host.session.reload_scenes().unwrap();
    assert_eq!(rates(&play), (11, 5, 41, 8));
    let host = &mut play.host;
    host.tune.save(&mut host.session, None)?;
    assert_eq!(rates(&play).0, 11);
    assert_eq!(rates(&sibling).0, 2);
    let new = Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[]))?;
    assert_eq!(rates(&new), (11, 5, 41, 8));
    Ok(())
}

#[test]
fn saving_an_isolated_table_keeps_the_edit_and_the_other_fields_written_outside() -> Result<()> {
    use crate::tune::Spot;
    for file in ["tune.toml", "assets/cost.toml"] {
        let root = tempdir()?;
        stock(root.path());
        write(root.path(), file, "rate = 2\nextra = 5");
        let open = || Play::<Sample>::with_mods(root.path(), 1, None, &selected(&[])).map(Play::still);
        let (mut play, sibling) = (open()?, open()?);
        let values = |run: &Play<Sample>| {
            let (rate, extra, cost, other) = rates(run);
            if file == "tune.toml" { (rate, extra) } else { (cost, other) }
        };
        let rate = Spot::File(file.into(), "rate".into());
        let host = &mut play.host;
        host.tune.set(&mut host.session, &rate, &json!(11))?;
        write(root.path(), file, "rate = 2\nextra = 8 # keep this");
        host.tune.save(&mut host.session, None)?;
        assert!(fs::read_to_string(root.path().join(file))?.contains("# keep this"));
        assert_eq!(values(&open()?), (11, 8), "{file}");
        assert_eq!(values(&play), (11, 8), "{file}");
        assert_eq!(values(&sibling), (2, 5), "{file}");
        let host = &mut play.host;
        assert_eq!(host.tune.value(&host.session, &rate), Some(json!(11)));
        host.tune.set(&mut host.session, &rate, &json!(13))?;
        host.tune.save(&mut host.session, None)?;
        assert_eq!(values(&play), (13, 8), "{file}");
        assert_eq!(values(&open()?), (13, 8), "{file}");
    }
    Ok(())
}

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
