//! The fonts of everything over the picture: those that the theme names, and the two of the engine.
use crate::base::Base;
use crate::frame::fonts;
use crate::game::Settings;
use crate::library::{Library, SeenFiles};
use crate::tuning::{Tuning, line};
use agentengine_assets::Font as File;
use agentengine_canvas::{Font, Fonts};
use agentengine_core::{Fault, Reload, Result};
use agentengine_ui::{Faces, FontFiles, Theme};
use std::sync::Arc;

const INTER: &[u8] = include_bytes!("../../canvas/fonts/inter.ttf");
const GROTESK: &[u8] = include_bytes!("../../canvas/fonts/space-grotesk.ttf");

/// The two of the engine, whatever the game names: for whoever makes the game, who reads numbers in small letters.
pub(crate) const OWN: Faces = Faces { body: Font(3), heading: Font(4) };

#[derive(Clone)]
struct Found {
    font: Arc<File>,
    /// Whether it came with the game. Only safe Rust reads one of a mod.
    stock: bool,
    /// As the theme has it, and where.
    name: String,
    place: String,
}

/// The files that the theme names.
#[derive(Default)]
pub(crate) struct Letters {
    theme: Option<&'static Tuning<Theme>>,
    named: FontFiles,
    seen: SeenFiles,
    text: Option<Found>,
    title: Option<Found>,
    fallback: Vec<Found>,
}

/// Each name with its place in the theme.
fn names(files: &FontFiles) -> impl Iterator<Item = (String, &str)> {
    let more = files.fallback.iter().enumerate().map(|(i, name)| (format!("fallback/{i}"), &**name));
    [("text".to_owned(), &*files.text), ("title".to_owned(), &*files.title)].into_iter().chain(more)
}

fn same(a: &Option<Found>, b: &Option<Found>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(&a.font, &b.font) && a.stock == b.stock,
        (None, None) => true,
        _ => false,
    }
}

impl Letters {
    /// Whether other files count than before. What is wrong with them the library tells.
    pub fn look(&mut self, theme: Option<&'static Tuning<Theme>>, library: &Library) -> bool {
        let none = FontFiles::default();
        let named = theme.map_or(&none, |theme| &theme.get().fonts);
        // No file is asked for, and mostly there is none.
        let renamed = *named != self.named;
        if !renamed && (*named == none || !library.changed_since(&mut self.seen)) {
            return false;
        }
        library.changed_since(&mut self.seen);
        let mut all = names(named).map(|(place, name)| {
            if name.is_empty() {
                return None;
            }
            match library.font(name) {
                Ok((font, stock)) => Some(Found { font, stock, name: name.to_owned(), place }),
                Err(fault) => {
                    library.fault(missing(theme, library, &place, name, fault));
                    None
                }
            }
        });
        let (text, title) = (all.next().flatten(), all.next().flatten());
        let fallback: Vec<Found> = all.flatten().collect();
        let as_before = same(&text, &self.text)
            && same(&title, &self.title)
            && fallback.len() == self.fallback.len()
            && fallback.iter().zip(&self.fallback).all(|(a, b)| same(&Some(a.clone()), &Some(b.clone())));
        (self.theme, self.named) = (theme, named.clone());
        (self.text, self.title, self.fallback) = (text, title, fallback);
        !as_before
    }

    /// `fonts::TEXT` and `fonts::TITLE` are the files of the game, and then come those of the engine.
    pub fn fonts(&self, library: &Library) -> Result<Fonts> {
        let mut all = Fonts::new()?;
        // The game goes on in the letters of the engine when a file is no good.
        let mut add = |found: &Option<Found>, own: Option<&'static [u8]>| {
            let made = found.as_ref().map(|one| {
                let made = match one.stock {
                    true => all.add(one.font.data.clone(), 0),
                    false => all.add_untrusted(&one.font.data, 0),
                };
                made.map_err(|fault| {
                    let (cause, fix) = (format!("font `{}`: {}", one.name, fault.cause), fault.fix);
                    at(self.theme, library, &one.place, &one.name, Fault::new(cause).fix(fix))
                })
            });
            match (made, own) {
                (Some(Ok(font)), _) => Ok((Some(font), true)),
                (made, own) => {
                    made.and_then(Result::err).into_iter().for_each(|fault| library.fault(fault));
                    own.map(|bytes| all.add(bytes.into(), 0)).transpose().map(|font| (font, false))
                }
            }
        };
        let (text, is_own) = add(&self.text, Some(INTER))?;
        add(&self.title, Some(GROTESK))?;
        add(&None, Some(INTER))?;
        add(&None, Some(GROTESK))?;
        let mut others: Vec<Font> = text.filter(|_| is_own).into_iter().collect();
        for found in &self.fallback {
            others.extend(add(&Some(found.clone()), None)?.0);
        }
        all.fall_back(OWN.body, &others)?;
        others.push(OWN.body);
        [fonts::TEXT, fonts::TITLE, OWN.heading].into_iter().try_for_each(|font| all.fall_back(font, &others))?;
        Ok(all)
    }
}

