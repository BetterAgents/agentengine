//! The fonts of everything over the picture: those that the theme names, and the two of the engine.
use crate::base::Base;
use crate::frame::fonts;
use crate::game::Settings;
use crate::library::{Library, SeenFiles};
use crate::tuning::{Tuning, line};
use agentengine_assets::Font as File;
use agentengine_canvas::{Font, Fonts};
use agentengine_core::{Fault, Reload, Result, closest};
use agentengine_ui::{Faces, FontFiles, LanguageFonts, Theme};
use std::sync::{Arc, LazyLock};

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

/// What a theme can name in place of a file: the fonts that the engine brings.
const BROUGHT: [&str; 2] = ["inter", "space-grotesk"];
/// The one of this very name. No file is asked for before, or a mod that brings its own Inter would change all letters.
fn brought(name: &str) -> Option<Arc<File>> {
    static ALL: LazyLock<[Arc<File>; 2]> =
        LazyLock::new(|| [INTER, GROTESK].map(|bytes| Arc::new(File { data: bytes.into() })));
    let i = BROUGHT.iter().position(|known| *known == name)?;
    Some(ALL[i].clone())
}

/// The files that the theme names.
#[derive(Default)]
pub(crate) struct Letters {
    theme: Option<&'static Tuning<Theme>>,
    named: FontFiles,
    language: String,
    /// The same as the fonts and the system know it.
    spoken: String,
    seen: SeenFiles,
    text: Option<Found>,
    title: Option<Found>,
    fallback: Vec<Found>,
}

/// Names that countries have, or that are written out, in place of those of languages.
const WRONG: [(&str, &str); 19] = [
    ("jp", "ja"),
    ("japanese", "ja"),
    ("jpn", "ja"),
    ("jap", "ja"),
    ("cn", "zh-Hans"),
    ("zho", "zh-Hans"),
    ("chi", "zh-Hans"),
    ("chinese", "zh-Hans"),
    ("tw", "zh-Hant"),
    ("hk", "zh-HK"),
    ("kr", "ko"),
    ("kor", "ko"),
    ("korean", "ko"),
    ("english", "en"),
    ("cz", "cs"),
    ("dk", "da"),
    ("gr", "el"),
    ("ua", "uk"),
    ("br", "pt-BR"),
];

