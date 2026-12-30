# File mods

A mod is a folder with files that go over those of a game: scenes, prefabs, tables, pictures, models, sounds, fonts and
the look of surfaces. It can move one object in a scene without a copy of the scene. The game decides whether to accept
file mods. Each player chooses which ones to use. A mod runs no code.

- [From a new game to a player](#from-a-new-game-to-a-player) is the whole way, step by step.
- [Which file wins](#which-file-wins) has the rules for files, and [Surfaces](#surfaces) those for the look of a
  surface.
- [Install and choose](#install-and-choose) says where mods lie, and what happens when one is broken.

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

**6. Look at it.** Start the game with `cargo run`, open the menu with Escape, switch `glow` on, quit and start again.
Now the figure has another color and the coins are large. While the game runs, edit a file of the mod: the game checks
all of its files together and shows the change. If something is wrong it says so and keeps what it had until the repair.

Without a window, these two commands do the same and take a picture. They need the file of a player, because a run
without one has no mods.

```sh
agentengine run --player .x/saves/player.profile.json "send menu true; step 1; act menu/glow click; step 1"
agentengine run --player .x/saves/player.profile.json "step 60; shot"
```

Let a game with mods play 60 ticks before you start the next one. Otherwise that one thinks that the mods have stopped
the game, and runs once without them. `run` says so then, and the start after that has them again.

**7. Make the file for players.**

```sh
agentengine mod pack glow
```

It writes `.x/mods/glow.mod`, names all files in it, and says in which folder of this computer a player of the game puts
it. The table in [Install and choose](#install-and-choose) has that folder for each system. `pack` refuses a file that
cannot be read, and leaves the pack that was there. Only `check` tells whether the files fit the game.

**8. Try it as a player.** Make the game for players. It lies in `dist` then.

```sh
cargo run -- --export dist
```

Make the folder that `mod pack` has named, if it is not there, and put `glow.mod` into it. Start the game in `dist`,
open the menu, switch `glow` on, quit and start it again. Give other players the file `glow.mod` and the name of that
folder.

`agentengine mod list` tells which mods are on in the game of `cargo run`, in which order, what their files do and where
two change the same. `agentengine help mod` has all options.

**With only the installed game** somebody can make a mod too. Name its program, on a Mac the application. This starts
the program, so name only one that you trust. The mod is then in `mods` of the present folder.

```sh
agentengine mod new glow --program /Applications/Hop.app
agentengine mod pack glow --program /Applications/Hop.app
agentengine mod list --program /Applications/Hop.app
```

`check` needs the folder of the game. Without it, install the pack, switch it on, and `list` tells what is wrong. Pack a
mod with ASTC pictures in the folder of the game: a program for players cannot make them.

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
end. A run says so if mods are installed. Give it the choices of a player with `--player .x/saves/player.profile.json`.

If a mod that is switched on cannot be used at the start, the game starts without mods, shows the fault for ten seconds
and keeps it in the log. The choices stay as they are. It does the same once if the last start with mods did not last a
second, because the game stopped, hung or could not show its picture. A game that waits in a lobby or for its player has
lasted after ten seconds. If it stops later, the message names the mods that are on and the file with the choice.
A mod that was broken at the start is not watched: start again after the repair.

### In a room

A room of a [multiplayer game](Multiplayer.md) has the mods that are on in the game of its host.

- Each guest needs the same mods with the same files, in the same order. Surface functions count too. Otherwise it does
  not join, and the room menu names each difference and the order to choose. No file is sent between the players.
- Use the same `.mod` pack on all computers. A folder can differ from its pack, because compressed pictures are cooked
  quickly for edits there.
- If the host has no mods, a guest plays without its own and is told so.
- Choose mods in a solo game before you open a room. An open room refuses each choice with a fault, also one that the
  command of a guest asks for.
- A program that opens a room itself takes the mods of its last game on the same thread. A dedicated host has none.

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

- It lies in `shaders` and not deeper. Its name has 1 to 64 small letters, digits and `_`, and begins with a letter.
- A mod has at most 8, each with at most 16 KiB. The other limits are those of the recipe. A mod brings no whole shader.
- One that replaces another, of the game or of an earlier mod, needs all of its numbers, because scenes and materials
  set them. If two mods bring the same name, the last one wins, and a hint names both.
- A mistake refuses the mod with the file and the line, also in `agentengine mod pack`. After an edit, `reload` shows
  the new one.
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
- A `.ttf` or `.otf` takes the place of the font of the game with the same path and ending, if a `text2` names it:
  `title.otf` does not replace `title.ttf`. It can also be one for the texts of the mod. A letter that it lacks is a
  box, so in place of a font of the game it needs the letters of all languages of the game.
  The pages of the game and its own words over the picture keep the fonts of the engine.
- Numbered sound variants stay together. If the last mod supplies just `tap-1.wav`, an earlier
  `tap-2.wav` stays out of the group.

Each mod has at most 512 MiB. Pictures count as they are cooked, and sounds as they are played: a song of four minutes
takes 92 MB, stereo or mono. All mods that are on have at most 2 GiB together, counted in the same way, and the texts
that they change together at most 512 MiB. A short text such as `1000*7` in a tilemap counts as the map that it makes, 4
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
