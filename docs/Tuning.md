# Tuning by hand

This page is about how a game feels. How fast it runs is in [Faster.md](Faster.md).

Whether a jump feels right is something that a person says best. Press F1 in the window of a game, or call
`agentengine tune`: sliders appear over the game, which goes on. What is changed counts at once, and `Save` writes it to
the place where it comes from.

## For an agent that wants to know

Write the few values worth trying out into `dials.toml`, beside `Cargo.toml`. The person sees them first, and not three
hundred fields.

```toml
ask = "Run, jump over the first gap and dash. Does the hero feel light and still exact?"

[[dial]]
name = "Run speed"
path = "tune.toml/run"
min = 3
max = 12
unit = "m/s"
hint = "Watch whether you still stop where you want."
group = "The hero"

[[dial]]
name = "Reach of the lantern"
path = "hero.lantern/light/range"      # `hero` is a prefab here, so this counts for all that are made from it.
```

Then `agentengine tune`. It opens a window, and a game that ran without one goes on in it from the same situation. Tell
the person what to try out, and read afterwards what came of it:

```sh
agentengine tune --changes
saved: tune.toml/run 6.6 -> 7.4  tune.toml:4
not saved: hero/jumper/height 2.2 -> 2.8  assets/prefabs/hero.toml
```

`--json` gives the same as data, and `.x/tune/changes.json` has it after the game has ended. Other steps do what the
panel does: `tune PATH VALUE`, `tune --list PATH`, `tune --undo`, `tune --compare`, `tune --save`. `agentengine help
tune` tells about all of them. `set` changes a value too, but no file learns of it.

## Move a number from Rust

In a game made with `agentengine new --flat`, find `const PULL: f32 = 42.;` in `src/state.rs`.
Give its line, a name that says what changes, the exact Rust type and optionally its unit.

```sh
agentengine tune --lift src/state.rs:97 gravity:f32 --unit m/s²
agentengine run --no-gpu
agentengine tune lifted.toml/gravity 36
agentengine do "press space; step 60; state world/player"
```

The first command builds before and after the edit. It adds `mod lifted` to `src/main.rs`, registers a
`Tuning` in `Game::settings` in `src/state.rs` or `src/main.rs`, and writes `src/lifted.rs` and `lifted.toml`.
Here both uses of `PULL` become `crate::lifted::VALUES.gravity`. The unit is a comment, with no conversion.
Commit the changed source and both new files together.

- Use the command in the game folder, outside a script. With several programs, select the game with `--bin NAME`.
  Only that program is built. If another program imports the changed module, include `src/lifted.rs`
  as `mod lifted` in its crate root too.
- Count lines and columns from 1. For `speed * 1.5_f32 + 2.0`, give the column of `1` too,
  as in `--lift src/state.rs:110:17`.
  A leading minus belongs to the number. Repeat `--lift FILE:LINE[:COLUMN]` for equal numbers that should move together.
- Lift one literal at a time. Match its suffix or the type of its `const` or typed `let`. For unannotated
  numbers use Rust's defaults (`i32`, `f64`) or add the correct suffix first. Use finite floats or integers
  through 64 bits that fit a TOML integer. The command leaves the rest of an expression in Rust.
- A private constant in the file or a block must be a single number, with all uses plain reads in that file.
  Keep compile-time numbers in Rust. The command skips macros, patterns, types, statics and associated constants.
- Git saves a patch under `.x/tune`, even with other edits in progress. A failed build reverses the patch.
  Undo before formatting or editing the affected lines. Take the newest lift first, restore its original
  table line and use the printed Git command. Check the diff and run `agentengine check` for the tests too.

Run or restart once after lifting. After that, edit `lifted.toml` or use `tune` and `tune --save`.
Each read sees the change. Before a hot loop, read once into a local. A number copied in `new` counts
from the next game. Play another round with the game's own command to begin again, or try several
values with `sweep`. A normal build has the original values as a fallback and reads the file at runtime.
Unit tests and packaged builds include the saved numbers.

## For the person

| | |
| --- | --- |
| **Dials** | What `dials.toml` offers |
| **Entities** | Everything in the world, with a search. The round button chooses one with a click on the picture |
| **Files** | Tuning tables, effects, graphs, music, decals and the clips of images |
| **1 changed** | What was changed, where it goes, and who is meant if several get it from the same place |

- Point at a value to read what it does. This is the comment of the field in the code, or the one in the file.
- An orange mark is on what was changed, and the line on the slider is where it was. The arrow beside it brings the
  value back. `Before`, or F4, shows how all was, and once more how it is now.
- The keys go to the game while nobody writes into a field. F2 gives them to the panel, and the gamepad too: the arrows
  move and change, Escape gives them back. Both sticks pressed together open the panel without a keyboard.
- A game that holds the mouse gets it back with a click on the picture, and F2 frees it.
- The button with the two bars stops the game. The arrow puts the panel on the other side.
- What was not saved is still there the next time, behind `Bring back`.

## Where it goes

| The value comes from | `Save` writes |
| --- | --- |
| A scene or a prefab | Into that file, at that line. Comments, order and form stay |
| A prefab that several share | Nothing, until somebody has said whether all are meant or only this one |
| A `$name` of `values.toml` | The same question: the name, or only this place |
| A `Tuning`, an effect, a graph, music, a decal | Into that file |
| The code | Nothing. The panel names file and line, and how the line would read. `Copy` takes that along |

A value stays between `min` and `max` of its field, and the slider goes from one to the other. Without them it finds a
range around the present value, and goes further once it was let go at its end. So tell them in the code, with a
comment:

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Default, Reflect, Component)]
#[reflect(default)]
struct Jumper {
    /// How high it gets, in metres. The walls of the first level are 2 metres high.
    #[reflect(min = 0.5, max = 6.0)]
    height: f64,
    /// Seconds after an edge in which a jump still counts.
    #[reflect(min = 0.0, max = 0.4)]
    grace: f64,
}

fn settings(settings: &mut Settings) {
    settings.tune_key = "f6".into(); // "" for none at all. A game that uses F1 itself keeps it.
    settings.tune_exported = true;   // Also in a build for players, where it writes nothing.
}
```

## Recordings

The panel changes the state from outside, as `set` does, so no command says it. If somebody tunes during a recording,
`record stop` and `replay` name the tick from which on it proves nothing. Save first, and record then. A panel that is
open and changes nothing makes no difference to a recording.