/// All names of a language that count, from `zh-tw` over `zh-hant` to `zh`, and the one for shapes and for the system.
pub(crate) fn spoken(language: &str) -> Result<(Vec<String>, String)> {
    // As much as a standard asks everybody to take. A name can come from a save.
    if language.len() > 35 {
        let begin: String = language.chars().take(12).collect();
        return Err(Fault::new(format!("`{begin}…` is no name of a language: it has {} bytes", language.len()))
            .fix("write it as the web does, such as `ja`, `ko`, `zh-Hans`, `zh-Hant`, `de` or `pt-BR`"));
    }
    let name = language.to_ascii_lowercase().replace('_', "-");
    if name.is_empty() {
        return Ok(Default::default());
    }
    if let Some((_, right)) = WRONG.iter().find(|(wrong, _)| *wrong == name) {
        return Err(Fault::new(format!("there is no language `{language}`")).fix(format!("write `{right}`")));
    }
    let mut parts = name.split('-');
    let first = parts.next().unwrap_or_default();
    let is_name = (2..=3).contains(&first.len()) && first.bytes().all(|b| b.is_ascii_lowercase());
    if !is_name || !parts.all(|part| (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Err(Fault::new(format!("`{language}` is no name of a language"))
            .fix("write it as the web does, such as `ja`, `ko`, `zh-Hans`, `zh-Hant`, `de` or `pt-BR`"));
    }
    let has = |wanted: &[&str]| name.split('-').skip(1).any(|part| wanted.contains(&part));
    let known = match first {
        "zh" if has(&["hk", "mo"]) && !has(&["hans"]) => "zh-HK",
        "zh" if has(&["tw", "hant"]) && !has(&["hans"]) => "zh-Hant",
        "zh" => "zh-Hans",
        _ => &name,
    };
    let mut names = vec![name.clone()];
    names.extend(name.rmatch_indices('-').map(|(at, _)| name[..at].to_owned()));
    if first == "zh" {
        let writing = if known == "zh-Hans" { "zh-hans" } else { "zh-hant" };
        names.insert(names.len() - 1, writing.to_owned());
        names.insert(1, known.to_ascii_lowercase());
    }
    let known = known.to_owned();
    Ok((names, known))
}

/// Each file with its place in the theme, in the order of [`Letters::text`], `title` and `fallback`.
fn names(files: &FontFiles, language: &[String]) -> Vec<(String, String)> {
    let same =
        |name: &String| files.languages.iter().find(|(own, _)| own.to_ascii_lowercase().replace('_', "-") == *name);
    let alike = || {
        // Hong Kong can read what is for Taiwan, and the other way round.
        let writing = |name: &str| spoken(name).map(|(_, known)| known.replace("HK", "Hant")).ok();
        let wanted = writing(language.first()?)?;
        let all = files.languages.iter().filter(|(own, _)| writing(own).is_some_and(|known| known == wanted));
        all.max_by_key(|(own, _)| own.len())
    };
    // A bare `zh` is for China, so it comes after all that are for Taiwan.
    let exact = language.iter().filter(|name| *name != "zh").find_map(same);
    let own = exact.or_else(alike).or_else(|| language.iter().find_map(same));
    let of = |name: &str, pick: fn(&LanguageFonts) -> &String, usual: &String| match own {
        Some((language, fonts)) if !pick(fonts).is_empty() => {
            (format!("languages/{language}/{name}"), pick(fonts).clone())
        }
        _ => (name.to_owned(), usual.clone()),
    };
    let mut all = vec![of("text", |own| &own.text, &files.text), of("title", |own| &own.title, &files.title)];
    if let Some((language, fonts)) = own {
        let more = fonts.fallback.iter().enumerate();
        all.extend(more.map(|(i, name)| (format!("languages/{language}/fallback/{i}"), name.clone())));
    }
    all.extend(files.fallback.iter().enumerate().map(|(i, name)| (format!("fallback/{i}"), name.clone())));
    // A font of pixels for all languages still has the signs that the one for Japanese lacks.
    if all[0].0 != "text" && !files.text.is_empty() {
        all.push(("text".to_owned(), files.text.clone()));
    }
    all
}

fn same(a: &Option<Found>, b: &Option<Found>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(&a.font, &b.font) && a.stock == b.stock,
        (None, None) => true,
        _ => false,
    }
}

impl Letters {
    /// Whether other files count than before, or another language. What is wrong with them the library tells.
    pub fn look(&mut self, theme: Option<&'static Tuning<Theme>>, language: &str, library: &Library) -> bool {
        let none = FontFiles::default();
        let named = theme.map_or(&none, |theme| &theme.get().fonts);
        // No file is asked for, and mostly there is none.
        let renamed = *named != self.named || language != self.language;
        if !renamed && (*named == none || !library.changed_since(&mut self.seen)) {
            return false;
        }
        library.changed_since(&mut self.seen);
        let (spoken, known) = spoken(language).unwrap_or_else(|fault| {
            if language != self.language {
                library.fault(Fault { cause: format!("`Game::language`: {}", fault.cause), ..fault });
            }
            Default::default()
        });
        let all = names(named, &spoken);
        let mut all = all.iter().map(|(place, name)| {
            if name.is_empty() {
                return None;
            }
            match brought(name).map_or_else(|| library.font(name), |font| Ok((font, true))) {
                Ok((font, stock)) => Some(Found { font, stock, name: name.clone(), place: place.clone() }),
                Err(fault) => {
                    library.fault(missing(theme, library, place, name, fault));
                    None
                }
            }
        });
        let (text, title) = (all.next().flatten(), all.next().flatten());
        let fallback: Vec<Found> = all.flatten().collect();
        let as_before = known == self.spoken
            && same(&text, &self.text)
            && same(&title, &self.title)
            && fallback.len() == self.fallback.len()
            && fallback.iter().zip(&self.fallback).all(|(a, b)| same(&Some(a.clone()), &Some(b.clone())));
        (self.theme, self.named) = (theme, named.clone());
        (self.language, self.spoken) = (language.to_owned(), known);
        (self.text, self.title, self.fallback) = (text, title, fallback);
        !as_before
    }

