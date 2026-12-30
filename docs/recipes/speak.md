# How does somebody speak a recorded line, with a mouth that moves?

<!-- world: space -->
<!-- words: lips, lip sync, viseme, voice, voice line, voice over, speech, speaking, talking, recording, phoneme, jaw, interrupt a line -->

`step.say` plays the recording from the speaker, the music makes room, and the mouth follows the keys of the file beside
it. A key is a second, a shape and, if you like, how strong it is. A graph says what moves the mouth of the figure: here
the head nods, because the mannequin has no jaw. With `[face.shapes]` the shapes of a real face move.

```toml
# In `assets/animations/speaker.toml`:
[face.bones]
jawOpen = { bone = "head", turn = [18, 0, 0] }
```

```toml
# In `assets/sounds/hurt.mouth.toml`:
keys = "0 PP, .05 aa, .15 oh .8, .28 sil"
```

```toml
[entities.guide]
at = [1.6, 0, 2.6]
animator = { model = "mannequin", graph = "speaker" }
```

```rust
// In `enum Command`:
Say,
Hush,
// In `settings`:
settings.bindings.action("say", ["g"]);
settings.bindings.action("hush", ["h"]);
// In `controls`:
if input.pressed("say") {
    send.push(Command::Say);
}
if input.pressed("hush") {
    send.push(Command::Hush);
}
// In `step`, with the other commands:
Command::Say => {
    if let Some(guide) = self.world.find("guide") {
        step.say(&mut self.world, guide, "hurt");
    }
}
Command::Hush => {
    if let Some(guide) = self.world.find("guide") {
        step.hush(&mut self.world, guide); // The next `say` of the same figure does this by itself.
    }
}
```

For your own line, put `hello.wav` into `assets/sounds`, run
`agentengine mouths assets/sounds/hello.wav --text "Hello, you."` and say `"hello"`. That writes `hello.mouth.toml`; take
its line `sound` out to keep what you change by hand. The log tells why a mouth stays still, and `agentengine check` when
a recording has changed since. In a talk of `system/dialogue`, `ada: [sound hello] Hello, you.` speaks it. A save in the
middle of a word goes on there, and a guest hears it with `plan.prefab::<Guide>("guide").speech()`.

```sh
agentengine run "step 5; press g; step 7; expect world/guide/face/says/line == hurt; shot; step 20; expect world/guide/face/says == null; press g; step 5; press h; step 2; expect world/guide/face/says == null"
```
