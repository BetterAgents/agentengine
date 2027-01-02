# Mods

A mod is a folder with files that go over those of a game: scenes, prefabs, tables, pictures, models, sounds, fonts and
the look of surfaces. It can move one object in a scene without a copy of the scene. It can also bring [code](#code)
that acts in the game, in a sandbox. The game decides what it accepts. Each player chooses which mods to use, and says
yes to the code of each one. Without that yes no code runs. In a room of a multiplayer game only the code of the
[host](#in-a-room) runs.

- [From a new game to a player](#from-a-new-game-to-a-player) is the whole way, step by step.
- [Which file wins](#which-file-wins) has the rules for files, and [Surfaces](#surfaces) those for the look of a
  surface.
- [Install and choose](#install-and-choose) says where mods lie, and what happens when one is broken.
- [Code](#code) is for mods that act in the game: what the game allows, what the player reads, and the limits.

## From a new game to a player

You need `agentengine`, the program in [crates/cli](../crates/cli/README.md), which says how to install it. Make a game
and go into its folder. If you have one already, go on with the next step there.

```sh
agentengine new hop --flat
cd hop
```

**1. Let the game take mods.** In `Cargo.toml` write `"mods"` into the `features` of `agentengine-game`. In
`src/state.rs` put these two lines into `Game::settings`.

```rust
# use agentengine_game::Settings;
# fn settings(settings: &mut Settings) {
settings.mods.files = true;
settings.mods.version = env!("CARGO_PKG_VERSION");
# }
```

**2. Give the player a page on which mods are switched on.** Without one nobody can. These three lines go into
`src/state.rs` of the new game.

| Where | The line |
| --- | --- |
| at the end of `enum Command` | `Mods(Vec<String>),` |
| in `step`, a line of `match command` | `Command::Mods(names) => step.choose_mods(names),` |
| in `ui`, below `ui.preferences(..)` in the menu | `mods(ui, send);` |

This function goes above the tests at the end of the file. `ui.mods()` lists what is installed, and
`step.choose_mods(names)` keeps a choice for the next start. The running game goes on as it is.

```rust
# use agentengine_game::prelude::*;
#
# #[derive(Clone, Reflect)]
# struct Sample {}
#
# #[derive(Clone, Reflect)]
# enum Command {
#     Mods(Vec<String>),
# }
#
# impl Game for Sample {
#     const NAME: &str = "sample";
#     type Command = Command;
#     fn settings(settings: &mut Settings) {
#         settings.mods.files = true;
#         settings.mods.version = env!("CARGO_PKG_VERSION");
#     }
#     fn new(_: &mut Start) -> Result<Self> {
#         Ok(Self {})
#     }
#     fn step(&mut self, step: &mut Step<Command>) {
#         for command in step.commands {
#             match command {
#                 Command::Mods(names) => step.choose_mods(names),
#             }
#         }
#     }
#     fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
#         ui.anchor(Anchor::Center).width(480).id("page").panel(|ui| mods(ui, send));
#     }
# }
#
/// A switch for each mod.
fn mods(ui: &mut Ui, send: &mut Vec<Command>) {
    let all = ui.mods();
    if !all.is_empty() {
        ui.label("Mods count from the next start on.");
    }
    for one in &all {
        let mut on = one.on;
        if ui.id(&one.name).toggle(&one.name, &mut on).changed() {
            // In their order: the last one has the highest priority.
            let others = all.iter().filter(|other| other.on && other.name != one.name);
            let mut names: Vec<_> = others.map(|other| other.name.clone()).collect();
            names.extend(on.then(|| one.name.clone()));
            send.push(Command::Mods(names));
        }
        // One that is broken or gone stays in the list, and says why.
        let about = one.manifest.as_ref().map_or("", |manifest| &manifest.about);
        let note = if one.fault.is_empty() { about } else { &one.fault };
        if !note.is_empty() {
            ui.label(note);
        }
    }
}
#
# fn main() -> Result<()> {
# let folder = std::env::temp_dir().join(format!("mods-page-{}", std::process::id()));
# std::fs::create_dir_all(folder.join("mods/glow"))?;
# std::fs::write(folder.join("mods/glow/mod.toml"), "name = 'glow'\nversion = '1.0.0'\ngame = 'sample'")?;
# let mut play = Play::<Sample>::in_folder(&folder, 1, None)?;
# play.click("page/glow")?.step(1);
# assert!(play.ui()?.contains("toggle \"glow\" = true"));
# std::fs::remove_dir_all(&folder)?;
# Ok(())
# }
```

**3. Begin a mod.** The name has letters, digits, `-` and `_`.

```sh
agentengine mod new glow
```

The first such command builds the game, which takes some minutes. If it says that it is not done yet, the build goes on:
`agentengine wait` waits for its end and prints the answer.

This makes the folder `mods/glow` beside `assets`. Its `mod.toml` says what it is: `game` is the name of the game, and
`needs` restricts which versions of the game can load the mod. Leave it out to accept any version. Write a sentence for
the player into `about`. The other file, `scenes/main.add.toml`, gives the first thing in the start scene that has a
color another one.

**4. Change something of your own.** The coins of the new game are in `assets/prefabs/coin.toml`. To make them larger,
write only this into the new file `mods/glow/prefabs/coin.add.toml`.

```toml
shape2.form.circle.radius = 0.5
```

A file in the mod has the path that it has below `assets` in the game. With the same name it replaces that file, and
with `.add` before the ending it changes only what it names. A new file needs somebody who names it, such as a scene.

In `scenes/main.add.toml` a name that the scene does not have makes a new entity, such as this one. `check` names the
new ones, so that you see a name with a mistake in it.

```toml
[entities.moon]
at = [3, 2]
shape2 = { form = { circle = { radius = 0.4 } }, fill = "#3fd0ff" }
```

The new game has no sound files, because the engine makes its sounds. `step.sound("coin", at)` plays `sounds/coin.wav`
if a mod brings that file.

**5. Check it.**

```sh
agentengine mod check glow
```

The game is built and plays 600 ticks without a window, once with the mod and once without it. You hear what each file
does, and each fault that comes with the mod, with the file, the line and what to do. After an edit, check again.

The exit code is 0 only if nothing is wrong and `check` has seen it: a file of the game is another one now, the game was
played to the end, and each scene and prefab of the mod was in it. Otherwise it says what it does not know. For a mod
with another scene, `agentengine mod check glow --scene cave` begins there.

Of a mod with [code](#code) it builds the code and runs it too.

**6. Look at it.** Start the game with `cargo run`, open the menu with Escape, switch `glow` on, quit and start again.
Now the figure has another color and the coins are large. While the game runs, edit a file of the mod: the game checks
all of its files together and shows the change. If something is wrong it says so and keeps what it had until the repair.

Without a window, these two commands do the same and take a picture. They need the file of a player, because a run
without one has no mods.

```sh
agentengine run --player .x/saves/player.profile.json "send menu true; step 1; act menu/glow click; step 1"
agentengine run --player .x/saves/player.profile.json "step 60; shot"
```

A game that `run` replaces or `quit` ends has its mods again at the next start, however short it was. If you end one by
force in its first second, the next start thinks that the mods have stopped it, and runs once without them. `run` says so
then, and the start after that has them again.

**7. Make the file for players.**

```sh
agentengine mod pack glow
```

It writes `.x/mods/glow.mod`, names all files in it, and says in which folder of this computer a player
of the game puts it. The table in [Install and choose](#install-and-choose) has that folder for each system. `pack`
refuses a file that cannot be read, and leaves the pack that was there. Only `check` tells whether the files fit the
game.

**8. Try it as a player.** Make the game for players. It lies in `dist` then.

```sh
cargo run -- --export dist
```

Make the folder that `mod pack` has named, if it is not there, and put `glow.mod` into it. Start the game in `dist`,
open the menu, switch `glow` on, quit and start it again. Give other players the file `glow.mod` and the name of that
folder.

`agentengine mod list` tells which mods are on in the game of `cargo run`, in which order, what their files do, where
two change the same, and whether the player has allowed their code. Only `check` and `test` run code of a mod.
`agentengine help mod` has all options.

**With only the installed game** somebody can make a mod too. Name its program, on a Mac the application. This starts
the program, so name only one that you trust. The mod is then in `mods` of the present folder.

```sh
agentengine mod new glow --program /Applications/Hop.app
agentengine mod pack glow --program /Applications/Hop.app
agentengine mod list --program /Applications/Hop.app
```

`mod new NAME --code` and `mod api` work the same way, and `pack` builds the code. `check` and `test` need the folder of
the game. Without it, install the pack, switch it on, and `list` tells what is wrong. Pack a mod with ASTC pictures in
the folder of the game: a program for players cannot make them.

## In a test

An isolated run takes its choices from the test and leaves the player's preferences alone. It needs the path of the game
folder. `agentengine_game::mods::pack` makes the file for players there.

```rust,no_run
use agentengine_game::mods::{Choice, Selection};
use agentengine_game::prelude::*;
use std::path::Path;

fn try_glow<G: Game>(root: &Path) -> Result<Play<G>> {
    let choice = Selection { active: vec![Choice::files("glow")] };
    let play = Play::<G>::with_mods(root, 42, Some("main"), &choice)?;
    assert_eq!(play.file_mods()[0].name, "glow");
    Ok(play)
}
```

## Install and choose

A mod lies in one of two places. Keep just one copy of a name across both, including the source folder.

- A `mods` folder beside the game's `assets` holds mods for everyone who uses that installation.
- A `mods` folder in the player's profile directory holds that player's mods.

A game for players reads packs only, files such as `glow.mod`, and no folder. The game of `cargo run` also reads
folders. `NAME` is `Game::NAME`, and `TITLE` is `settings.title`.

| | Beside `assets` | Of the player |
| --- | --- | --- |
| A window of `cargo run` | `mods` | `.x/saves/mods` |
| A game for players on Windows or Linux | `mods` beside the program | `%APPDATA%\NAME\mods`, `~/.local/share/NAME/mods` |
| An application for the Mac | `TITLE.app/Contents/Resources/mods` | `~/Library/Application Support/NAME/mods` |

A run without a window, a test and a playtest have no player, so they start without mods and forget such a choice at the
end. A run says so if mods are installed. Name them with `--with-mods A,B`, or give it the choices of a player with
`--player .x/saves/player.profile.json`.

If a mod that is switched on cannot be used at the start, the game starts without mods, shows the fault for ten seconds
and keeps it in the log. The choices stay as they are. It does the same once if the last start with mods did not last a
second, because the game stopped, hung or could not show its picture. A game that waits in a lobby or for its player has
lasted after ten seconds, but not before the code of its mods has run once. If mods with code are on, only time in which
the code runs counts for that second: alone or as the [host of a room](#in-a-room), and not as a guest. A game that still
runs has not failed. If it stops later, the message names the mods that are on and the file with the choice.
A mod that was broken at the start is not watched: start again after the repair.

### In a room

A room of a [multiplayer game](Multiplayer.md) has the mods that are on in the game of its host.

- Each guest needs the same mods with the same files, in the same order. Surface functions count too. Otherwise it does
  not join, and the room menu names each difference and the order to choose. No file is sent between the players.
- Use the same `.mod` pack on all computers. A folder can differ from its pack, because compressed pictures are cooked
  quickly for edits there.
- If the host has no mods with files, a guest plays without its own and is told so.
- Code runs on the computer of the host alone, with the yes of the host. A guest needs no yes and runs none, also if its
  player has allowed the same code. It reads whose code the host has allowed, also if that has stopped since.
- A mod with code alone needs nothing from a guest. The files of one that has both count as those of any other.
- A guest sees what the game [replicates](Multiplayer.md). A sound that a mod plays is heard at the host alone.
- What a mod adds is built at a guest from the prefab that the game names for its marker, also if the mod has a prefab of
  its own. Another shape or a joint of that one stays at the host, if the game does not replicate it.
- How many bodies are left for a mod is counted at the host. A guest gets the state after a whole tick, so it never sees
  what was too much and is undone.
- If an answer of a mod changes how something moves that a guest predicts, write the answer into the predicted component.
  Otherwise the guest moves by the value of the game and is corrected.
- Choose mods in a solo game before you open a room. An open room refuses each choice with a fault, also one that the
  command of a guest asks for.
- A program that opens a room itself takes the mods of its last game on the same thread. A dedicated host has none.

## Code

The code of a mod is a WebAssembly module. In each tick it sees the values that it may read, and asks for what shall
happen: a command, another value, a new entity, a sound. It can also answer questions of the game. It cannot reach files,
the network, the clock or other programs.

The game says what mods may do at most. All of it is off until then.

### From the game to a mod with code

This goes on with the game of [the first part](#from-a-new-game-to-a-player), after its steps 1 and 2. The mod lets the
figure jump higher with each coin that it has.

**1. Let the game run code.** Add these lines to `Game::settings`. They name all that a mod may read and do.

```rust
# use agentengine_game::Settings;
# fn settings(settings: &mut Settings) {
settings.mods.code = true;
settings.mods.reads = &["taken", "world/*/player/jump"];
settings.mods.does = &["write:world/*/player/jump", "tell"];
# }
```

**2. Let the player say yes.** Without that no code runs in a window or in the game for players. [The player says
yes](#the-player-says-yes) has three lines and a function for the page.

**3. Begin the mod.** Rust has to know what the code is built for. `agentengine doctor` says whether it does, and what
to type if not, such as `rustup target add wasm32-unknown-unknown`.

```sh
agentengine mod new spring --code
```

`mods/spring` is a crate now, with a test that passes. `src/api.rs` has a function for each thing that this game lets a
mod do, and `agentengine mod api` prints them all. Both say what needs [a right that names
it](#what-a-value-makes-the-engine-do), what needs `play` too, and what can bring bodies into play. The crate takes
`agentengine-mod` from the engine of the game.

**4. Write the code.** In `mod.toml` these two lines replace those with the same name.

```toml
reads = ["taken", "world/*/player/jump"]
does = ["write:world/*/player/jump", "tell"]
```

In `src/lib.rs` call `_game` just `game`, and put this below `self.ticks += 1;`.

```rust
# use agentengine_mod::{Acts, Game, Value};
# mod api {
#     use super::*;
#     pub fn taken(game: &Game) -> Option<u64> {
#         game.get("taken").and_then(Value::as_u64)
#     }
#     pub fn player_jump(game: &Game, entity: &str) -> Option<f64> {
#         game.get(&format!("world/{entity}/player/jump")).and_then(Value::as_f64)
#     }
#     pub fn set_player_jump(act: &mut Acts, entity: &str, value: f64) {
#         act.write(&format!("world/{entity}/player/jump"), value);
#     }
# }
# struct State;
# impl State {
# fn tick(&mut self, game: &Game, act: &mut Acts) {
let high = 4. + api::taken(game).unwrap_or(0) as f64;
if api::player_jump(game, "player").is_some_and(|now| now != high) {
    api::set_player_jump(act, "player", high);
}
# }
# }
# fn main() {}
```

After a change of `[code]` or of the game, `agentengine mod api spring` writes `src/api.rs` anew. It tells a name that
the game does not have, with the closest one, and a right that no mod gets, or none in this game. `check` and `pack` tell
the same.

**5. Try it.**

```sh
agentengine mod test spring
agentengine mod check spring "hold right; step 200"
```

`test` runs the tests of the crate, and then does what `check` does for 200 ticks. `check` builds the code, plays with
it and tells what it did, what it cost, and what of `[code]` it did not use. The words behind the name are a script, or a
file with one or with a recording. Without them nobody presses a key. In the middle it saves, loads that into a new
game, and compares the two: a value that the code forgot to keep makes a difference. The exit code is 0 only if the
code did something, without a fault, and does the same after a load.

A test with `Try` knows neither the game nor `mod.toml`, so it checks no right and no limit. A right that is missing shows
in `check`, once the code comes to that line.

Both run the code of folders in `mods` of the game that you make, because that is your own. They run no pack: that is
from somebody else, and nobody has said yes. `check`, `test` and `pack` also let cargo build the code, and a crate can
run anything on your computer while it is built. Do that only with a mod that you trust.

**6. Pack it.**

```sh
agentengine mod pack spring
```

This builds the code and packs it without its sources. A player puts the file where the first part says, switches the
mod on, reads what it wants and lets it run. It counts from the next start on.

### What a game can allow

This game has more of it: commands, prefabs, sounds and a question. A mod has at most what stands in its settings.

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Reflect, Component)]
struct Lamp {
    #[reflect(min = 0, max = 5)]
    power: f32,
}

#[derive(Clone, Reflect)]
struct House {
    world: World,
    life: f32,
}

#[derive(Clone, Reflect)]
enum Command {
    Hit(f32),
}

impl Game for House {
    const NAME: &str = "house";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.mods.files = true;
        settings.mods.code = true;
        settings.mods.reads = &["world/**", "life"];
        settings.mods.sends = &["Hit"];
        settings.mods.does = &["write:world/*/lamp/**", "spawn:*", "remove:*", "play", "tell"];
        settings.mods.answers = &[("damage", f32::describe)];
    }
    fn types(types: &mut Types) {
        types.add::<Lamp>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let hall = world.spawn("hall");
        world.insert(hall, Lamp { power: 1. });
        Ok(Self { world, life: 100. })
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for Command::Hit(by) in step.commands {
            // Without a mod that answers, `ask` returns what it got.
            self.life -= step.ask("damage", *by);
        }
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

# fn main() -> Result<()> {
# let folder = std::env::temp_dir().join(format!("mods-code-{}", std::process::id()));
# std::fs::create_dir_all(&folder)?;
let mut play = Play::<House>::in_folder(&folder, 1, None)?;
play.send(Command::Hit(2.)).step(1);
assert_eq!(play.game().life, 98.);
# std::fs::remove_dir_all(&folder)?;
# Ok(())
# }
```

Each question stands there with the type of its value. If `ask` gets another one, the log says so while you develop.

This is `src/lib.rs` of a mod for it, without the last two lines. They belong into a test: `Try` runs the mod without
the game.

```rust
use agentengine_mod::*;

#[derive(Default, Keep)]
struct Dim {
    ticks: u32,
}

impl Mod for Dim {
    fn tick(&mut self, game: &Game, act: &mut Acts) {
        self.ticks += 1;
        if self.ticks % 60 == 0 && game.f32("world/hall/lamp/power") > 0.5 {
            act.write("world/hall/lamp/power", 0.5);
        }
    }
    fn answer(&mut self, game: &Game, _question: &str, asked: Value) -> Value {
        json!(asked.as_f64().unwrap_or(0.) / game.setting::<f64>("strength"))
    }
}

export!(Dim);

let mut test = Try::new(Dim::default()).setting("strength", 2);
assert_eq!(test.answer("damage", json!(3.0)), json!(1.5));
```

`mods/dim/mod.toml` says what it wants.

```toml
name = "dim"
version = "1.0.0"
game = "house"

[settings]
strength = 2

[code]
file = "dim.wasm"
reads = ["world/*/lamp/power"]
does = ["write:world/*/lamp/power", "tell"]
answers = ["damage"]
every = 1
```

`cargo run -- --with-mods A,B` switches on these mods with their code for one run, also with `--window` or `--replay`.
Nobody is asked, nothing is kept, and a program for players refuses it. In a test `Choice::with_code("dim")` does the
same.

| In `[code]` | What it asks for |
| --- | --- |
| `reads` | Paths of the state, as `Play::get` has them, and `#bodies`, see [Limits](#limits) |
| `sends` | Commands of the game, by their names |
| `does` | `write:PATH`, `spawn:PREFAB`, `remove:ENTITY`, `play` for sounds and `tell` for the log |
| `answers` | Questions of `Step::ask` |
| `every` | It is called every so many ticks, and else only for an answer |

`*` stands for any characters between two `/`. `**` as the last part stands for what is before it and all below. So
`spawn:*` is for the prefabs that lie in no folder, `spawn:village/*` for those in one, and `spawn:**` for all. A mod
that names something unknown or something that the game does not allow does not run, and the message says what is meant.
A right has only letters, digits and `-_.*#:/`, so write `old*lamp` for `old lamp`.
No mod may write to a part outside the world of the game that can have a whole world in it: name the parts beside that
world. If the game has so much beside its world that the engine does not find the world, no code runs, and the log says so.
Its files work all the same. If the world is not there at the start, the paths into it are checked when it first is.

A mod sees and writes nothing that a save leaves out: a `transient` field is no right, and a whole value comes without it.
An entity has one name here: `#2` finds only one that has no other name. `get` goes
down into a value, so `world/*/lamp` is enough for `world/hall/lamp/power`. It gives `None` for what is not there. If no
right stands for the path, the log says so once. `log(..)` writes there too, for whoever develops the mod.
Some parts are only made to be shown, and nobody can name them alone: the rows of a tile map, the cells of a navigation
grid, the shapes of a mesh. Read or write the whole value. One cell of a tile map can be written, as in `cells/3,4`.

All mods see the state as it was before the tick. Then their requests happen, one mod after the other in the order of the
player, and then the step of the game with the commands of the player before those of the mods. An answer goes from mod to
mod, and each gets what the one before has made of it. What does not fit the type or its limits is left out and told.

What a mod adds has the name of the mod in front: `act.spawn("firefly", "fly", ..)` of `dim` makes `dim:fly`, and
`remove:dim:*` is the right to remove it again. So it never takes a name that the game looks for. The parts of a prefab
come behind a point, as in `dim:fly.wing`. Without a name, `act.spawn("firefly", "", ..)`, it has only a number, and a
right for `dim:*` is not for it. So give a name to a prefab with a component that needs a right of its own. A thing can be
written in the tick in which it is spawned, after the spawn.

A value is written as in a save. A command is its name in small letters with its fields in it, or only the name if it has
none. So is a value with several forms. An entity is its name.

```rust
# use agentengine_mod::*;
# fn tick(act: &mut Acts) {
act.send(json!({"hurt": {"who": "blob-1", "by": 2}}));
act.write("world/dim:guest/walker/goal", json!({"point": [4, 0, -2]}));
act.write("world/dim:guest/walker/goal", json!({"entity": "player"}));
# }
```

**What there is to name.** `agentengine describe` in the folder of the game lists the components, and
`agentengine describe emitter` the fields of one. What the game allows stands only in its `Game::settings`. A game that
others make mods for should list it for them, with its commands and questions.

**What tells of a mistake.** `agentengine mod check` plays the game with the mod and tells each act that is refused, once the
code comes to it. `Try` runs a mod in a test, but knows no rights and no limits.

**What needs no code.** What the file of a scene adds needs no right and counts for no limit. If a village only has to stand
there, put its houses, its pond and its hollow in the ground into `scenes/main.add.toml`, and let the code do only what moves.

**When a mod goes.** No code runs when a mod is switched off, not even to tidy up. What it has changed stays as it is in
the save: a dark sky stays dark. So change little that lasts, or let the game do it because of an answer. Then it ends
with the mod.

While the game runs, a folder is watched: build the mod again, and the new code goes on with what the old one has kept.
If the new code cannot start, the old one goes on.

### What a value makes the engine do

A right is for a path, but the engine does more with some values than to keep them. So a `*` in `write:world/*/*/**` stands
only for what stays with its entity, such as `transform`, `body`, `light`, `material` or `sprite`, and for the components of
your game. The others need more:

| Component or resource | What a mod needs |
| --- | --- |
| `camera`, `camera2`, `rig`, `hidden`, `opening`, `spans`, `build` | A right that names it, such as `write:world/*/camera/**` |
| `sky`, `ambient2`, `air`, `probes`, `movable`, `mirror_room`, `wind`, `post_process` | The same: it changes the whole scene or picture |
| `terrain`, `terrain_look`, `terrain_tile`, `stamp`, `clearing`, `water`, `water_flow` | The same: others stand on it and swim in it |
| `obstacle`, `area`, `link`, `ladder`, `climbable`, and in the state the `links` and `areas` of a mesh and a navigation `Grid` | The same: others walk there |
| `parent`, `group`, and `gravity`, `unit` and `iterations` of the physics | The same: it moves others |
| `music`, `hearing` | The same, and `play` |
| `sound`, `sounds`, `room` | The right for its path, and `play` |
| `blocks`, `freeze`, `doll`, `limb`, `played`, `planted`, `origin`, `anchor`, `stays`, `spoken_line`, `net_owner` | No mod writes it. Give a command for it |
| `fired`, `open`, `down` and `moved` of `animator`, `body/group`, `emitter/remove_at`, a `scatter` with `prefabs` | The same |
| `life`, `fade` and `since` of a `decal` | The same: at its end it takes the whole entity away. Remove it with an act |
| What the engine remembers in a `trail`, a `flash` and a `sprite_animation`, such as `time` | The same. Write `null` to the component and then a new one, and it begins anew |
| `sprite_animation/speed` and `body/iterations` | At most 8 |
| A body that moves and is hollow: with `mesh`, `heights`, `line` or a `model` without `hull` | No mod makes or moves one. Give it a `hull` or a `compound` |
| `Random`, and the rest of the physics and of the navigation | The same |

Both the game and the mod have to name what needs a name. The page of the player then has a sentence for it, such as "It can
take over the picture". The same right is needed to move what has one of these where its place counts: a camera, water, a
way, wind, probes or a piece of ground, and ground and water also when they hang on what is moved. A value that names an
entity, such as `parent`, `joint/to` or `walker/goal`, takes only one that the mod has made, or may read or write. What a
joint pulls it has to have made or be allowed to write.

A prefab that a mod brings goes through the same table. What a `*` stands for needs no right in it. What needs a name
and the components of your game need the right to write them, such as `write:world/village:*/water/**` for a pond. What a
prefab of the game has is the choice of the game. No name in a prefab of a mod may have a `#`.

An act that is not right is taken back whole, and so is one after which no save could be loaded, such as a number that
the `check` of a component refuses.

The engine does not know what your game does with its own components. Ask of each one that you name in `does`, and of each `*`:
does the game make, remove, play, send or load something because of this value? If so, give a command or a question instead.

Some rights have a price that no table shows:

- A camera that hangs on something else goes along with it, so whoever moves the player moves the view.
- `sprite`, `text2`, `material` and `look` can cover the picture or make a thing invisible.
- `clip`, `state` and `graph` of an animation let it play, and its events reach the game.
- `surface` says how a step sounds, and `water` how high something swims.
- Lights with shadows, particles, grass, probes and mirrors are work for the graphics card, and nobody counts it.
- The game makes ready at the start what the mods that are on may bring into the picture or take out of it, so it loads
  for longer. A sky can be any, so the picture can stop for a moment when a mod changes to a new one.
- A scene has room for 64 boxes that stop light from probes. A mod that may write `blocks_light` can use them all up, and
  then those of the game that find no room stop no light. It is told in the log.
- A thing without a body that moves in a hall with probes or mirrors makes their light new in each tick.
- Whoever may read `Random` knows the chance of the game before it falls.

### What a mod cannot do alone

A mod sees no key, and nothing that it says reaches the player: `tell` writes into the log. It cannot stop the world for a
moment, and it can shake the picture only with the right for the whole `rig`. An emitter in a prefab has `since = 0`, so
an effect that plays once is long over when a mod spawns it. The mod has to write the present tick into `emitter/since`,
and only the game can show it that tick.

A game that wants new tools and weapons from mods gives them a key, its tick, and commands with limits:

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Reflect, Component)]
struct Life {
    #[reflect(min = 0, max = 100)]
    now: f32,
}

#[derive(Clone, Reflect)]
struct Arena {
    world: World,
    physics: Physics,
    /// How often the player has pressed the key for tools. The game itself does nothing with it.
    tool: u32,
    /// Where the player looks, one metre long.
    aim: Vec3,
    /// The present tick, for `emitter/since`.
    ticks: u64,
}

#[derive(Clone, Reflect)]
enum Command {
    Tool,
    Hurt { who: String, by: f32 },
    /// In metres per second.
    Push { who: String, by: Vec3 },
}

impl Game for Arena {
    const NAME: &str = "arena";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.bindings.action("tool", ["mouse left", "pad right trigger"]);
        settings.mods.files = true;
        settings.mods.code = true;
        settings.mods.reads =
            &["tool", "aim", "ticks", "world/*/transform/**", "world/*/body/velocity", "world/*/life/**"];
        // `Tool` is for the player alone.
        settings.mods.sends = &["Hurt", "Push"];
        // What a mod has made has a `:` in its name. With that it may do what it likes.
        settings.mods.does = &["spawn:**", "remove:*:*", "write:world/*:*/*/**", "play"];
    }
    fn types(types: &mut Types) {
        types.add::<Life>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        let blob = world.spawn("blob");
        world.insert(blob, Life { now: 30. });
        Ok(Self { world, physics: Physics::new(), tool: 0, aim: Vec3::FORWARD, ticks: 0 })
    }
    fn controls(&self, input: &Controls, send: &mut Vec<Command>) {
        if input.pressed("tool") {
            send.push(Command::Tool);
        }
    }
    fn step(&mut self, step: &mut Step<Command>) {
        self.ticks = step.tick.0;
        self.aim = View::of(&self.world).ahead();
        for command in step.commands {
            match command {
                Command::Tool => self.tool = self.tool.wrapping_add(1),
                Command::Hurt { who, by } => {
                    if let Some(who) = self.world.find(who)
                        && let Some(life) = self.world.get_mut::<Life>(who)
                    {
                        life.now = (life.now - by.clamp(0., 50.)).max(0.);
                    }
                }
                Command::Push { who, by } => {
                    if let Some(who) = self.world.find(who)
                        && let Some(character) = self.world.get_mut::<Character>(who)
                    {
                        character.velocity = by.limit_length(12.);
                    }
                }
            }
        }
        step.physics(&mut self.world, &mut self.physics);
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
}

# fn main() -> Result<()> {
# let folder = std::env::temp_dir().join(format!("mods-tool-{}", std::process::id()));
# std::fs::create_dir_all(&folder)?;
let mut play = Play::<Arena>::in_folder(&folder, 1, None)?;
play.send(Command::Hurt { who: "blob".into(), by: 10. }).step(1);
assert_eq!(play.get("world/blob/life/now")?, 20.);
# std::fs::remove_dir_all(&folder)?;
# Ok(())
# }
```

A mod keeps the last `tool` that it has seen, and acts when there is another one. Its first tick only remembers it. With
`Hurt` and `Push` the game says how much is too much. To write `character/velocity` would work too, but counts 24 bodies
for each figure.

### The player says yes

`ui.mods()` has for each mod what its code `wants`, in sentences that say what it can read and change. Show all of them
before a button, with the author as the mod names them, because nobody has checked that name. Each right that changes
something is in there, so the list can be long, and the page has to scroll. Of what a mod only reads it names eight and
says how many more there are. For a right to change or remove only what the mod itself makes, such as
`write:world/dim:*/light/**`, it says "its own things". Of the files of a mod no sentence tells. The button sends the
`digest` to `step.allow_mod_code`. The code runs from the next start on.
In the new game these lines go into `src/state.rs`, beside those of [the page for the mods](#from-a-new-game-to-a-player).

| Where | The line |
| --- | --- |
| at the end of `enum Command` | `Allow { name: String, digest: String },` |
| in `step`, a line of `match command` | `Command::Allow { name, digest } => step.allow_mod_code(name, digest),` |
| in `ui`, below `mods(ui, send);` | `allow(ui, send);` |

```rust
# use agentengine_game::prelude::*;
#
# enum Command {
#     Allow { name: String, digest: String },
# }
#
/// What the code of each mod wants, and a switch that lets it run.
fn allow(ui: &mut Ui, send: &mut Vec<Command>) {
    ui.max_height(240).scroll(|ui| {
        for one in ui.mods().into_iter().filter(|one| !one.wants.is_empty()) {
            for line in &one.wants {
                ui.label(line);
            }
            let (mut allowed, label) = (one.allowed, format!("Let the code of {} run", one.name));
            if ui.id(format!("{} code", one.name)).toggle(label, &mut allowed).changed() {
                // Without a digest the player takes the yes back.
                let digest = if allowed { one.digest } else { String::new() };
                send.push(Command::Allow { name: one.name, digest });
            }
        }
    });
}
#
# fn step(step: &mut Step<Command>) {
#     for command in step.commands {
#         match command {
#             Command::Allow { name, digest } => step.allow_mod_code(name, digest),
#         }
#     }
# }
```

The yes is for just this code with just these rights. After an update that changes one of them the files go on to work and
the code waits, until the player has seen the new sentences. They mark what is new. A yes for a folder in a development
build is for all that is built there.

Keep the commands of this page out of `settings.mods.sends`. A mod that sends one would press the button for the player.
As a second lock, `allow_mod_code` and `choose_mods` do nothing in a tick in which a mod has sent a command, but for
switching a mod off or taking a yes back. Another order of the mods is not less, because it says which of two wins.

### Limits

A game runs the code of at most 16 mods. All of them together have a fixed total for what their code does and for what
the engine reads, copies and makes for them. Each has the same part of it: the total divided by the number of mods with
code that are on. So what one may do gets smaller with more mods, and never depends on what the others do. A mod that is
broken takes one of the 16 places too. This is counted and not timed, so every computer decides the same. What the engine
does later with a value is not counted, as said below.

| In a tick | All together | Each of 4 | Each of 16 |
| --- | --- | --- | --- |
| Fuel, which is what a mod computes | 8 million | 2 million | 500,000 |
| Memory, always | 8 MB | 2 MB | 1.5 MB |
| Parts of the state that it looks at | 8,192 | 2,048 | 512 |
| Bytes that it reads, and as many that it says | 1 MB | 256 KB | 64 KB |
| Things that it asks for | 256 | 64 | 16 |
| Parts of the state that change or are made | 4,096 | 1,024 | 256 |
| Parts that it adds to the state and that stay, see below | 4 million | 1 million | 250,000 |
| Entities that it adds and removes | 256 | 64 | 16 |
| Bodies that it has in play, always, see below | 192 | 120 | 102 |
| Questions that it answers | 1,024 | 256 | 64 |
| Values and keys in what it says and keeps | 16,384 | 4,096 | 1,024 |
| What it does and answers, in a recording for 64 ticks | 2 MB | 512 KB | 128 KB |

What it means for a mod in Rust:

- To be told of a path costs fuel, and one that is the same as in the last tick costs nothing. A new path costs about 30,000 with a
  number and 50,000 with a position, and one that has changed 40,000 and 60,000. If only numbers have changed, and at
  least a quarter of all that it reads, it is 7,700 for each. A tick or an answer costs between 65,000 and 90,000 beside that.
  `dim` alone answers about 100 questions in a tick. A load from the memory costs 50, as it can take a hundred times as
  long as a sum.
- All mods with code that are on share the 8 million evenly, whatever they do. So write a mod for a third or a quarter of
  it: with 2 million it can follow about 30 positions that change in each tick.
- To put a path together costs much more than to look it up. Build it once and keep it:
  `const HOOK: &str = "world/grapple:hook/transform/position";`, or a `String` in a field with `#[keep(skip)]`. A
  position is a list, so one `game.get(HOOK)` has all three numbers.
- After a load a mod is told of everything at once. For that first tick it has as much more fuel as it takes to read it, and
  after a failure too, but then at most 16 million, which is enough for about 250 positions. Nothing of it stays for the next tick.
  `check` leaves it out of the fuel that it tells.
- Each name that a path goes past is a part. `world/*/lamp/power` looks at each entity, so it costs more in a larger
  world, also if another mod has made it larger. Name what you read: `world/*/*` looks at everything.
- A part is one value, or 64 bytes of a text or a tile map. What a short text stands for counts as if it were written out:
  `1000*7` in the rows of a map, or `"0-100"` for frames. One without room makes nothing. What was made counts, also if
  the rest of the value has a mistake and nothing is written.
- To write a value costs as much as a copy of its component. For one cell of a tile map that is one part for each four
  squares of 32 by 32 cells, so fill a large map with some cells in each tick.
- What a mod adds to the state takes from its store until it is gone, whoever removes it or makes it shorter: an entity
  64 parts and its components, a longer text or list the difference. What others do is seen some ticks later. 16 parts
  come back in each tick for all mods together. With an empty store a mod adds nothing more. That is no mistake, and what
  makes nothing larger goes on. If it owes more than 8,192 parts, it can only remove and write empty values or numbers.
- A body is in play for a mod once the mod has made it, or has written any part of its `parent`, `transform`, `body`,
  `collider`, `solid`, `character`, `joint`, `walker`, `animator`, `attached`, `turns`, `on_ground`, `spans`, `build`, `mesh`,
  `scatter`, `terrain`, `terrain_tile`, `rig`, or of what a flat world has for these, with `shape2` and `tilemap`. So one of
  the game counts too. It counts for as long as it is there: a mod that moves another one in each tick gets no more of
  them. What can touch nothing counts for none. Each collider counts, also one
  without a body, each part of a compound, 24 for somebody who walks, and the limbs of a figure that can fall. A `box`,
  `ball` or `capsule` costs 1, and a `hull` as many as its points can be halved, where each time above 32 points
  counts two: 3 with 8 points, 5 with 32, 7 with 64, 11 with 200.
  A `model` with `hull = true` costs the same, with the points of its file, and so does a hull in the plane. Whoever moves a parent moves all below it, and
  a joint moves what it holds. Over the limit an act is left out and told, and
  that is no mistake. A game with little else in a tick can set `settings.mods.bodies` higher.
- A mod can also move bodies of the game into one place. So a game that allows `code` has `physics.crowd_limit` at 24 in
  each step, with and without a mod: in a crowd, bodies pass through each other until they are apart, and extra
  `iterations` have a limit. `physics.problems()` tells of a crowd, and `physics/counts/crowded` how many are in it. A pane
  that breaks into 300 slices falls apart a little differently. A game can set a lower number itself, and with
  `settings.mods.crowd_limit` also a higher one, or 0 for none. Without it 500 bodies in one place take 0.1 s in each
  tick, and 2,000 over a minute and 10 GB. A game that calls `physics.step(&mut world)` itself sets it itself.
- The code hears nothing of an act that was left out. With `#bodies` in `reads`, which no game has to allow,
  `game.f32("#bodies")` is how many bodies the mod may still bring into play. Look at it before you build something large, or
  half of it will stand there: `if game.f32("#bodies") >= 35. { .. }`.
- All bodies of mods together may lie over 4,096 cells of fine ground: of a solid `terrain`, of a collider with
  `heights`, of a solid `tilemap` in the plane, or of triangles, where two are one cell. Triangles are those of a hollow
  collider, a solid model or a solid `scatter`. One counts for all cells below the largest box that it fills when it
  turns, and for more the faster it is. On cells of 1 m that is one of 44 m, or two of 31 m. Of heights and tiles 16 are
  free for each. On triangles a body of up to 2 m is free, however fine they are. One that is `fixed` counts for none. A
  field that a mod brings or moves counts as one body for each 16 cells, and triangles as one for each 64. So does a `line`
  in the plane for each 32 parts, and a tile map if its tiles are smaller than half a metre.
- The bodies of all mods together may lie in 4,096 triangles of a `mesh`, or of a `model` without `hull`. The box around a
  body counts, where it is. A triangle that goes through it counts one, and one in its outermost tenth a quarter. So a box
  may lie on a fine floor or stand beside a fine statue, but only two may be in one with 2,048 triangles. For somebody
  who walks each triangle counts 24 times. Whoever makes or moves such a shape needs the same room for all that moves in
  it, also for bodies of the game. Over the limit the act is left out and told, and that is no mistake.
- What falls, rolls or is thrown into such a shape does so without an act, and nobody refuses it. That has a price. As
  long as they are pushed together there, 24 boxes in a ball of 1 m with 512 triangles take 11 ms in each tick, and 96
  take 46 ms. With 2,048 triangles it is 55 and 210 ms, and 6 who walk take 190 ms. In the plane nobody counts what bodies lie
  in, also when a mod puts them there: in a `mesh` or `line` of 1 m, 96 boxes take 16 ms with 512 parts and 83 ms with 2,048. So give small solid things of the game
  simple colliders: `hull = true` for a `model`, a box, or a `compound` of some.
- Nobody counts fixed colliders of the game either. Where it has many in one place, 192 boxes that a mod puts there take
  6 ms with 50 of them, 12 ms with 100 and 23 ms with 200. A level that lies half a metre apart takes about half of that.
- A mod that gives hulls new points in each tick soon ends at what a recording holds.
- For all that grows because of mods, in a `scatter` or `grass`, the engine may look for a place in 1,048,576 squares. A
  scatter has one square for each thing that would stand on all of its ground, of 100 / `density` square metres, and at
  most about 200,000 things. But a long and narrow `area` has many squares with few things. A meadow counts for at most 65,536. Here too one of the game counts once a mod has written or moved it.
- The number of bodies is the one limit in which a mod can have what the others leave. Only half of it is shared evenly: 96 are always there
  for one mod, 24 for each of 4 and 6 for each of 16. The 120 and 102 above are there only while the others use nothing.
  A mod that is off counts with what it has left behind.
- A mod hangs entities at most 64 below each other. A new parent costs one part for each entity that moves with it, and
  some for those beside it.
- A list of rights with more than 512 bytes makes each thing that the mod asks for count for one more with each 512
  bytes. A right has at most 16 keys, and two `/` have at most four `*` between them. The name of
  a command has at most 512 bytes. A mod keeps at most 64 KiB.

What happens when the share is over:

| Over | What is left out | What still happens | The log |
| --- | --- | --- | --- |
| Reads | The whole tick, and its answers | It is a failed tick | What it reads too much of |
| Fuel, or too much said, in `tick` | All that this tick asked for, and its answers | It is a failed tick | The limit |
| Questions, or fuel for one more | The later answers: the value of before stands | The earlier answers and all acts | Once |
| Fuel, or too much said, in an answer | This answer and the later ones | The acts and earlier answers. It is a failed tick | The limit |
| Things that it asks for | Those after the last that fits | The first ones | How many it may have |
| Bodies in play | This act | All other acts. It is no failure | The limit, and what counts |
| Parts that change, entities | This act, and after 8 such acts all others | The other acts. With 8 it is a failed tick | The act |
| What a recording holds | Everything until the next 64 ticks | The acts before it | That it rests |

- Mods that all stay just below every limit cost at most about 5 ms in a tick on a fast computer (an M5 Pro), for as long
  as they like. On one with half the speed that is about twice as long, as an estimate. Other
  programs that keep the memory busy can make it three times as long. An ordinary mod that reads a hundred values takes
  less than 0.1 ms.
- Fuel and the other counts stay the rule and are the same everywhere. Below them is a net, the only thing that depends on the
  computer: if all mods together are above 12 ms in a tick, by one second in all, the slowest one goes off until the player
  loads or starts again. The page has it in `fault`. That happens only in a build for players, in the window. Elsewhere
  the log only tells it, and a recording plays the same. A mod that stays below 12 ms divided by the number of mods never
  goes off for that. One above it on a slow computer can, although it keeps all limits. One that stalls the game now and
  then stays on, because that could be the computer. The net sees only what the mods and their acts take. It does not see
  what the engine does later because of them, such as drawing what they have added.
- Nobody counts what the engine does later with what a mod has written or added: to draw it, to move its bodies, to save
  it. Some rights give much such work with one number: to write `terrain`, `stamp` or `clearing`, a `scatter` in each
  tick, one cell of a large solid `tilemap`, particles, a navigation grid or the links of a mesh. Give them only if the game
  needs it.
- With the feature `mods-fast` the fuel ends at another place. Whoever compares two runs that both run mods needs the same
  build for both. A recording is the same everywhere.
- A load forgets the memory of a mod but for what it keeps, how many of its ticks have failed, and how much it has written
  into the recording. So a mod that was off begins anew. With new memory the same work can take a little more or less
  fuel, so a load can move the point where the fuel ends. Let a mod stay well below it, and it does the same after a load.
- A tick that fails counts for nothing, and the next one begins with what was kept before. After 60 failed ticks among
  the last 120 the code is off until a load or a new start. The page has the reason in `fault`. One mod in a tick starts
  anew after a failure, each in its turn.
- If a save comes from the other engine, a mod can need more fuel to begin than it had there. If that is over, it starts
  from nothing and says so.
- A game with mods must not set `lto = "off"` for its release profile. Then the interpreter overflows its stack in the
  first long loop of a mod, and the game ends.
- A recording holds what mods did and not their code, so nobody needs the code or a yes to play it. A mod with files is
  still needed for them: name it with `--with-mods`, or the player who has it with `--player FILE`. The same is true of a
  rewind and a crash report. A copy of the game that looks ahead gets its own values as answers.
- A save has what each mod has kept. Without the mod, the save asks as it does for files.
- In a room of a multiplayer game only the code of the host's mods runs, see [In a room](#in-a-room).

## Surfaces

A mod can bring the look of a surface, such as lava or snow. Write a function in `mods/glow/shaders/lava.wgsl`, and name
it in a scene, prefab or material file of the mod, or replace the one of the game with the same name. [The
recipe](recipes/own-surface.md) shows how to write one, and here it is the same. Surfaces belong to things in 3D, so
this needs a game without `--flat`. Here `pool` is new in `mods/glow/scenes/main.add.toml`.

```toml
[entities.pool]
at = [2, 0.05, 0]
mesh.box.size = [4, 0.1, 4]
material = { shader = "lava", numbers = { heat = 2 }, color = "#3a2420" }
```

- A function for the whole picture, `fn screen` as in [this recipe](recipes/own-screen.md), is checked and counted in the
  same way. It sees the picture of the world and how far all of it is away, but no menu. One of a kind cannot replace one of the
  other.
- It lies in `shaders` and not deeper. Its name has 1 to 64 small letters, digits and `_`, and begins with a letter.
- A mod has at most 8, each with at most 16 KiB. The other limits are those of the recipe. A mod brings no whole shader.
- One that replaces another, of the game or of an earlier mod, needs all of its numbers, because scenes and materials
  set them. If two mods bring the same name, the last one wins, and a hint names both.
- A mistake refuses the mod with the file and the line, also in `agentengine mod pack`. After an edit, `reload` shows
  the new one.
- A game has room for 16 with its mods. Its own come first, then those of the mods in their order. What finds no room
  shows its plain `color`, and the rest of the mod works. The log and `fault` on the page name the mods that take room.

**A game that sets `settings.mods.files` also lets mods bring surface functions.** There is no switch for them alone,
and the player is not asked. Such a function gets one point of a surface and gives back its color, metal, light,
normal, whether there is a hole, how clear it is and how far a point of the mesh moves, or one pixel of the picture with
its neighbours. It cannot read a file or the state of the game, and it can change or send nothing. It can look bad, hide
something in the picture or show what is behind a wall, and it takes time on the graphics card: about a millisecond for
each layer that fills the picture, and up to three for one that changes the whole picture. The engine checks it before
the graphics card gets it, and a program of its maker compiles it then. A mistake in that program is the risk that is
left. If the game stops in its first second because of it, the next start is without mods.

## Which file wins

Paths in the mod are relative to the game's `assets`. You can also put all of them under `assets`
in the mod. Enable mods in order from lowest to highest priority. A declaration such as
`after = ["lamps"]` requires `lamps` to be enabled and puts it first among the two.

- A file like `scenes/main.toml` replaces the whole file below it. The last replacement wins.
- An `.add.toml` changes the parts it names in an existing document. Scenes, prefabs, tables and `values.toml` accept
  additions. In a scene, put `remove = ["spare"]` before the first table to remove an entity. When two mods set the same
  field, a hint names both and the later value wins, and so if one removes what another writes. `Scenes::where_from` can
  trace a path such as `lamp/at` to its source.
- A component that the game gives as a `$value` is replaced whole: write all of its fields.
- A game can ask for a file by the end of its path, so `more/models/fox.glb` also replaces `models/fox.glb`.
  A hint names both if they come from two mods.
- A spoken line lasts as long as the recording of the mod. Put its `.mouth.toml` beside it, made with
  `agentengine mouths mods/NAME/hello.wav --text "..."`. Without it the mouth follows the recording of the game, and
  `Play::mistakes` leaves it out, because that is only a warning.
- A `.ttf` or `.otf` takes the place of the font of the game with the same path and ending, if a `text2` or `[fonts]`
  of the theme names it: `title.otf` does not replace `title.ttf`. It can also be one for the texts of the mod. In a
  `text2` a letter that it lacks is a box, so in place of a font of the game it needs the letters of all languages of
  the game. A variable font is drawn as it begins, often at its thinnest: export the weight that you mean.
- Numbered sound variants stay together. If the last mod supplies just `tap-1.wav`, an earlier
  `tap-2.wav` stays out of the group.

Each mod has at most 512 MiB. Pictures count as they are cooked, and sounds as they are played: a song of four minutes
takes 92 MB, stereo or mono. All mods that are on have at most 2 GiB together, counted in the same way, and the texts
that they change together at most 512 MiB. A short text such as `1000*7` in a tilemap counts as the map that it makes, 5
bytes for each cell between the first and the last. A picture can be at most 8,192 pixels on either side, a sound ten
minutes, the recording of a room in `echo` six seconds and 16 MiB, a scene 100,000 entities and a model two million
triangles. A model has at most 8,192 nodes and 8,192 surfaces, its nodes show at most 65,536 surfaces together, and if
it moves it has at most 1,024 nodes. Its animations last 20 minutes together, and a clip has one channel for each node
and path. A `.mouth.toml` has at most 1 MiB and 65,536 keys. A font has at most 32 MiB, and a mod has room for about a
hundred small ones or seven of that size. Whole shaders, SVG, `.motion` and `.echo` files are refused: bring a room as a
`.wav` in `echo`. Files with an ending that the engine does not know, such as notes, stay out of the pack. For sounds,
models and pictures, such as `.mp3` or `.fbx`, a warning says what to use instead. The folders `src`, `target`, `build`
and `keys` stay out of the pack beside `mod.toml`, and deeper down they are folders like any other. File names have no
control characters and none that a reader cannot see.

Only safe Rust reads the font of a mod, within budgets, and the letters are hinted as those of the game. Decorative
letters with thousands of points show boxes for some pictures until all are drawn, also in a single `shot` and at the
start of a film. A letter that cannot be drawn stays a
box, and a font whose rules for pairs and ligatures compare too much gets plain letters. A font that is made to
be slow can still make a picture take 5 ms longer, if it shows more than 2,048 different texts or one over 16 KiB.

The engine checks a whole pack before the game gets any of it. A library in C, zstd, unpacks its data: one frame
for each file, with a limited window and never more than the 512 MiB of the mod.

## Open a save

Saves record the name, version and content digest of each enabled file mod in order. If one of them is missing, loading
is a fault, and the game can offer a choice: switch the mod on again, or go on without it. Only after the player has
chosen that, use `Step::load_without_missing_mods` for a slot or `Play::load_without_missing_mods` for bytes. Show the
player what was left out: `ui.saved()` has it as `omitted`, and `Play` returns it.

All else loads with the mods of now: an edited file, another version or order, and a mod that was added. The log then
has one notice that names them. When a slot is written while a mod of the old save in it is off, that old save stays as
`NAME with mods`.

Something of the game that hangs on an object of a missing mod is detached and stays, and the omissions say so. An edit
that removes the object while the game runs removes what hangs on it too, as any edit of a scene does.

A state from `Play::copy` goes back only into a game with the same set of mods, such as one from
`Play::another`; an edited file does not make another set. Use a save to change the set.

A recording names its mods, and playing it without one of them says which.

In a test `play.with_tables(|game| ..)` reads the tables as the mods have made them. Outside of it a test sees those of
the plain game. The tuning panel does not edit a file with values of a mod, and names the mod.

A game can give its physics triangles with `Physics::add_model`. With mods, do not use the name of a model
file for them: an edit, a load, a replay or a rewind takes the triangles of the file again. The engine tells
the game once if that happens.
