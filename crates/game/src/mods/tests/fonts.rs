//! Fonts of mods. Only safe Rust may read them.
use super::*;
use crate::picture::{Pixels, Shot};

const INTER: &[u8] = include_bytes!("../../../../canvas/fonts/inter.ttf");
const GROTESK: &[u8] = include_bytes!("../../../../canvas/fonts/space-grotesk.ttf");

#[derive(Clone, Reflect)]
struct Sign {
    world: World,
}
impl Game for Sign {
    const NAME: &str = "sample";
    type Command = ();
    fn settings(settings: &mut Settings) {
        settings.mods = allow();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.load("main")? })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, _: &mut Step<()>) {}
}

/// The game shows a word in a font of its own, in a picture of so many units.
fn game(height: u32) -> Result<tempfile::TempDir> {
    let root = tempdir()?;
    let sign = "[entities.sign]\nat = [0, 0]\ntext2 = { text = 'MHM', size = 2, font = 'fonts/title.ttf' }";
    let eye = format!("[entities.eye]\nat = [0, 0]\ncamera2 = {{ height = {height}, background = 'black' }}");
    write(root.path(), "assets/scenes/main.toml", format!("{eye}\n{sign}"));
    write(root.path(), "assets/fonts/title.ttf", INTER);
    Ok(root)
}
fn open(root: &Path, names: &[&str]) -> Result<Play<Sign>> {
    Play::with_mods(root, 1, None, &selected(names))
}
/// How many fonts C code reads, with the two that are always there, and how many only safe Rust reads.
const STOCK: [usize; 2] = [3, 0];
const OF_A_MOD: [usize; 2] = [2, 1];
fn look(play: &mut Play<Sign>, readers: [usize; 2]) -> Result<Pixels> {
    let picture = play.step(1).host.take(&Shot::new([640, 360]))?;
    assert_eq!(play.host.composer.library.art().font_readers(), readers);
    Ok(picture)
}

#[test]
fn the_last_mod_gives_the_font_and_without_mods_the_game_has_its_own() -> Result<()> {
    let root = game(6)?;
    let root = root.path();
    let wide = install(root, "wide", "");
    write(&wide, "fonts/title.ttf", GROTESK);
    write(&install(root, "own", ""), "fonts/title.ttf", INTER);
    let stock = look(&mut open(root, &[])?, STOCK)?;
    let shown = look(&mut open(root, &["wide"])?, OF_A_MOD)?;
    assert!(shown.mismatches(&stock)? > 0);
    let mut both = open(root, &["own", "wide"])?;
    assert_eq!(look(&mut both, OF_A_MOD)?.mismatches(&shown)?, 0);
    let hints = selected(&["own", "wide"]).resolve(root, None, "sample", allow())?.hints;
    assert_eq!(hints[0].cause, "warning: `wide` overrides `own`");
    assert!(look(&mut open(root, &["wide", "own"])?, OF_A_MOD)?.mismatches(&shown)? > 0);

    // An edit brings the font to a game that goes on.
    let late = install(root, "late", "");
    let mut play = open(root, &["late"])?;
    assert_eq!(look(&mut play, STOCK)?.mismatches(&stock)?, 0);
    write(&late, "fonts/title.ttf", GROTESK);
    play.host.session.reload_scenes().unwrap();
    assert_eq!(look(&mut play, OF_A_MOD)?.mismatches(&shown)?, 0);

    // A pack is the same as its folder.
    pack(&wide, &root.join("wide.mod"))?;
    fs::remove_dir_all(&wide)?;
    fs::rename(root.join("wide.mod"), root.join("mods/wide.mod"))?;
    assert_eq!(look(&mut open(root, &["wide"])?, OF_A_MOD)?.mismatches(&shown)?, 0);
    assert_eq!(look(&mut open(root, &[])?, STOCK)?.mismatches(&stock)?, 0);
    Ok(())
}

