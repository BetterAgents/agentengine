# Making a piece

What lies in the folder of a piece, how a starting point is built, and how to try one while you work on it. The rules
that a piece keeps are in the [README](README.md).

## A piece

```text
kits/<group>/<name>/
  kit.toml          what it is, what it needs, how to use it, where it comes from
  picture.jpg       what it looks like, 1280 x 720, or 640 x 360 if that has more than 150 KB. Made by a command, see below
  cost.toml         what that picture costs to draw. The same command measures it
  assets/..         goes to assets/.. of the game, under the same path
  shaders/..        goes to shaders/.. of the game, for a function of `material.shader` or `post_process.shader`
  src/<name>.rs     goes to src/kit/<name>.rs, with `-` written as `_`
  game/..           goes to the folder of the game itself. Only for starting points
  demo/*.toml       scenes that show it. `demo.toml` is the first. Never copied
  demo/<folder>/..  other files that only its demo needs, such as `demo/dialogues/inn.txt`: here they are at
                    `assets/<folder>/..`. Never copied
  demo/demo.rs      a small game that shows it, for a piece with code. Its tests are those of the piece. Never copied
  art/..            what the files in `assets` were made from: scripts, settings. Never copied
```

Nothing else lies there. Names have lowercase letters, digits and `-`.

```toml
about = "A knight in plate with sword and shield. Walks, strikes, blocks, gets hurt and dies."
tags = ["person", "melee", "fantasy"]
world = "space"                         # Or "flat", or "any".
needs = ["animation/person"]            # Copied too.
made = "The model by art/knight.rs."    # How files that are no text were made, if they are from here.
use = """
[entities.hero]                         # In a scene.
prefab = "knight"
"""

[picture]                               # How `picture.jpg` is made.
scene = "demo"                          # Of the folder `demo`. Without it `demo/demo.rs` is played, if there is one.
script = "step 60"                      # Steps before the picture, as in `agentengine do`.
view = "game"                           # As in `shot --view`. "game" is what the player sees.

[[from]]                                # For each file that somebody else has made. Without any, all is made here.
files = ["assets/models/knight.glb"]    # A folder stands for all that is in it.
title = "Name of the pack"
author = "Who made it"
licence = "CC0-1.0"                     # Or "CC-BY-4.0", which every game then has to credit. See the README.
source = "https://the page where the licence stands"
date = "2026-12-24"                     # When it was taken and the licence was read.
changed = "fewer bones, one texture"
```

Reading is strict: a key that nobody knows is a mistake with the closest name. Whether a game needs `physics` or
`physics-flat` is seen in the files of the piece. `features = []` says it if that is wrong. Ask explicitly for
`multiplayer` for the protocol alone, `p2p` for live rooms or `voice` for speech in them. A starting point puts these
features on the game dependency in development and in the export. A piece added later tells the author which features to
turn on. The pieces here are built without `p2p` and `voice`, so one that asks for them works on plain data.

### Scenes and code that show it

- `demo/demo.toml` is the scene `<group>/<name>` here, and `demo/cellar.toml` is `<group>/<name>-cellar`. The game of
  this folder plays them with all that a scene can use: physics, navigation, animation, in space and flat. Without a
  camera in it you fly: WASD, Q and E, the right button of the mouse. Page down shows the next scene, R begins again.
- These scenes know the components of the engine and of all pieces, but none that `demo.rs` defines.
- `demo/demo.rs` has `pub struct Demo`, which is a `Game`. The piece itself is at `crate::kit::<name>`, and its scenes
  are `start.load("<group>/<name>")`. Each piece with code has such a demo, and its tests are there.

### Starting points

A piece of the group `start` is a whole game. `agentengine new NAME --start <name>` writes its folder `game` over the
template of a new game, and adds what it `needs`.

- `game/src/state.rs` has `pub struct State`, the game, with `const NAME: &str = "<name>";` as the piece is called.
  `new` puts the name of the new game there and into `settings.title = ".."`. In other texts it fills in `{{name}}` and
  `{{title}}`, and it removes the ending `.template`.
