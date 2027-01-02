# How do I translate lines and choices without changing the story?

<!-- world: space -->
<!-- words: localized dialogue, translated choices, story translation, dialogue i18n, localization, string keys -->

First `agentengine add system/dialogue character/mage`. Use the same tables as in `localised-texts` and a
key after the speaker or choice marker. Translate only the copy that is drawn. The story keeps its key, its
actions and the number of the choice. Use manual advance as the timing still follows the untranslated key.

```text
# In `assets/dialogues/ada.txt`:
== hello
ada: $hello
> $leave [bye]
```

```toml
# In `assets/texts/en.toml`:
"speaker.ada" = "Guard"
hello = "Welcome!"
leave = "Goodbye."
```

```toml
# In `assets/texts/de.toml`:
"speaker.ada" = "Wache"
hello = "Willkommen!"
leave = "Auf Wiedersehen."
```

```toml
[entities.ada]
prefab = "mage"
at = [1.6, 0, 2.6]
speaker = { name = "Ada", talk = "ada" }
```

```rust
// At the top of `src/state.rs`:
use crate::kit::dialogue::{self, Dialogue};
static EN: Tuning<Messages> = Tuning::new("assets/texts/en.toml", include_str!("../assets/texts/en.toml"));
static DE: Tuning<Messages> = Tuning::new("assets/texts/de.toml", include_str!("../assets/texts/de.toml"));
static TEXTS: Languages = Languages::new(&[("en", &EN), ("de", &DE)]);
// In `struct State`:
pub dialogue: Dialogue,
pub language: String,
// In `Ok(Self { .. })` of `new`:
dialogue: Dialogue::new(start), language: String::new(),
// In `enum Command`:
Talk(dialogue::Wish),
// In `settings`:
TEXTS.register(settings);
dialogue::keys(&mut settings.bindings);
// In `impl Game for State`:
fn language(&self) -> &str { TEXTS.language(&self.language) }
// In place of `send.extend(Gaze::read(&self.world, input).map(Command::Look));`:
send.extend(self.dialogue.read(&self.world, input).into_iter().map(Command::Talk));
if self.dialogue.holds() { return; }
send.extend(Gaze::read(&self.world, input).map(Command::Look));
// In `step`, with the other commands:
Command::Talk(wish) => self.dialogue.wish(wish),
// In `step`, after the physics:
let _ = self.dialogue.step(&mut self.world, step);
// In `ui`:
let mut shown = self.dialogue.clone();
if let Some(now) = &mut shown.now {
    let tr = |text: &mut String| *text = TEXTS.line(self.language(), text);
    now.name = TEXTS.speaker(self.language(), &now.line.who, &now.name);
    tr(&mut now.line.text);
    now.letters = f32::INFINITY;
    for choice in &mut now.choices {
        tr(&mut choice.text);
        if let Some(why) = &mut choice.locked { tr(why); }
    }
}
send.extend(shown.ui(&self.world, ui).into_iter().map(Command::Talk));
```

This example uses the dialogue box. For a custom history translate `said` in the same copy.

```sh
agentengine run "set language de; step 5; hold w; step 40; release w; step 5; press e; until dialogue/now/doing == asks --max 400; step 20; shot; act talk/choice-0 click; step 30; expect dialogue/now == null"
```