#[test]
fn a_broken_font_is_a_fault_and_the_one_before_goes_on() -> Result<()> {
    let root = game(6)?;
    let root = root.path();
    let wide = install(root, "wide", "");
    write(&wide, "fonts/title.ttf", GROTESK);
    let mut play = open(root, &["wide"])?;
    let before = look(&mut play, OF_A_MOD)?;
    // The first one is cut off. The second one is whole, and has no letters that anybody could ask for.
    let mut mute = GROTESK.to_vec();
    change(&mut mute, b"cmap", 2, 0);
    for bad in [&GROTESK[..50_000], &mute] {
        write(&wide, "fonts/title.ttf", bad);
        let faults = play.host.session.reload_scenes().unwrap_err();
        assert!(faults[0].to_string().contains("fonts/title.ttf"), "{faults:?}");
        assert!(!faults[0].fix.is_empty(), "{faults:?}");
        assert_eq!(look(&mut play, OF_A_MOD)?.mismatches(&before)?, 0);
        assert!(text_failure(open(root, &["wide"])).contains("fonts/title.ttf"));
        assert!(text_failure(pack(&wide, &root.join("wide.mod"))).contains("fonts/title.ttf"));
    }
    write(&wide, "fonts/title.ttf", INTER);
    play.host.session.reload_scenes().unwrap();
    assert!(look(&mut play, OF_A_MOD)?.mismatches(&before)? > 0);
    Ok(())
}

/// With 60 units per em every letter reaches further than 8 em. C code would draw them all over the picture, and the
/// safe reader shows small boxes.
#[test]
fn no_c_code_reads_the_font_of_a_mod() -> Result<()> {
    let mut giant = GROTESK.to_vec();
    change(&mut giant, b"head", 18, 60);
    // Wide enough for all three letters, which are 15 em apart.
    let root = game(60)?;
    let root = root.path();
    let folder = install(root, "giant", "");
    write(&folder, "fonts/title.ttf", &giant);
    // It hides a font of the game here, and is one that the game has not got below.
    write(&install(root, "new", ""), "fonts/new.ttf", &giant);
    write(&root.join("mods/new"), "scenes/main.add.toml", "entities.sign.text2.font = 'fonts/new.ttf'");
    let lit = |picture: Pixels| picture.rgba.chunks_exact(4).filter(|pixel| pixel[0] > 32).count();
    let boxes = lit(look(&mut open(root, &["giant"])?, OF_A_MOD)?);
    assert_eq!(lit(look(&mut open(root, &["new"])?, OF_A_MOD)?), boxes);
    // The same bytes as a font of the game.
    write(root, "assets/fonts/title.ttf", &giant);
    let letters = lit(look(&mut open(root, &[])?, STOCK)?);
    assert!(boxes > 0 && letters > boxes * 4, "{boxes} {letters}");
    Ok(())
}

/// Write a number of 16 bits into a table, and the checksum that belongs to it.
fn change(font: &mut [u8], table: &[u8; 4], at: usize, new: u16) {
    let record = (12..).step_by(16).find(|&record| &font[record..record + 4] == table).unwrap();
    let place = u32::from_be_bytes(*font[record + 8..].first_chunk().unwrap()) as usize + at;
    font[place..place + 2].copy_from_slice(&new.to_be_bytes());
    mend(font);
}

/// Give every table the checksum that belongs to it, as far as the list and the tables are there.
pub(super) fn mend(font: &mut [u8]) {
    let number = |font: &[u8], at: usize| Some(u32::from_be_bytes(*font.get(at..)?.first_chunk()?));
    let count = number(font, 4).unwrap_or(0) as usize >> 16;
    for record in (0..count.min(64)).map(|i| 12 + i * 16) {
        let (Some(at), Some(length)) = (number(font, record + 8), number(font, record + 12)) else { return };
        let Some(table) = (at as usize).checked_add(length as usize).and_then(|end| font.get(at as usize..end)) else {
            continue;
        };
        let sum = table.chunks(4).enumerate().filter(|(i, _)| *i != 2 || &font[record..record + 4] != b"head");
        let sum = sum.fold(0u32, |sum, (_, part)| {
            let mut word = [0; 4];
            word[..part.len()].copy_from_slice(part);
            sum.wrapping_add(u32::from_be_bytes(word))
        });
        font[record + 4..record + 8].copy_from_slice(&sum.to_be_bytes());
    }
}

