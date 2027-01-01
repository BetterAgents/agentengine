# Sound

A game sounds without files: `describe assets` lists the sounds of the engine, and a file of the same name in `assets`
takes the place of one. All that is below is off until a scene or a game asks for it. Nothing of it is in the state, and
no recording depends on it. `inspect` [tells what is heard](#why-is-it-quiet-dull-late-or-missing).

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

In a [split screen](recipes/split-screen.md) each sound comes once, as the nearest of the players hears it, through
walls too. There it takes no way around corners, and `doppler` and `late` rest.

## Hear a sound through a door

The first scene of a new game has `hearing = { doors = true }`. In an older game write it on the sky. Leave `walls` on.
With a clear line to the source you hear it directly. Behind a wall you can hear it from a doorway or a nearby gap. The
recipe [hear through a door](recipes/hear-through-a-door.md) has a whole scene with a door that shuts.

It sends at most 160 rays a picture (`rays`). With 64 loops and 30 doors that takes 0.05 ms, and 0.03 ms with `walls`
alone. `hearing` also gives a place without a `room` an echo that fits its size, unless `measure = false`. Take the line
out, and every sound is heard straight through the walls, without a ray.

For a doorway from the hall to the outside, leave a gap in the solid wall and mark it like this.

```toml
[entities.door]
at = [20, 0, 13]
opening = { size = [2, 2.5], rooms = ["hall"] }
```

Put the marker at the bottom centre of the gap. Local X spans the width and Y the height. Between two
rooms, name both in `rooms`. Leave out `rooms` to use the smallest room box 30 cm to each side.
In a streamed map a mark may come before the room of its place. It counts once the room is there.
Keep the marker still and slide a solid panel across it. Physics measures the part that stays clear.
Without physics, set `open = false` in `opening` when the door shuts.

In `inspect`, `via` names the door that the sound comes through.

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
speed of that one. A cut of the listener or its camera also ends the echo of what was heard before. A sound
already on its way still arrives, also after a cut to another camera. Only `step.cut_all()`, a load or
another world ends it. In a flat scene, give the
physics a scale so the game knows how long a metre is. Try the [passing car](recipes/passing-car.md) to compare the note
on either side of the listener.

## Why is it quiet, dull, late or missing?

Ask `agentengine inspect`, which changes nothing. It lists each sound under `sounds`, the loudest first and those that
nobody hears last. Of each kind it tells 40, and `more` says how many it leaves out:

```json
{"sound": "rain", "loud": 0.226, "db": {"distance": -7.1, "way": -5.8},
 "via": "door", "from": [0.03, 1.5, -2.91], "way": 6.23, "detour": 0.23, "open": 1, "loss": [5.85, 13.04],
 "by": "rain", "distance": 6.23, "side": "left", "range": 20, "goes_on": true}
```

| Question | Look at |
| --- | --- |
| Is it quiet? | `loud` is 1 as it was recorded. The parts of `db` add up to it, from -10 dB down in whole ones: its own `volume`, the `distance`, the `way` with all walls and doors on it, and the `settings` for how loud all, sounds and speech are. A part that is missing is 0. Music has `layers`, and `lowered` while players talk, instead of `db` |
| Is it dull? | `muffled` is the part of a wall that is between, from 0 to 1. On a way around it, `loss` has the dB at 500 Hz and at 4 kHz, and `open` how much of the narrowest door is clear |
| Is it missing? | `silent` has the reason: no such file, out of `range`, `volume` 0, `on` false, turned off in the settings, no layer of the music at this `heat`, or no voice is free. `pending` waits for a ray. Without a window it goes away after a step, when you ask again |
| Is it late? | `late` is the delay in seconds. `pitch` is the multiplier of `doppler`, and `speed` how many metres a second it comes closer |
| From where? | `from` is the place it seems to come from, `side` is `left`, `middle` or `right`, and `distance` is along the way. `way` is the length in metres, and `detour` how much longer than straight |
| Through what? | `via` has the first four openings from the listener on, `"gap"` for a way around the nearest wall without a mark, or `"mesh"` for one along the walking mesh |

What the list does not tell:

- That no voice is free is only known in a window with sound. Without one, more than 96 loops near the ear are the sign.
- A short sound and a spoken line leave the list after a second, also while they go on. So does an entity that is gone.
- A tick begins 24 short sounds at most, and those beyond are listed as if they played.
- With `late = true`, a far loop that is switched off is `silent` at once, though it is heard for some seconds more.

With `walls` and `doors` there is also `hearing`: the `rays` of the last picture, `of` how many it may send, and
`echo_rays` those of `echo = "scene"`. If `rays` is always at its limit, answers come some pictures later: give
`hearing.rays` more. `echo` has the rooms, as below.

In a window `inspect` reads with `doors` what the game has found, and sends no rays for it. Without a window it sends
those of one picture itself, and for `echo = "scene"` a whole pass at once, which `echo_rays` does not count. With
`doors` off it sends one ray for each sound in the open, and up to 70 for one behind something.

`agentengine shot --view top --overlay sound` draws the same: the way of each sound to the ear is green if it is
straight, yellow through a door or a gap, and red through a wall. At the sound stand its name, how loud it is in dB, and
its delay, or why it is silent. A roof hides nothing of it, as it lies over the picture. `--view plan` takes the
ceilings away. In the player's own view each way ends in the eye, so only the labels help there. With `range = 0` a
sound has a label and no way. What has no place, such as music and wind, is not drawn. What lies outside the picture is
not hinted at: `inspect` has all of them.

## Which echo to take

| Wish | Line | Cost | Follows doors and walls |
| --- | --- | --- | --- |
| A mood, or a weak computer | `room = { kind = "cave" }` | The least, and no rays | no |
| Right without work, also where walls break | `hearing = { echo = "scene" }` | Rays in each picture, and a filter for each room | yes |
| The same, but still and exact | `agentengine echo --bake hall`, then `room = { response = "hall" }` | Only the filter | no |
| One real place, a spring, a radio or a pipe | `room = { response = "church" }` with a recording | Only the filter | no |

## The echo of the scene itself

Write `echo = "scene"`, and every place sounds as it is built. No room has to be marked.

```toml
[entities.sky]
hearing = { echo = "scene" }
```

Rays go from the ear to the solid shapes of the physics and bounce. So a stone hall rings longer than a room with
carpets, a wall far away answers late, and a door that opens to the hall is heard within half a second, also at 20
pictures a second. The echo goes on while bodies move and the ear walks. What is smaller than a metre, characters,
sensors and what the ear is in, such as its own car, do not count.

`surface` says how much a wall swallows, on its entity or on one above it: `stone`, `metal`, `glass`, `wood`, `earth`,
`carpet`, `cloth`, `grass`, `snow` and `water`. As one of these count `rock`, `concrete`, `brick`, `marble`, `tile`,
`tiles` and `ice`, `steel` and `iron`, `sand` and `dirt`, `leaves` and `hay`. Any other is about plaster. For more, or
for other numbers, write `assets/acoustics/absorption.toml` with the part that is swallowed at 125, 500, 2000 and
8000 Hz:

```toml
curtain = [0.1, 0.5, 0.7, 0.7]
```

A `room` still counts: `level` makes its echo louder or quieter, and a `response` wins over the scene. `kind` and
`decay` play only until the first rays are back, a few pictures after the start or a jump, and `underwater` muffles as
ever. Rooms side by side share the one echo at the ear, so a tail goes on from one into the next. With `doors = true`
and an `opening` the next room is heard through its door, from there. `measure` counts for nothing here.

`inspect` tells under `echo` what is heard. `plays` is `"scene"`, `"fitted"` for a cheaper echo at the beginning or
while the computer is too busy, with the reason in `because`, `"measuring"`, or `"nothing"` where no shape is within
120 m. Under the open sky the ground still gives one reflection. `seconds` is the time in which it falls by 60 dB,
`decay` the same in the four bands, `length` how long the filter is, and `open` how much of the surroundings is sky.
The next room has its door in `via`.

## Ask how a place sounds, and bake it

You need no ears for it. `agentengine echo` starts the game without a window and measures from a point of the world
after one step, or after at least N with `--ticks N`. A map also gets the steps its cells need to arrive, at most 600.
A point in a cell that is not there is a fault. Another cell within 120 m that is not there, though rays reach it,
stands under `missing`, and then nothing is baked: start nearer, or give the map a larger `near`. In the example of the
engine, a closed stone chamber of 8 by 4 by 10 metres:

```sh
agentengine echo -p agentengine-game --example echo --at 0,1.5,3
```

```text
at 0,1.5,3
size    8 x 4 x 10 m along X, Y and Z, 0 % open
decay   4.06 s at 125 Hz, 3.2 s at 500 Hz, 2.55 s at 2000 Hz, 1.42 s at 8000 Hz, to fall by 60 dB
tail    from all around
rays    4102
hears   scene, 100 %: `hearing.echo` is "scene"
first echoes: 6, in dB against the sound from one metre away
     8.7 ms  -11.0 dB  below  slabs-1
    11.7 ms  -13.5 dB  +Z  ends-2
    14.6 ms  -15.5 dB  above  slabs-2
    23.3 ms  -19.5 dB  +X  sides-2
    23.3 ms  -19.5 dB  -X  sides-1
    46.6 ms  -25.6 dB  -Z  ends-1
```

`hears` is what a player at this point hears today, and why: `scene`, `network` for the kind of a room or a measured
one, `baked`, `recording`, `fitted` or `nothing`. A flat world is heard as in a picture of its camera, from X and Y.
Give a Z there too, such as `--at 4,2,0`. Is a place too long or too dull? Look which entities send the first echoes,
change their `surface`, and ask again. A half open place has its tail from one side, such as `+X, 60 % of it`.

`--bake NAME` traces with 25 times as many rays and writes the echo to `assets/echo/NAME.echo` in the folder of the
game. A room plays it from then on. It costs no more rays, and it does not change when doors and walls do:

```sh
agentengine echo -p agentengine-game --example echo --at 0,1.5,3 --bake stone-room
```

```toml
[entities.camera]
hearing = { echo = "kinds" }
room = { response = "stone-room" }
```

Ask with `--scene listen` in that example, and `hears` says `baked`. The same scene gives the same bytes. Bake again
after you have changed the place: that replaces the file, but never another echo of that name, such as `NAME.wav`.

The echo of a file and that of the scene fall as `decay` says around 125, 500, 2000 and 8000 Hz. Halfway between two of
them both are heard, and the slower one lasts. So if 8000 Hz falls in 0.8 s and 2000 Hz in 1.9 s, all from about 4000 Hz
up, taken together, takes a third longer than 0.8 s. Where low tones fall first, in 0.6 s beside 1 s at 500 Hz, they take
up to a quarter longer.

## The echo of a real place

The recipe [echo of a real place](recipes/echo-of-a-real-place.md) goes from a scene to a file and to a recording.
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

On an Apple M5 Pro a block of 512 frames has 10.7 ms. With 64 voices, all behind walls and in two rooms, it takes 0.3 ms.
`hearing` costs up to 160 rays a picture (`rays`), and what is left over waits for the next one. `echo = "scene"` costs
up to 288 more in a picture at 60 a second, however many bodies move, and up to 768 in a slower one. With 288 rays
it takes 0.04 ms in a room or a hall, 0.05 ms from inside a car and 0.07 ms among 2,000 large colliders. With 768 it
takes 0.1, 0.14 and 0.17 ms. All of it at once, with 64 loops, 30 doors, `late`, `doppler` and two players who speak,
takes 0.14 ms a picture, and the callback 3 % of its time, see [the report](benchmarks/2026-12-29-sound.md). Up to four
new filters a second for the ear and as many for the next room are made on another thread. Without it nothing of this
runs.

Many loud sounds at once do not crackle: what would be louder than a loudspeaker can be is turned down for a moment, all of
it together. Whatever stays below that comes out as it is.

## What it does not do

- Two rooms are heard at once, the one of the ear and one more. A third one fades in when one of them has faded out.
- A marked path crosses at most eight openings.
- `echo = "scene"` is the echo at the ear. A sound in another room brings the echo of that room only through a
  marked door.
- A scene file cannot supply a custom audio filter.