/// Why there is no such font, for whoever wrote its name.
fn missing(theme: Option<&'static Tuning<Theme>>, library: &Library, place: &str, name: &str, fault: Fault) -> Fault {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let (cause, fix) = if !library.folder().join("assets").join(name).is_file() {
        (fault.cause, fault.fix)
    } else if matches!(ending, "ttf" | "otf") {
        ("the file cannot be read as a font".to_owned(), "export it again as a TTF or an OTF".to_owned())
    } else if ending.eq_ignore_ascii_case("ttf") || ending.eq_ignore_ascii_case("otf") {
        let small = ending.to_ascii_lowercase();
        (format!("only small letters count as its ending, and it has `{ending}`"), format!("rename it to `.{small}`"))
    } else {
        ("the file is no ttf or otf".to_owned(), "convert it, or name another file".to_owned())
    };
    at(theme, library, place, name, Fault::new(format!("font `{name}`: {cause}")).fix(fix))
}
/// The fault at the line that names the file, in the theme of the game or of a mod.
fn at(theme: Option<&'static Tuning<Theme>>, library: &Library, place: &str, name: &str, fault: Fault) -> Fault {
    let Some(theme) = theme else { return fault };
    let place = format!("fonts/{place}");
    #[cfg(feature = "mods")]
    if let Some((file, line)) = library.mods().and_then(|mods| mods.line_of(theme.path(), &place, name)) {
        return fault.at(file, line);
    }
    #[cfg(not(feature = "mods"))]
    let _ = name;
    let text = std::fs::read_to_string(library.folder().join(theme.path())).ok();
    let text = text.or_else(|| theme.source().map(str::to_owned)).unwrap_or_default();
    fault.at(theme.path(), line(&text, &place, None))
}

/// A page can change its colors at any time, but what the game draws itself has the same fonts.
pub(crate) fn not_taken() -> Fault {
    Fault::new("`ui.set_theme` names other `fonts` than the theme of the settings, and they do not count")
        .fix("write `[fonts]` into the file of `settings.theme`: it counts for all pages and for `Game::draw`")
}