/// The menus of a game with a font of its own. A mod replaces the file.
#[test]
fn only_safe_rust_reads_the_font_that_a_mod_gives_to_the_menus() -> Result<()> {
    use agentengine_ui::Theme;
    static THEME: Tuning<Theme> = Tuning::new("theme.toml", "[fonts]\ntext = 'fonts/menu.ttf'");
    #[derive(Clone, Reflect)]
    struct Menus {}
    impl Game for Menus {
        const NAME: &str = "sample";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.mods = allow();
            settings.theme = Some(&THEME);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self {})
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn ui(&self, ui: &mut agentengine_ui::Ui, _: &mut Vec<()>) {
            ui.label("MHM");
        }
    }
    let root = tempdir()?;
    let root = root.path();
    write(root, "assets/fonts/menu.ttf", INTER);
    write(root, "assets/fonts/other.ttf", INTER);
    write(&install(root, "wide", ""), "fonts/menu.ttf", GROTESK);
    write(&install(root, "theme", ""), "theme.toml", "[fonts]\ntext = 'fonts/other.ttf'\ntitle = 'fonts/other.ttf'");
    write(&install(root, "lost", ""), "theme.toml", "\n\n[fonts]\ntext = 'fonts/nowhere.ttf'");
    let readers = |names: &[&str]| -> Result<[usize; 2]> {
        let mut play = Play::<Menus>::with_mods(root, 1, None, &selected(names))?;
        play.ui()?;
        Ok(play.host.composer.fonts()?.readers())
    };
    // The signs, the title and the two of the engine for its own pages.
    assert_eq!(readers(&[])?, [5, 0]);
    assert_eq!(readers(&["wide"])?, [4, 1]);
    // A mod can name others, and the pages and the picture agree on them.
    let mut play = Play::<Menus>::with_mods(root, 1, None, &selected(&["theme"]))?;
    play.ui()?;
    assert_eq!(play.host.composer.fonts()?.readers(), [5, 0]);
    let edition = play.host.composer.fonts()?.edition();
    for _ in 0..3 {
        play.step(1).host.prepare(&Shot::new([320, 180]))?;
        play.ui()?;
    }
    assert_eq!(play.host.composer.fonts()?.edition(), edition);
    // The fault is in the file that has the name.
    let mut play = Play::<Menus>::with_mods(root, 1, None, &selected(&["lost"]))?;
    play.ui()?;
    play.step(1).host.prepare(&Shot::new([320, 180]))?;
    let faults = play.mistakes();
    let lost: Vec<_> = faults.iter().filter(|fault| fault.cause.contains("nowhere")).collect();
    assert_eq!(lost.iter().map(|fault| (&*fault.file, fault.line)).collect::<Vec<_>>(), [("mods/lost/theme.toml", 4)]);
    // The pages that a font of a mod has filled are given back after a while.
    let mut play = Play::<Menus>::with_mods(root, 1, None, &selected(&["wide"]))?;
    play.ui()?;
    let letters: String = ('!'..='~').collect();
    let sizes: Vec<u16> = (100..250).collect();
    while !play.host.composer.fonts()?.is_crowded() {
        let fonts = play.host.composer.fonts()?;
        fonts.next_picture();
        fonts.warm(crate::frame::fonts::TEXT, &sizes, &letters, 1., 50)?;
    }
    for _ in 0..1201 {
        play.ui()?;
    }
    assert!(!play.host.composer.fonts()?.is_crowded());
    Ok(())
}