    /// `fonts::TEXT` and `fonts::TITLE` are the files of the game, and then come those of the engine.
    pub fn fonts(&self, library: &Library) -> Result<Fonts> {
        let mut all = Fonts::new()?;
        all.set_language(&self.spoken);
        all.system_fallback(agentengine_platform::fonts::system_font);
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
        // The system takes a while for its first font, and nobody shall wait for it in the middle of a game.
        let first = match self.spoken.get(..2) {
            Some("ja" | "zh") => Some('字'),
            Some("ko") => Some('한'),
            _ => None,
        };
        first.map(|ch| all.glyph_advance(fonts::TEXT, ch, 16)).transpose()?;
        Ok(all)
    }
}

/// Why there is no such font, for whoever wrote its name.
fn missing(theme: Option<&'static Tuning<Theme>>, library: &Library, place: &str, name: &str, fault: Fault) -> Fault {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    let own = name.trim_end_matches(".ttf").trim_end_matches(".otf").replace(' ', "-");
    let own = Some(closest(&own, BROUGHT.into_iter())).filter(|advice| advice.starts_with("did you mean"));
    let (cause, fix) = if !library.folder().join("assets").join(name).is_file() {
        // A file of the game that is closer comes first.
        let is_near = fault.fix.starts_with("did you mean");
        (fault.cause, own.filter(|_| !is_near).unwrap_or(fault.fix))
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
    let Some(theme) = Settings::by(base.kind).theme else { return Vec::new() };
    let told = library.take_faults();
    let mut faults: Vec<Fault> = Vec::new();
    let languages = &theme.get().fonts.languages;
    for language in std::iter::once("").chain(languages.keys().map(String::as_str)) {
        if let Err(fault) = spoken(language) {
            faults.push(at(Some(theme), library, &format!("languages/{language}"), language, fault));
            continue;
        }
        let mut letters = Letters::default();
        letters.look(Some(theme), language, library);
        faults.extend(letters.fonts(library).err());
        for fault in library.take_faults() {
            // A font that all languages share is missing once.
            if !faults.contains(&fault) {
                faults.push(fault);
            }
        }
    }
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
        #[reflect(default)]
        language: String,
    }
    impl Game for Page {
        const NAME: &str = "page";
        type Command = ();
        fn settings(settings: &mut Settings) {
            settings.theme = Some(&THEME);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { alone: false, language: String::new() })
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn language(&self) -> &str {
            &self.language
        }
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
    fn a_theme_can_name_the_fonts_of_the_engine() -> Result<()> {
        let root = folder("[fonts]\ntext = 'space-grotesk'\ntitle = 'inter'");
        let mut play = Play::<Page>::in_folder(root.path(), 1, None)?;
        play.step(1).ui()?;
        let all = play.host.composer.fonts()?;
        let mut wide = |font| all.get_string_size(font, "Wording", Align::Left, -1., 40).unwrap().x;
        assert_eq!([wide(fonts::TEXT), wide(fonts::TITLE)], [wide(OWN.heading), wide(OWN.body)]);
        assert_ne!(wide(OWN.heading), wide(OWN.body));
        let mistakes: Vec<_> = play.mistakes().iter().map(ToString::to_string).collect();
        assert!(!mistakes.iter().any(|one| one.contains("theme")), "{mistakes:?}");
        for typo in ["Inter", "inter.ttf", "intre"] {
            let play = Play::<Page>::in_folder(folder(&format!("[fonts]\ntext = '{typo}'")).path(), 1, None)?;
            let mistakes: Vec<_> = play.mistakes().iter().map(ToString::to_string).collect();
            assert!(mistakes.iter().any(|one| one.contains("did you mean `inter`?")), "{typo}: {mistakes:?}");
        }
        Ok(())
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

    #[test]
    fn each_language_has_its_letters_while_the_game_runs() -> Result<()> {
        let root = folder("");
        for (name, letters) in [("jp", "直a"), ("sc", "直"), ("tc", "直")] {
            let width = [("jp", 400), ("sc", 500), ("tc", 600)].iter().find(|(own, _)| *own == name).unwrap().1;
            let letters: Vec<_> = letters.chars().map(|ch| (ch, [0, 0, width, 700])).collect();
            std::fs::write(root.path().join(format!("assets/fonts/{name}.ttf")), block_font(&letters))?;
        }
        std::fs::write(
            root.path().join("theme.toml"),
            "[fonts]\ntext = 'fonts/text.ttf'\nfallback = ['fonts/more.ttf']\n[fonts.languages.ja]\ntext = 'fonts/jp.ttf'\n\
             [fonts.languages.zh-CN]\nfallback = ['fonts/sc.ttf']\n[fonts.languages.zh-Hant]\ntitle = 'fonts/tc.ttf'",
        )?;
        let mut play = Play::<Page>::in_folder(root.path(), 1, None)?;
        // The widths at 20 pixels of 直 in texts and in titles, of `a`, and of 海, which one font has for all.
        for (language, [text, title, latin, sea]) in
            [("ja", [8, 8, 8, 6]), ("ja_JP", [8, 8, 8, 6]), ("zh-Hans", [10, 10, 2, 6]), ("zh", [10, 10, 2, 6])]
        {
            play.set("language", language)?;
            let found = [
                ink(&mut play, fonts::TEXT, '直'),
                ink(&mut play, fonts::TITLE, '直'),
                ink(&mut play, fonts::TEXT, 'a'),
                ink(&mut play, fonts::TEXT, '海'),
            ];
            assert_eq!(found, [text, title, latin, sea], "{language}");
        }
        for language in ["zh-TW", "zh-HK"] {
            play.set("language", language)?;
            assert_eq!(ink(&mut play, fonts::TITLE, '直'), 12, "{language}");
        }
        // The same language is no reason to read them again.
        let edition = play.host.composer.fonts()?.edition();
        play.step(3).ui()?;
        assert_eq!(play.host.composer.fonts()?.edition(), edition);
        assert!(play.mistakes().iter().all(|fault| fault.file != "theme.toml"), "{:?}", play.mistakes());
        Ok(())
    }

    #[test]
    fn a_language_that_does_not_exist_is_told_with_the_right_one() -> Result<()> {
        let root = folder("[fonts.languages.ja]\ntext = 'fonts/text.ttf'\n[fonts.languages.kr]\ntext = 'fonts/no.ttf'");
        let mut play = Play::<Page>::in_folder(root.path(), 1, None)?;
        let base = play.host.session.base().clone();
        let mut told = mistakes(&base, &Library::new(root.path().to_owned()));
        told.retain(|fault| fault.file == "theme.toml");
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!((&*told[0].file, told[0].line, &*told[0].fix), ("theme.toml", 3, "write `ko`"));
        for (wrong, fix) in [("jp", "write `ja`"), ("Japanese", "write `ja`"), ("日本語", "as the web does")] {
            play.set("language", wrong)?;
            play.step(1).ui()?;
            play.host.prepare(&crate::picture::Shot::new([320, 180]))?;
            let log = play.log();
            assert!(log.iter().any(|line| line.contains(wrong) && line.contains(fix)), "{log:?}");
        }
        assert_eq!(spoken("sr-Cyrl-RS")?.0, ["sr-cyrl-rs", "sr-cyrl", "sr"]);
        assert!(spoken(&format!("aa{}", "-a".repeat(9999))).is_err());
        // Whoever has one for China and one for Taiwan gets the right one, however they are called.
        for (own, language, wanted) in [
            (["zh", "zh-TW"], "zh-Hant", "zh-TW"),
            (["zh", "zh-TW"], "zh-HK", "zh-TW"),
            (["zh", "zh-HK"], "zh-TW", "zh-HK"),
            (["zh", "zh-TW"], "zh-Hans", "zh"),
            (["zh", "zh-CN"], "zh-Hans", "zh-CN"),
            (["zh", "ja"], "zh-Hant", "zh"),
        ] {
            let font = |name: &str| LanguageFonts { text: name.to_owned(), ..LanguageFonts::default() };
            let languages = own.iter().map(|name| ((*name).to_owned(), font(name))).collect();
            let files = FontFiles { languages, ..FontFiles::default() };
            assert_eq!(names(&files, &spoken(language)?.0)[0].1, wanted, "{own:?} {language}");
        }
        assert_eq!(spoken("zh-HK")?.1, "zh-HK");
        assert_eq!(spoken("zh-Hans-HK")?.1, "zh-Hans");
        Ok(())
    }
}
