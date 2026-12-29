# Sound

A game sounds without files: `describe assets` lists the sounds of the engine, and a file of the same name in `assets`
takes the place of one. All that is below is off until a scene or a game asks for it. Nothing of it is in the state, and
no recording depends on it. `inspect` tells what is heard: from where, how loud, how muffled, in which room.

## In a scene file

```toml
[entities.sky]
room = { kind = "forest" }                         # The whole scene, as it has no size.
hearing = {}                                       # What is behind a wall is muffled.
music = { name = "forest", heat = 0.3 }            # assets/music/forest.toml, or a single file.

[entities.hall]
at = [20, 3, 0]
room = { size = [18, 6, 26], kind = "hall" }       # The smallest room counts where several are.

[entities.floor]
mesh.box.size = [18, 0.2, 26]
solid = {}
surface = "wood"                                   # Whoever has `sounds` walks here with `step-wood`.
```

| | |
| --- | --- |
| `room` | Whoever hears is in it, and a sound has the echo of the place where it is. From one to the next it goes smoothly, `edge` metres wide. Kinds: `small_room`, `hall`, `cave`, `cathedral`, `forest`, `street`, `metal_corridor`, `underwater`. A larger `size` sounds longer, `decay` says how long in seconds. `response` is the recording of a real place, see below |
| `hearing` | A few rays of the physics go from the ear to each sound that is near and loud enough. Behind something solid it is dull and quieter, beside a door less so. Where no `room` is, the distances to the walls tell how large the place is. `ear = "player"` is for a camera that is not where the player is. For all scenes of a game: `settings.hearing = Some(Hearing::default())` |
| `surface` | For steps, jumps, landings and hits: `step-wood`, `jump-wood`, `land-wood`, `thud-wood` if there is such a sound, or else the plain one. The engine has steps on wood, stone, metal, grass, sand, snow and water |
| `sound`, `sounds` | One that goes on, and those of steps, jumps, landings, hits and events of an animation |

**Several files for one name.** `bark` is `bark.ogg`, or `bark-1.ogg`, `bark-2.ogg` and so on. They take turns by
chance, none comes twice in a row, and the order is the same in each run.

## Hear a sound through a door

Set `hearing = { doors = true }` on the sky in the example above. Leave `walls` on. With a clear line
to the source you hear it directly. Behind a wall you can hear it from a doorway or a nearby gap.

For a doorway from the hall to the outside, leave a gap in the solid wall and mark it like this.

```toml
[entities.door]
at = [20, 0, 13]
opening = { size = [2, 2.5], rooms = ["hall"] }
```

Put the marker at the bottom centre of the gap. Local X spans the width and Y the height. Between two
rooms, name both in `rooms`. Leave out `rooms` to use the smallest room box 30 cm to each side.
Keep the marker still and slide a solid panel across it. Physics measures the part that stays clear.
Without physics, set `open = false` in `opening` when the door shuts.

In `inspect`, look for `via` on the sound. It gives the first four opening names along the way from the
listener, a single name for one opening, `"gap"` for an unmarked path around the nearest wall or `"mesh"`
for a longer one, as below. `way` is the distance travelled,
`detour` the extra distance in metres, and `loss` the reduction in dB at 500 Hz and 4 kHz.

A game with a `Navigation` needs no marks for its doorways. Where no gap is near, the sound takes the walking
path from the ear, if the physics leaves it free at the height of a head. A way with more than eight turns counts
as blocked: the sound comes dull through the wall, and `inspect` shows `muffled` instead of `via`. Mark a window or
a hatch, as nobody walks through it. A closed door stops the sound even if the mesh leads through it.

## Hear motion and distance

Set `hearing = { doppler = 1, late = true }` on the sky to use both effects. Each works on its own.

- With `doppler = 1` the note rises on approach and falls on departure. Turning the camera leaves it
  alone. Through a door, the directions at the two ends of the path determine the shift. Set
  `doppler = 0` on an individual `sound` to keep its original pitch. Music and sounds without a
  position keep their pitch.
- With `late = true`, sound travels at 343 metres a second, with a delay of at most ten seconds.
  Thunder a kilometre away arrives about 2.92 seconds after the flash, if its `range` reaches that far,
  as in the example below. The end of a loop travels too. Between 50 and 100 metres, a moving sound
  begins to come from an earlier position, with up to three seconds of history.
- Only a loop that begins while the game runs is late. One that already sounds is heard at once, for
  example after a load or when the listener comes into range.
- Up to 512 short sounds can be on their way. Of more, those that would arrive last are left out.
  A short sound that begins while there is no camera is not heard later either.
- The way takes real time, also while the game is held or in slow motion.
- A line of `step.say` takes its way too, while the mouth moves at once. If it is hushed, what was said before still
  arrives. One that has ended before its first word arrives is not heard.
- A guest of a network game hears neither effect. Each sound there keeps its pitch and begins at once.

```rust,no_run
# use agentengine_game::prelude::*;
# fn strike(step: &mut Step<()>, at: Vec3) {
let thunder = step.sound("thunder.ogg", at);
thunder.range = Some(3000.); // In metres. Without it nobody hears a sound from more than 40 metres.
# }
```

With or without these effects, a loop that lost its voice to others returns when there is room. A sound that
cannot be stopped because the mixer has too much to do is stopped with the next picture.

