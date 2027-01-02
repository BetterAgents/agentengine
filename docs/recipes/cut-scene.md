# How do I write a cutscene with cameras, lines, movement and skip?

<!-- world: space -->
<!-- words: cutscene, cut scene, cinematic, Timeline, Unity Timeline, PlayableDirector, AnimationPlayer, Godot AnimationPlayer, Sequencer, Unreal Sequencer, Level Sequence, letterbox, camera cut, camera angle, close-up, framing, rule of thirds, focal length, lens, field of view, shot composition, CinemachineFramingTransposer, group composer, intro, blend camera, virtual camera, story scene, black bars, skip, film -->

Write a `Sequence` as a list of beats. Each starts after the previous one. Everything in a beat runs together.
Give each beat its own label. `seconds` is positive, rounded to the nearest tick (60 a second, at least one).

```toml
[entities.view-coin]
camera.lens = 50
rig = { kind = "orbit", target = "coin-2", frame = "wide", spin = 12 }

[entities.view-friend]
camera.lens = 35
rig = { kind = "behind", target = "friend", frame = { size = "full", thirds = "left" } }
```

```toml
# In `assets/intro.toml`:
[[beat]]
label = "coin"
seconds = 3
camera = "view-coin"
say = "Somewhere above lies a coin."

[[beat]]
label = "friend"
seconds = 4
camera = "view-friend"
blend = 1.5
moves.friend = [-5, 0, -4]
animations.friend = "walk"
looks.friend = [4, 0, -8]
speaker = "friend"
say = "I can see it!"
sound = "coin"
hook = "seen"
```

```rust
// At the top of `src/state.rs`:
static INTRO: Tuning<Sequence> = Tuning::new("assets/intro.toml", include_str!("../assets/intro.toml"));
// In `settings`:
settings.tables.push(&INTRO);
// In `struct State`:
pub intro: Cutscene,
// In `Ok(Self { .. })` of `new`:
intro: Cutscene::start(),
// In `enum Command`:
Skip,
// In `controls`:
if self.intro.active() {
    send.clear();
    send.extend(input.pressed("space").then_some(Command::Skip));
}
// In `step`, with the other commands:
Command::Skip => self.intro.skip(),
// In place of `let way = View::of(&self.world).along(walk);`:
if self.intro.active() {
    self.intro.play(&INTRO, &mut self.world, step, |_, _| false, |_| {});
    return;
}
let way = View::of(&self.world).along(walk);
// In place of `let coins = self.coins();`:
if self.intro.active() {
    return;
}
let coins = self.coins();
// In `impl Game for State`:
fn draw(&self, frame: &mut Frame) {
    self.intro.draw(frame);
}
```

```sh
agentengine run "step 90; expect intro/label == coin; until intro/label == friend; step 100; shot; step 139; expect intro/active == false"
agentengine run "step 20; press space; step 1; expect intro/active == false"
```

From the start, `agentengine film "step 7s"` shows the strip with times, labels and lines. Use `--frames 20` for
more beats (up to 48), `--at 1,181,390` for exact ticks. Jump with `agentengine run "step 4.5s; shot"` or
`agentengine run "until intro/label == friend; shot"`. Edits reload. Change a destination or line mid-beat.
A camera, sound or hook runs on entry only. Keep labels stable. New or renamed beats first play after a restart. Removing the active label reports a
fault. After this beat the first unfinished one runs. Replays and online peers need the same files.

- `moves` and `looks` take positions in the parent's coordinates. Slide straight to a mark, turn toward a point.
  Give each actor a transform. Move a fixed camera the same way. For a flying change between two rigs use
  `blend` in seconds, for a cut leave it out. `shot --frame friend --size close` suggests a lens and a position.
- `animations.friend = "walk"` starts a clip or graph state. `voice = "hello.wav"` needs the speaker's entity
  name. `music = "forest"`, `heat = 0.6` set the track and layers, `music = ""` stops it. `effect = "explosion"`
  at `at = [1, 0, 0]` plays once. `fade = 1` goes to black, `fade = 0` comes back. Put a hold beat after a fade.
- `wait = "read"` ends the beat early when the first closure says yes, e.g. `|name, _| name == "read" && read`
  with a flag from a command. It can also inspect the world. A timeout reports a fault and continues. A skip
  satisfies every wait. An early signal snaps movement to its endpoint. Use a separate wait beat to avoid that. The second closure gets each hook once in order, even on skip. Use it for lasting
  changes outside the world such as `|key| self.saw_coin |= key == "seen"`. For choices use the dialogue
  recipe and start the chosen sequence. For a scene trigger, put a component of your own at the door and set
  an idle `Cutscene::default()` to `Cutscene::start()` on entry.
- Playback borrows the whole world. It holds a copy in state and saves until it returns control, including on
  the last tick. Only the scripted positions and turns carry over. The original cameras, effects and animators
  return. Keep AI, physics, streaming and unrelated world edits out of this interval. Do not replace a running
  cutscene. Pause the game to pause playback. In a room let the host decide waits and skips and share the
  playhead with guests. Step sounds are local. A camera with `player` cuts just that view in split screen.