- `game/AGENTS.md` is the map of this game alone: where what is, how to change it, when all is well. `new` puts it into the
  page that every game has, below its title, so say nothing there that is true of all games. A test holds the whole
  page below 12,000 characters.
- With more modules than `kit` and `state` it brings its own `game/src/main.rs`. They call each other `super::rules`,
  and pieces `crate::kit::knight`, because here they are not at the top of a crate.
- Its scenes, scripts and tests are in `game/assets`, `game/tests` and in its code, as in any game. Its state replaces
  the example of the template with all scenes. What is in `game` belongs to the new game, and `add` never updates it.

### Selecting a start by style

A starting point can offer a style and three costs for drawing it. For example, these lines in a
`kit.toml` let an agent use `agentengine new coast --style naturalistic --quality high`.

```toml
[style]
name = "naturalistic"
primary = true
route = "crossing"
economy = "Short shadows and no mirror."
balanced = "Reflections and leaf edges at four samples."
high = "Finer contact shadows and 8x texture filtering."
```

- Supply `game/routes/crossing.toml` as in [Routes](../docs/Routes.md). Exercise play, the view back, an
  interaction and a recovery. Keep the checks true for every profile.
- In `game/assets/scenes/main.toml` use a line `prefab = "quality/balanced"` on the environment.
  Add `economy.toml`, `balanced.toml` and `high.toml` to `game/assets/prefabs/quality`. Each can
  `extend` the same sky with `extends`. Only the prefab name changes when creating the game.
- Describe the differences in words that help an agent choose. When several starts offer one style,
  mark just one with `primary = true` to offer it for `--style` alone. Without a unique choice the
  agent needs to give `--start` as well. An explicit start always wins. Existing games keep their choice.

### The order of systems

A piece with a `step` says in its first line which others it has to come before and after. The log of a game tells then
when they stand in another order, with the lines of both calls.

```rust
/// Once in each `step`, before `step.navigate` and `step.physics`.
#[track_caller]                                             // So that the log names the line of the game.
pub fn step<C>(world: &mut World, step: &mut Step<C>, physics: &Physics) -> Told {
    step.system(world, "enemy").before(&["navigate", "physics"]);
```

- The name is that of the module. The others are modules of pieces, or `physics`, `physics2`, `navigate`, `navigate2`.
  Name whatever could stand there: a game without it hears nothing. Without any rule the name alone stands there.
- The line moves nothing. `use` still says where to paste the call, and the comment above `step` too: all three say the
  same.
- Say only what goes wrong otherwise. Every start and demo here has to keep to it.

## Work on a piece

The folder `kits` is a game itself, which holds all pieces at once. `build.rs` lays their files together in `assets`
and `shaders`, and their code in `crate::kit`, and tells what is wrong with a `kit.toml`.

```sh
cd kits
agentengine run --scene character/knight "step 60; shot"     # demo/demo.toml of that piece
PIECE=system/health agentengine run "step 60; shot"          # its demo/demo.rs, or a whole starting point
agentengine do "reload; step 1; shot"                        # after a change of a scene, prefab or picture
agentengine restart "step 60; shot"                          # after a change of code
cargo run -p kits -- --pictures character/knight             # picture.jpg and cost.toml, for a group or for all too
cargo test -p kits health                                    # one piece, and `cargo test -p kits` all of them
```

Edit the files of the piece and not the copies in `kits/assets` and `kits/shaders`. After a new folder the first `run`
says that the program does not know it yet: call it again.

The tests want: every `kit.toml` is valid and what it needs exists, every file of others is named with its licence,
no path is taken twice, the pictures are there and small, all together is below the limit, every scene and demo plays
120 ticks without a fault and the same twice, every level of a starting point plays a second with its systems in order,
each `step` says its name and knows the names in its rules, every scene file and prefab passes the checks, and the code is
formatted: `rustfmt --edition 2024 kits/*/*/*/*.rs`, because `cargo fmt` does not reach it. `feel/transition` is a small
piece to look at first.
