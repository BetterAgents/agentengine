# Mods

A mod can move one object in a scene without distributing a copy of the scene. It can also bring
[code](#code) that acts in the game. The game decides what it accepts. Each player chooses which mods
to use, and says yes to the code of each one.

## Move a lamp

Enable the `mods` feature of `agentengine-game`. Put these two lines in `Game::settings` in the game.

```rust
# use agentengine_game::Settings;
# fn settings(settings: &mut Settings) {
settings.mods.files = true;
settings.mods.version = env!("CARGO_PKG_VERSION");
# }
```

Suppose `Game::NAME` is `"sample"`, the game's version is `1.5.0`, and `assets/scenes/main.toml`
has a lamp called `lamp`. Make a folder called `mods/lamps` beside the game's `assets` folder.
In `mods/lamps/mod.toml` write the following.

```toml
name = "lamps"
version = "1.0.0"
game = "sample"
needs = "1.5"
about = "Move the lamp above the table"
```

The name matches the folder. `needs` restricts which game versions can load the mod. Leave it
out to accept any version of this game. In `mods/lamps/scenes/main.add.toml`, set just the position.

```toml
[entities.lamp]
at = [1, 3, 2]
```

Try it in a test with the path of the game folder. An isolated run takes its choices from the
test and leaves the player's preferences alone.

```rust,no_run
use agentengine_game::mods::{Choice, Selection};
use agentengine_game::prelude::*;
use std::path::Path;

fn try_lamps<G: Game>(root: &Path) -> Result<Play<G>> {
    let choice = Selection { active: vec![Choice::files("lamps")] };
    let play = Play::<G>::with_mods(root, 42, Some("main"), &choice)?;
    assert_eq!(play.file_mods()[0].name, "lamps");
    Ok(play)
}
```

A game that you start with `cargo run` has the mods that its player has chosen. Until the game has
[a page](#install-and-choose) for that, choose them for the player of the development build. The folder is that of the game.

```rust,no_run
use agentengine_game::mods::{Choice, Selection};
# use agentengine_game::prelude::Result;

fn choose_lamps(root: &std::path::Path) -> Result<()> {
    let choice = Selection { active: vec![Choice::files("lamps")] };
    choice.save(&root.join(".x/saves"), "sample")
}
```

Start the game, and change the height from 3 to 4 while it runs. Edit the mod's file directly.
The game checks the new files together. If it reports an error, the previous set stays in use.
Repair the file and the game will try again.

## Install and choose

Use `agentengine_game::mods::pack` in a development build. Pass the source folder and an output
path such as `out/lamps.mod`. Keep the output outside the two places the engine searches, then
install the pack in one of them.

- A `mods` folder beside the game's `assets` holds mods for everyone who uses that installation.
- A `mods` folder in the player's profile directory holds that player's mods.

A packaged game reads packs only. A development build also reads folders. Keep just one copy of a name across both
places, including the source folder.

| | Beside `assets` | Of the player |
| --- | --- | --- |
| A window of `cargo run` | `mods` | `.x/saves/mods` |
| A game for players on Windows or Linux | `mods` beside the program | `%APPDATA%\NAME\mods`, `~/.local/share/NAME/mods` |
| An application for the Mac | `NAME.app/Contents/Resources/mods` | `~/Library/Application Support/NAME/mods` |

The player chooses on a page of the game. `ui.mods()` lists what is installed, and `step.choose_mods(names)` keeps a
choice for the next start. The running game goes on as it is.

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
struct Sample {}

#[derive(Clone, Reflect)]
enum Command {
    Mods(Vec<String>),
}

impl Game for Sample {
    const NAME: &str = "sample";
    type Command = Command;
    fn settings(settings: &mut Settings) {
        settings.mods.files = true;
        settings.mods.version = env!("CARGO_PKG_VERSION");
    }
    fn new(_: &mut Start) -> Result<Self> {
        Ok(Self {})
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for Command::Mods(names) in step.commands {
            step.choose_mods(names);
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        ui.anchor(Anchor::Center).width(480).id("mods").panel(|ui| {
            ui.label("Mods count from the next start on.");
            let all = ui.mods();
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
                ui.label(if one.fault.is_empty() { about } else { &one.fault });
            }
        });
    }
}

# fn main() -> Result<()> {
# let folder = std::env::temp_dir().join(format!("mods-page-{}", std::process::id()));
# std::fs::create_dir_all(folder.join("mods/lamps"))?;
# std::fs::write(folder.join("mods/lamps/mod.toml"), "name = 'lamps'\nversion = '1.0.0'\ngame = 'sample'")?;
let mut play = Play::<Sample>::in_folder(&folder, 1, None)?;
play.click("mods/lamps")?.step(1);
assert!(play.ui()?.contains("toggle \"lamps\" = true"));
# std::fs::remove_dir_all(&folder)?;
# Ok(())
# }
```

A run without a window, a test and a playtest have no player, so they start without mods and forget such a choice at the
end. A run says so if mods are installed. Name them with `--with-mods A,B`, or give it the choices of a player with
`--player .x/saves/player.profile.json`.

If a mod that is switched on cannot be used at the start, the game starts without mods, shows the fault for ten seconds
and keeps it in the log. The choices stay as they are. It does the same once if the last start with mods did not last a
second, because the game stopped, hung or could not show its picture. A game that waits in a lobby or for its player has
lasted after ten seconds. If it stops later, the message names the mods that are on and the file with the choice.
A mod that was broken at the start is not watched: start again after the repair.

A room of a [multiplayer game](Multiplayer.md) has the plain game for everybody, and says so to a player whose mods are on.

## Code

The code of a mod is a WebAssembly module. In each tick it sees the values that it may read, and asks for what shall
happen: a command, another value, a new entity, a sound. It can also answer questions of the game. It cannot reach files,
the network, the clock or other programs.

The game says what mods may do at most. All of it is off until then.

To follow this page to a mod that runs, make a game with `agentengine new`. Add `"mods"` to the features of
`agentengine-game` in its Cargo.toml. Remove `assets/prefabs/*.toml` and `assets/scenes/main.toml`, because they name
what only the code of the template knows. Then replace all of `src/main.rs` with `House` as it stands here, up to the
end of `impl Game for House`, and with `fn main() { agentengine_game::run::<House>(); }`.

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

A mod is a Rust library in its folder. For `mods/dim/Cargo.toml`, take the engine from the line of `agentengine-game` in
the Cargo.toml of the game: the same `git` and `rev`, or the same `path` with `mod-guest` in place of `game`, and with
`../../` in front if it does not begin with `/`. `[workspace]` keeps it apart from the game.

```toml
[package]
name = "dim"
version = "1.0.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
agentengine-mod = { path = "../../../engine/crates/mod-guest" }

[workspace]
```

This is `mods/dim/src/lib.rs`, without the last two lines. They belong into a test: `Try` runs the mod without the game.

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

Then build it, put the module beside `mod.toml`, and run the game with it, here for ten seconds without a window:

```sh
rustup target add wasm32-unknown-unknown
cd mods/dim
cargo build --release --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/dim.wasm .
cd ../..
cargo run -- --with-mods dim --headless --ticks 600
```

`--with-mods A,B` switches on these mods with their code for one run, also with `--window` or `--replay`. Nobody is asked,
nothing is kept, and a program for players refuses it. In a test `Choice::with_code("dim")` does the same.

| In `[code]` | What it asks for |
| --- | --- |
| `reads` | Paths of the state, as `Play::get` has them |
| `sends` | Commands of the game, by their names |
| `does` | `write:PATH`, `spawn:PREFAB`, `remove:ENTITY`, `play` for sounds and `tell` for the log |
| `answers` | Questions of `Step::ask` |
| `every` | It is called every so many ticks, and else only for an answer |

`*` stands for any characters between two `/`. `**` as the last part stands for what is before it and all below. A mod
that names something unknown or something that the game does not allow does not run, and the message says what is meant.
A right has only letters, digits and `-_.*#:/`, so write `old*lamp` for `old lamp`. `*` leaves out `parent` in what a mod
may write: name it in `world/*/parent` if a mod may hang one thing on another, or move it with what it hangs on.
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
`remove:dim:*` is the right to remove it again. So it never takes a name that the game looks for.

While the game runs, a folder is watched: build the mod again, and the new code goes on with what the old one has kept.
If the new code cannot start, the old one goes on.

### The player says yes

`ui.mods()` has for each mod what its code `wants`, in sentences that say what it can read and change. Show all of them
before a button, with the author as the mod names them, because nobody has checked that name. The button sends the
`digest` to `step.allow_mod_code`. The code runs from the next start on.

```rust
use agentengine_game::prelude::*;

enum Command {
    Allow { name: String, digest: String },
}

fn page(ui: &mut Ui, send: &mut Vec<Command>) {
    for one in ui.mods().into_iter().filter(|one| !one.wants.is_empty()) {
        for line in &one.wants {
            ui.label(line);
        }
        let mut allowed = one.allowed;
        if ui.id(&one.name).toggle("Let its code run", &mut allowed).changed() {
            // Without a digest the player takes the yes back.
            let digest = if allowed { one.digest } else { String::new() };
            send.push(Command::Allow { name: one.name, digest });
        }
    }
}

fn step(step: &mut Step<Command>) {
    for Command::Allow { name, digest } in step.commands {
        step.allow_mod_code(name, digest);
    }
}
```

The yes is for just this code with just these rights. After an update that changes one of them the files go on to work and
the code waits, until the player has seen the new sentences. They mark what is new. A yes for a folder in a development
build is for all that is built there.

Keep the commands of this page out of `settings.mods.sends`. A mod that sends one would press the button for the player.
As a second lock, `allow_mod_code` and `choose_mods` do nothing in a tick in which a mod has sent a command, but for
switching a mod off or taking a yes back.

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
| Questions that it answers | 1,024 | 256 | 64 |
| Values and keys in what it says and keeps | 16,384 | 4,096 | 1,024 |
| What it does and answers, in a recording for 64 ticks | 2 MB | 512 KB | 128 KB |

What it means for a mod in Rust:

- A value that has changed since the last tick costs about 7,400 fuel, one that is the same nothing, and a tick or an answer
  between 65,000 and 90,000. `dim` alone answers about 100 questions in a tick. A load from the memory costs 50, as it can take a
  hundred times as long as a sum.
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
  it. Some rights give much such work with one number: to write or spawn `terrain`, `scatter` or particles, or to write a
  navigation grid or the links of a mesh. Give them only if the game needs it.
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
- In a room of a multiplayer game no code of a mod runs.

## Surfaces

A mod can bring the look of a surface, such as lava or snow. Write a function in `mods/lamps/shaders/lava.wgsl`, and name
it in a scene, prefab or material file of the mod, or replace the one of the game with the same name.
[The recipe](recipes/own-surface.md) shows how to write one, and here it is the same.

```toml
[entities.pool]
at = [2, 0.05, 0]
mesh.box.size = [4, 0.1, 4]
material = { shader = "lava", numbers = { heat = 2 }, color = "#3a2420" }
```

- It lies in `shaders` and not deeper. Its name has 1 to 64 small letters, digits and `_`, and begins with a letter.
- A mod has at most 8, each with at most 16 KiB. The other limits are those of the recipe. A mod brings no whole shader.
- One that replaces another, of the game or of an earlier mod, needs all of its numbers, because scenes and materials
  set them. If two mods bring the same name, the last one wins, and a hint names both.
- A mistake refuses the mod with the file and the line, also in `mods::pack`. After an edit, `reload` shows the new one.
- A game has room for 16 with its mods. Its own come first, then those of the mods in their order. What finds no room
  shows its plain `color`, and the rest of the mod works. The log and `fault` on the page name the mods that take room.

**A game that sets `settings.mods.files` also lets mods bring surface functions.** There is no switch for them alone,
and the player is not asked. Such a function gets one point of a surface and gives back its color, metal, light and
normal. It cannot read a file, the state of the game or the rest of the picture, and it can change or send nothing. It
can look bad or hide something in the picture, and it takes time on the graphics card: about a millisecond for each
layer that fills the picture. The engine checks it before the graphics card gets it, and a program of its maker
compiles it then. A mistake in that program is the risk that is left. If the game stops in its first second because of
it, the next start is without mods.

## Which file wins

Paths in the mod are relative to the game's `assets`. You can also put the files under `assets`
in the mod. Enable mods in order from lowest to highest priority. A declaration such as
`after = ["lamps"]` requires `lamps` to be enabled and puts it first among the two.

- A file like `scenes/main.toml` replaces the whole file below it. The last replacement wins.
- An `.add.toml` changes the parts it names in an existing document. Scenes, prefabs, tables
  and `values.toml` accept additions. In a scene, put `remove = ["spare"]` before the first
  table to remove an entity. When two mods set the same field, a hint names both and the later
  value wins, and so if one removes what another writes. `Scenes::where_from` can trace a path such as `lamp/at` to its source.
- A component that the game gives as a `$value` is replaced whole: write all of its fields.
- A game can ask for a file by the end of its path, so `more/models/fox.glb` also replaces `models/fox.glb`.
  A hint names both if they come from two mods.
- A spoken line lasts as long as the recording of the mod. Put its `.mouth.toml` beside it, made with
  `agentengine mouths mods/NAME/hello.wav --text "..."`. Without it the mouth follows the recording of the game, and
  `Play::mistakes` leaves it out, because that is only a warning.
- A `.ttf` or `.otf` takes the place of the font of the game with the same path and ending, if a `text2` names it:
  `title.otf` does not replace `title.ttf`. It can also be one for the texts of the mod. A letter that it lacks is a
  box, so in place of a font of the game it needs the letters of all languages of the game.
  The pages of the game and its own words over the picture keep the fonts of the engine.
- Numbered sound variants stay together. If the last mod supplies just `tap-1.wav`, an earlier
  `tap-2.wav` stays out of the group.

Each mod has at most 512 MiB. Pictures count as they are cooked, and sounds as they are played: a song of four minutes
takes 92 MB, stereo or mono. All mods that are on have at most 2 GiB together, counted in the same way, and the texts
that they change together at most 512 MiB. A short text such as `1000*7` in a tilemap counts as the map that it makes,
5 bytes for each cell between the first and the last. A picture can be at most
8,192 pixels on either side, a sound ten minutes, the recording of a room in `echo` six seconds and 16 MiB, a scene
100,000 entities and a model two million triangles. A model has at most 8,192 nodes and 8,192 surfaces, its nodes show
at most 65,536 surfaces together, and if it moves it has at most 1,024 nodes. Its animations last 20 minutes together,
and a clip has one channel for each node and path. A `.mouth.toml` has at most 1 MiB and 65,536 keys. A font
has at most 32 MiB, and a mod has room for about a hundred small ones or seven of that size. Whole shaders, SVG, `.motion` and `.echo` files
are refused: bring a room as a `.wav` in `echo`. Files with an ending that the engine does not know, such as notes, stay
out of the pack. For sounds, models and pictures, such as `.mp3` or `.fbx`, a warning says what to use instead. The folders
`src`, `target`, `build` and `keys` stay out of the pack beside `mod.toml`, and deeper down they are folders like any
other. File names have no control characters and none that a reader cannot see.

Only safe Rust reads the font of a mod, within budgets, and the letters are hinted as those of the game. Decorative
letters with thousands of points show boxes for some pictures until all are drawn, also in a single `shot` and at the
start of a film. A letter that cannot be drawn stays a
box, and a font whose rules for pairs and ligatures compare too much gets plain letters. A font that is made to
be slow can still make a picture take 5 ms longer, if it shows more than 2,048 different texts or one over 16 KiB.

The engine checks a whole pack before the game gets any of it. A library in C, zstd, unpacks its data: one frame
for each file, with a limited window and never more than the 512 MiB of the mod.

## Open a save

Saves record the name, version and content digest of each enabled file mod in order. If one of them is missing, loading
is a fault, and the game can offer a choice: switch the mod on again, or go on without it. Only after the player has chosen
that, use `Step::load_without_missing_mods` for a slot or `Play::load_without_missing_mods` for bytes. Show the player
what was left out: `ui.saved()` has it as `omitted`, and `Play` returns it.

All else loads with the mods of now: an edited file, another version or order, and a mod that was added. The log then has
one notice that names them. When a slot is written while a mod of the old save in it is off, that old save stays as
`NAME with mods`.

Something of the game that hangs on an object of a missing mod is detached and stays, and the omissions say so. An edit
that removes the object while the game runs removes what hangs on it too, as any edit of a scene does.

A state from `Play::copy` goes back only into a game with the same set of mods, such as one from
`Play::another`; an edited file does not make another set. Use a save to change the set.

A recording names its mods, and playing it without one of them says which.

In a test `play.with_tables(|game| ..)` reads the tables as the mods have made them. Outside of it a test sees those of the
plain game. The tuning panel does not edit a file with values of a mod, and names the mod.

A game can give its physics triangles with `Physics::add_model`. With mods, do not use the name of a model
file for them: an edit, a load, a replay or a rewind takes the triangles of the file again. The engine tells
the game once if that happens.
