# How do I translate the texts of my game?

<!-- words: localisation, localization, translate, translation, i18n, language, languages, tr(), CSV, PO, string table, LocalizedString, German, French, Japanese, Chinese, Korean, CJK, boxes, tofu, font, texts -->

Put all texts into one file, by language and name, and ask for them with a function of your own. The language of the
player is kept with `step.keep`. The engine has no tables of its own for this.

```toml
# In `assets/texts.toml`:
[en]
coins = "{} of {} coins"
language = "Deutsch"
[de]
coins = "{} von {} Münzen"
language = "English"
```

```rust
// At the top of `src/state.rs`:
use std::collections::BTreeMap;
type Texts = BTreeMap<String, BTreeMap<String, String>>;
static TEXTS: Tuning<Texts> = Tuning::new("assets/texts.toml", include_str!("../assets/texts.toml"));
/// A text with its numbers put in. A name that is missing shows itself, so that somebody notices.
fn say(language: &str, name: &str, with: &[usize]) -> String {
    let text = TEXTS.get().get(language).and_then(|all| all.get(name));
    let text = text.map_or_else(|| format!("[{name}]"), String::clone);
    with.iter().fold(text, |text, number| text.replacen("{}", &number.to_string(), 1))
}
// In `settings`:
settings.tables.push(&TEXTS);
// In `struct State`:
pub language: String,
// In `new`, before `Ok(..)`:
let language = start.kept("language").unwrap_or("en".to_owned());
// In `Ok(Self { .. })` of `new`:
language,
// In `enum Command`:
Language(String),
// In `impl Game for State`:
/// It chooses the fonts and the shapes of letters, and translates nothing.
fn language(&self) -> &str {
    &self.language
}
// In `step`, with the other commands:
Command::Language(new) => {
    self.language.clone_from(new);
    step.keep("language", new.clone());
}
// In place of `ui.heading(format!("{} of {} coins", self.taken, self.taken as usize + coins));`:
ui.heading(say(&self.language, "coins", &[self.taken as usize, self.taken as usize + coins]));
if ui.id("language").button(say(&self.language, "language", &[])).clicked() {
    let other = if self.language == "en" { "de" } else { "en" };
    send.push(Command::Language(other.into()));
}
```

The button changes all texts at once, and a change of the file is seen while the game runs.

```sh
agentengine run "step 1; act coins/language click; step 2; expect language == de; ui coins; shot"
```

**Japanese, Chinese and Korean** share the codes of letters that each writes in its own way, so name the language as the web
does: `ja`, `ko`, `zh-Hans` (China), `zh-Hant` (Taiwan), `zh-HK`. The fonts of the engine lack these letters. Then they come
from the computer of the player, and look different on each. For the same letters everywhere, give the game a font for each
language in the file of `settings.theme`. What a language does not name is as in `[fonts]`. Noto Sans JP, SC, TC and KR may
be given away with a game, and have 5 to 18 MB:

```text
theme.toml                    [fonts]
                              text = "fonts/body.ttf"
                              [fonts.languages.ja]
                              fallback = ["fonts/noto-sans-jp.ttf"]   # Latin letters stay those of `body.ttf`
                              [fonts.languages.zh-Hans]
                              text = "fonts/noto-sans-sc.ttf"         # takes the place of `body.ttf`
```

`agentengine critic` tells of letters that are boxes, and of those that only this computer has. A `text2` in the world has
neither: name a `font` in it that has all its letters. Right-to-left, as for Arabic and Hebrew, is not there.