/// What is wrong with the fonts that the theme names, for somebody who only checks the files.
pub(crate) fn mistakes(base: &Base, library: &Library) -> Vec<Fault> {
    let theme = Settings::by(base.kind).theme;
    let told = library.take_faults();
    let mut letters = Letters::default();
    letters.look(theme, library);
    let mut faults = library.take_faults();
    faults.extend(letters.fonts(library).err());
    faults.extend(library.take_faults());
    told.into_iter().for_each(|fault| library.fault(fault));
    faults
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Game, Play, Settings, Start, Step};
    use agentengine_canvas::Align;
    use agentengine_reflect::Reflect;
    use agentengine_testkit::block_font;
    use agentengine_ui::Ui;

    static THEME: Tuning<Theme> = Tuning::new("theme.toml", "");

    #[derive(Clone, Reflect)]
    struct Page {
        /// A page that wants letters of its own.
        alone: bool,
    }
    impl Game for Page {
        const NAME: &str = "page";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.theme = Some(&THEME);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { alone: false })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn ui(&self, ui: &mut Ui, _: &mut Vec<()>) {
            if self.alone {
                let fonts = FontFiles { text: "other.ttf".into(), ..FontFiles::default() };
                ui.set_theme(Theme { fonts, ..Theme::default() });
            }
            ui.id("word").label("aa");
        }
    }

    /// Letters that are all 1000 wide, with `a` as a block of this width.
    fn font(letter: char, width: i16) -> Vec<u8> {
        block_font(&[(letter, [0, 0, width, 700])])
    }
    fn folder(theme: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("assets/fonts")).unwrap();
        for (name, bytes) in [("text", font('a', 100)), ("title", font('a', 200)), ("more", font('海', 300))] {
            std::fs::write(root.path().join(format!("assets/fonts/{name}.ttf")), bytes).unwrap();
        }
        std::fs::write(root.path().join("assets/fonts/words.ttf"), "no font").unwrap();
        std::fs::write(root.path().join("assets/fonts/web.woff2"), "wOF2").unwrap();
        std::fs::write(root.path().join("assets/fonts/LOUD.TTF"), font('a', 100)).unwrap();
        let mute = agentengine_testkit::font_with(&font('a', 100), &[(b"cmap", vec![0; 4])]);
        std::fs::write(root.path().join("assets/fonts/mute.ttf"), mute).unwrap();
        std::fs::write(root.path().join("theme.toml"), theme).unwrap();
        root
    }
    /// How wide the ink of a letter is at 20 pixels, and the whole word of the page.
    fn ink(play: &mut Play<Page>, font: Font, letter: char) -> usize {
        play.step(1).ui().unwrap();
        play.host.composer.fonts().unwrap().glyph_bitmap(font, letter, 20).unwrap().width
    }
    fn wide(play: &mut Play<Page>) -> f32 {
        play.step(1).ui().unwrap();
        play.host.menu.ui().unwrap().get("word").unwrap().rect.size.x
    }

    #[test]
    fn the_theme_names_the_letters_of_everything_and_can_change_them() -> Result<()> {
        let named = "[fonts]\ntext = 'fonts/text.ttf'\ntitle = 'fonts/title.ttf'\nfallback = ['fonts/more.ttf']";
        let root = folder(named);
        let mut play = Play::<Page>::in_folder(root.path(), 1, None)?;
        assert_eq!([ink(&mut play, fonts::TEXT, 'a'), ink(&mut play, fonts::TITLE, 'a')], [2, 4]);
        assert_eq!([ink(&mut play, fonts::TEXT, '海'), ink(&mut play, fonts::TITLE, '海')], [6, 6]);
        assert_eq!(wide(&mut play), 32.);
        // What nobody of them has comes from Inter, and whoever makes the game reads Inter everywhere.
        let all = play.host.composer.fonts()?;
        assert_eq!(all.shape(fonts::TITLE, "Ж", 20)?[0].font, OWN.body);
        let inter = all.get_string_size(OWN.body, "aa", Align::Left, -1., 16)?.x;
        // Without a word about fonts everything is as it was, also what the interface had measured.
        let pages = play.host.composer.fonts()?.edition();
        THEME.replace("[colors]\naccent = '#40c0ff'").unwrap();
        assert_eq!(wide(&mut play), inter);
        assert_ne!(play.host.composer.fonts()?.edition(), pages);
        // Another color is no reason to draw all letters again.
        let pages = play.host.composer.fonts()?.edition();
        THEME.replace("").unwrap();
        wide(&mut play);
        assert_eq!(play.host.composer.fonts()?.edition(), pages);
        assert!(play.mistakes().is_empty(), "{:?}", play.mistakes());
        Ok(())
    }

    #[test]
    fn a_font_that_is_not_there_is_told_with_its_line_and_the_engine_has_letters() -> Result<()> {
        let root = folder("");
        for (name, cause, fix) in [
            ("fonts/txt.ttf", "there is no such file", "fonts/text.ttf"),
            ("fonts/words.ttf", "cannot be read as a font", "export it again"),
            ("fonts/web.woff2", "is no ttf or otf", "convert it"),
            ("fonts/LOUD.TTF", "only small letters", "rename it to `.ttf`"),
            ("fonts/mute.ttf", "no letters that Unicode knows", "Export it again"),
        ] {
            std::fs::write(
                root.path().join("theme.toml"),
                format!("[fonts]\ntitle = 'fonts/title.ttf'\nfallback = [\n'fonts/more.ttf',\n'{name}']"),
            )?;
            let mut play = Play::<Page>::in_folder(root.path(), 1, None)?.still();
            assert_eq!(ink(&mut play, fonts::TITLE, 'a'), 4);
            let is_it =
                |fault: &&Fault| fault.cause == format!("font `{name}`: {cause}") || fault.cause.contains(cause);
            let base = play.host.session.base().clone();
            let told = mistakes(&base, &Library::new(root.path().to_owned()));
            let fault = told.iter().find(is_it).unwrap_or_else(|| panic!("{told:?}"));
            assert_eq!((&*fault.file, fault.line), ("theme.toml", 5), "{fault}");
            assert!(fault.fix.contains(fix), "{fault}");
            play.step(1);
            play.host.prepare(&crate::picture::Shot::new([320, 180]))?;
            assert!(play.log().iter().any(|line| line.contains(cause)), "{:?}", play.log());
        }
        Ok(())
    }

    #[test]
    fn a_page_cannot_have_fonts_of_its_own_and_hears_so() -> Result<()> {
        let root = folder("");
        let mut play = Play::<Page>::in_folder(root.path(), 1, None)?;
        play.ui()?;
        assert!(!play.log().iter().any(|line| line.contains("set_theme")));
        play.set("alone", true)?;
        play.ui()?;
        assert!(play.log().iter().any(|line| line.contains("set_theme")), "{:?}", play.log());
        Ok(())
    }
}