Use `step.cut(entity)` when you teleport a sound source, the listener or the camera. It forgets only the
speed of that one. A sound already on its way still arrives, also after a cut to another camera. Only
`step.cut_all()`, a load or another world ends it. In a flat scene, give the
physics a scale so the game knows how long a metre is. In `inspect`, `pitch` is the multiplier,
`speed` is the closing speed in metres per second and `late` is the delay in seconds. Try the
[passing car](recipes/passing-car.md) to compare the note on either side of the listener.

## The echo of a real place

Put a recording of the place into `assets/echo`, here `assets/echo/church.wav`, and name it in the room:

```toml
[entities.church]
room = { size = [18, 6, 26], response = "church" }
```

The recording is the answer of a church, a spring or a pipe to one short impulse, such as a clap, a balloon or a
deconvolved sweep. It is a WAV with one or two channels, 8 to 192 kHz, at most 16 MiB, and at most 6 seconds long from
the impulse on. All that comes before the impulse is cut. The impulse itself is left out too, because the game plays
the dry sound already. Only a radio or a small speaker, which has no echo later than 20 ms, keeps it. Cut the
tail yourself where it disappears in the noise, or the noise is heard in the echo.

`kind` and `decay` count for nothing in such a room, `level` does. A bare sweep and a sound that swells are refused, and
the fault says what to do. A WAV in `assets/echo` is no sound, so `step.sound("church", at)` cannot play it. An `.ogg` or
a `.qoa` there is a sound as anywhere else, and no echo.

`response_exact = false` plays a cheaper echo that is fitted to the recording. It also plays for the first moments and
while the computer is too busy. `inspect` tells under `echo` what is heard: `plays` is `"recording"`, `"fitted"` with
the reason in `because`, or `"nothing"` with the `problem`. `length` is how much of the recording is used, `seconds`
the time in which it falls by 60 dB. `pending` means that the mixer has not taken the room yet.

Free recordings, each with its licence: the
[BUT database](https://speech.fit.vut.cz/software/but-speech-fit-reverb-database) has offices, stairs and lecture halls
under CC BY 4.0. [OpenAIR](https://www.openair.hosted.york.ac.uk) has churches and caves, with a licence for each. For a
game that is sold, EchoThief needs a paid licence, and the MIT survey names none.

## Start partway through a sound

`from` is the number of seconds to skip in the recording. Past its end there is silence. To move a short sound
with an entity, set both `by` and `follows`. If the entity disappears, the rest plays at its last position.

```rust,no_run
# use agentengine_game::prelude::*;
# fn play(step: &mut Step<()>, bell: Entity, at: Vec3) {
let sound = step.sound("bell.wav", at);
sound.from = 0.15;
sound.by = Some(bell);
sound.follows = true;
# }
```

## Music in layers

`assets/music/forest.toml` lies beside its files. They have the same length and run on the same sample.

```toml
tempo = 96                    # Changes to another piece wait for the next bar.
beats = 4
fade = 1.5                    # Seconds in which a layer comes and goes.
duck = 0.5                    # How much it gives way to loud sounds and to speech.

[layers.calm]
file = "forest-calm.ogg"
[layers.drums]
file = "forest-drums.ogg"
heat = [0.3, 0.6]             # Begins at 0.3, and is all there from 0.6 on.

[stingers]
found = "found.ogg"
```

`describe music` has all keys. In code, for a game that decides about it in a step:

```rust,no_run
# use agentengine_game::prelude::*;
# fn step(step: &mut Step<()>, danger: f32, at: Vec3) {
step.music("forest");              // Each tick or once: the piece that plays goes on. `step.silence()` ends it.
step.heat(danger);                 // From 0 to 1. The layers fade.
step.stinger("found");             // On the next beat.
step.speech("greeting.ogg", at);   // Music with `duck` gives way.
# }
```

`step.speech` is a sound alone. `step.say(&mut self.world, who, "greeting")` also moves the mouth of the speaker with it,
goes on in the middle of a word after a load, and ends with `step.hush` or the next line, see the recipe
[speak](recipes/speak.md).

A `music` in the scene wins over `step.music`. Players have a volume for music, sounds and speech, see
[Player.md](Player.md).

## What it costs, and how it is tested

Nobody has to listen. The tests of `agentengine-audio` render blocks and measure: the decay time in three bands for each
kind of room, how much a wall takes from low, middle and high tones, that layers begin on the same sample, that a piece
begins on the bar, the largest step between two samples while something changes, and that the callback never asks for
memory. The tests of `agentengine-game` do the same with a level of real colliders.

On an Apple M5 Pro a block of 512 frames has 10.7 ms. With 64 voices, all behind walls and in two rooms, it takes 0.6 ms.
`hearing` costs up to 160 rays a picture (`rays`), and what is left over waits for the next one.

Many loud sounds at once do not crackle: what would be louder than a loudspeaker can be is turned down for a moment, all of
it together. Whatever stays below that comes out as it is.

## What it does not do

- Two rooms are heard at once, the one of the ear and one more. A third one fades in when one of them has faded out.
- A marked path crosses at most eight openings. With `doors` off, a sound stays in its original direction.
- A scene file cannot supply a custom audio filter.
