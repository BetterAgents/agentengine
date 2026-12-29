# File mods

A mod can move one object in a scene without distributing a copy of the scene. The game decides
whether to accept file mods. Each player chooses which ones to use. A mod runs no code.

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

Change the height from 3 to 4 while the game runs in development. Edit the mod's file directly.
The game checks the new files together. If it reports an error, the previous set stays in use.
Repair the file and the game will try again.

## Install and choose

Use `agentengine_game::mods::pack` in a development build. Pass the source folder and an output
path such as `out/lamps.mod`. Keep the output outside the two places the engine searches, then
install the pack in one of them.

- A `mods` folder beside the game's `assets` holds mods for everyone who uses that installation.
- A `mods` folder in the player's profile directory holds that player's mods.

A packaged game reads packs only. A development build also reads folders. Keep just one copy of
a name across both places, including the source folder. `mods::discover(root, Some(player))`
lists every installation without activating anything: its declaration, or the fault that makes it unusable.
To keep a player's choices, call `choice.save(player, G::NAME)?` with the directory containing the
profile. They apply at next start. If a mod that is switched on cannot be used then, the game starts without
mods, shows the fault for ten seconds and keeps it in the log. The choices stay as they are.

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
- Numbered sound variants stay together. If the last mod supplies just `tap-1.wav`, an earlier
  `tap-2.wav` stays out of the group.

The complete set has a 512 MiB limit. A picture can be at most 8,192 pixels on either side, a sound ten
minutes, the recording of a room in `echo` six seconds and 16 MiB, a scene 100,000 entities and a model two
million triangles. A model has at most 8,192 nodes and 8,192 surfaces, its nodes show at most 65,536 surfaces
together, and with a skin or an animation it has at most 1,024 nodes. Leave shaders, fonts and SVG files out
of file mods. File names have no control characters and none that a reader cannot see.

The engine checks a whole pack before the game gets any of it. A library in C, zstd, unpacks its data: one frame
for each file, with a limited window and never more than the 512 MiB.

## Open a save

Saves record the name, version and content digest of each enabled file mod in order.
Restore that set to play the save as it was. A different file under the same name and version
can still change the world, so the reader checks the digest too.

If a mod is missing, offer the player a choice. They can restore it, or try to continue without
it. Only after they choose to continue, use `Step::load_without_missing_mods` for a slot or
`Play::load_without_missing_mods` for bytes. Show the omissions to the player. This option
still rejects changed versions, changed contents and changes in the order of the remaining mods.
Something of the game that hangs on an object of a missing mod is detached and stays, and the omissions say so. An edit
that removes the object while the game runs removes what hangs on it too, as any edit of a scene does.

A state from `Play::copy` goes back only into a game with the same set of mods, such as one from
`Play::another`; an edited file does not make another set. Use a save to change the set.

A game can give its physics triangles with `Physics::add_model`. With mods, do not use the name of a model
file for them: an edit, a load, a replay or a rewind takes the triangles of the file again. The engine tells
the game once if that happens.
