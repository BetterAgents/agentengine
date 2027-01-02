# How do I translate a game and switch languages while playing?

<!-- words: localisation, localization, translate, translation, i18n, language, languages, tr(), CSV, PO, string table, LocalizedString, German, French, Japanese, Chinese, Korean, CJK, boxes, tofu, font, texts, Arabic, Hebrew, right to left, RTL, bidi, plurals -->

For an existing game run `agentengine texts --lift` once. It moves literal widget labels and drawn text in
`Game::ui` and `draw` into English, registers the table, checks the build and prints how to undo the change.
It lists expressions like `format!` for you to translate by hand. Keep the generated registration and extend
the list with your languages. For built-in settings replace `ui.preferences` with individual rows, e.g.
`ui.id("volume").preference(&TEXTS.text(self.language(), "volume"), Preference::Volume)`.
For a new game the whole change looks like this.

```toml
# In `assets/texts/en.toml`:
coins = { one = "{count} coin", other = "{count} coins" }
language = "Deutsch"
```

```toml
# In `assets/texts/de.toml`:
coins = { one = "{count} Münze", other = "{count} Münzen" }
language = "English"
```

```rust
// At the top of `src/state.rs`:
static EN: Tuning<Messages> = Tuning::new("assets/texts/en.toml", include_str!("../assets/texts/en.toml"));
static DE: Tuning<Messages> = Tuning::new("assets/texts/de.toml", include_str!("../assets/texts/de.toml"));
static TEXTS: Languages = Languages::new(&[("en", &EN), ("de", &DE)]);
// In `settings`:
TEXTS.register(settings);
// In `struct State`:
pub language: String,
// In `new`, before `Ok(..)`:
let language = start.kept("language").unwrap_or_default();
// In `Ok(Self { .. })` of `new`:
language,
// In `enum Command`:
Language(String),
// In `impl Game for State`:
fn language(&self) -> &str {
    TEXTS.language(&self.language)
}
// In `step`, with the other commands:
Command::Language(new) => {
    self.language.clone_from(new);
    step.keep("language", new.clone());
}
// In place of `ui.heading(format!("{} of {} coins", self.taken, self.taken as usize + coins));`:
let language = self.language();
ui.heading(TEXTS.plural(language, "coins", self.taken));
if ui.id("language").button(TEXTS.text(language, "language")).clicked() {
    let other = if TEXTS.table(language) == "en" { "de" } else { "en" };
    send.push(Command::Language(other.into()));
}
```

An empty choice follows the computer's preferred languages. A regional name like `de-AT` can use `de`.
Use `TEXTS.table(language)` to see which table supplied the language. Keep the full language tag for numbers.
The first table is the fallback, including for missing keys. A key missing there too shows as `[key]`.
Lookup belongs in `ui` and `draw`. Keep translated words out of simulation, saves and commands. Give controls
stable IDs. Use an explicit choice for pictures in tests.

```sh
agentengine run "set language en; step 1; act coins/language click; step 2; expect language == de; ui coins; shot"
```

- `agentengine texts` lists missing and apparently unused keys. It sees literal keys in Rust and `$key` in
  cutscenes and dialogues. Check computed keys yourself. Edits to registered files reload during play.
- `TEXTS.format(language, "welcome", &[("name", "Sam")])` fills `{name}` in a message. Use
  `TEXTS.number(language, 12345)` for grouping and digits. `plural` accepts an integer or a `Decimal` such as
  `"1.00".parse::<Decimal>()` after checking the result. Visible decimal places can change the form.
  Supply `zero`, `one`, `two`, `few`, `many` as needed. Only `other` is required. For Arabic digits request
  `ar-u-nu-arab`. To find text that runs out of space, use
  `agentengine critic "set language qps-long; step 10"`. It starts a separate game. In the running one use
  `agentengine do "set language qps-long; step 1; ui; shot"`. The trial language doubles the fallback text.
- A cutscene can use `say = "$welcome"`. `Cutscene::draw` and `film` use the registered tables.
  For `speaker = "friend"` add `"speaker.friend" = "Anna"` in the table to change the displayed name.
  Keys in lines start with a letter or underscore and continue with letters, digits, underscores, dots or
  hyphens. Quote dotted keys in TOML. Write `$$hello` for a literal `$hello`.
  For the dialogue recipe write `ada: $welcome` and `> $leave [bye]`. On a clone for display only, translate
  `now.line.text` and each `now.choices[i].text` with `TEXTS.line(self.language(), &text)` and set
  `now.name = TEXTS.speaker(self.language(), &now.line.who, &now.name)` and
  `now.letters = f32::INFINITY` to show the whole translation. Pass the clone to dialogue UI and drawing.
  Keep choices and actions on the original. Use manual advance because the typewriter times the source key.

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
neither: name a `font` in it that has all its letters. Arabic and Hebrew labels, paragraphs, fields and layouts follow the language. For a mixed line, use one paragraph so the order can be resolved across the whole sentence.
