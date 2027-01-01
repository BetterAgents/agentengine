# The player

Some things belong to whoever plays and to no saved game: how loud and how large, the keys that they have changed, and
what the game keeps for them, such as the levels that are open. They lie in one small file, `player.profile.json`, which
is read before the first tick.

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Reflect)]
struct Climb {
    level: u32,
    settings: bool,
}
#[derive(Clone, Reflect)]
enum Command {
    Done,
    Settings(bool),
}

impl Game for Climb {
    const NAME: &str = "climb";
    type Command = Command;

    fn settings(settings: &mut Settings) {
        let keys = &mut settings.bindings;
        // A heading and a name are only for the page. Without a name `next_tool` is `Next tool`, and "" hides an action.
        keys.group("Moving").axis("walk", ["a/d", "left/right", "pad left x"]).label("walk", "Left/Right");
        keys.action("jump", ["space", "pad south"]).action("menu", ["escape", "pad start"]).label("menu", "");
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { level: start.kept("level").unwrap_or(1), settings: false })
    }
    fn step(&mut self, step: &mut Step<Command>) {
        for command in step.commands {
            match command {
                Command::Done => {
                    self.level += 1;
                    step.keep("level", self.level); // Any `Reflect` type. `None` forgets it.
                    step.rumble(0.8, 0.4).curve = RumbleCurve::Fade;
                }
                Command::Settings(open) => self.settings = *open,
            }
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        if !self.settings {
            return;
        }
        ui.anchor(Anchor::Center).width(620).id("settings").panel(|ui| {
            ui.preferences(&[Preference::Volume, Preference::Music, Preference::Interface, Preference::Rumble]);
            ui.max_height(320).scroll(|ui| ui.keys());
            if ui.button("Done").clicked() || ui.back() {
                send.push(Command::Settings(false));
            }
        });
    }
}

# fn main() -> Result<()> {
// In a test everybody is new.
let mut play = Play::<Climb>::new(1)?;
play.send(Command::Done).send(Command::Settings(true)).step(1);
assert_eq!(play.kept::<u32>("level")?, Some(2));
play.act("settings/music", "set", 0.5)?;
play.click("settings/keys/jump-key")?.press("j").step(1);
assert_eq!(play.controls().bindings().actions()["jump"], ["j", "pad south"]);
play.restart()?;
assert_eq!((play.game().level, play.preferences().music), (2, 0.5));
# play.check()
# }
```

## What is there

- `ui.preferences(&Preference::ALL)` draws a row for each: `Volume`, `Music`, `Sounds`, `Speech`, `Interface` (its size),
  `Rumble` and `Shake` (of a `rig` or `camera2`). A game in space can add `Preference::Smoothing`, for the edges.
  `Preference::Full` is the whole screen or a window, as F11 changes it. The next start of the game is the same.
  `ui.preference("Lautstärke", Preference::Volume)` has a text of your own, and `ui.player()` with `ui.set_player(..)` is
  for other widgets. The engine heeds all of them. `Game::preferences` of a game is multiplied with them, for a scene
  that is quieter. A game that shakes something itself reads `frame.preferences`.
- `ui.render_height("3D resolution")` lets a player limit the height of the main 3D picture.
  Text, menus and flat sprites stay at the window size. Game follows `Game::preferences`, then
  `sky.render_height`, and lets the window lower it down to `sky.render_least` while the card is too slow. Any other
  choice stays as it is, also one of `Game::preferences`. Native draws at the window size. To measure it without a window, use
  `player preferences/render_height 900`, then a full shot and `call drawn`. Zero selects Native
  and `null` selects Game. See [the cost of a frame](recipes/slow-frame.md).
- `ui.keys()` draws all actions and axes with a key, a second key and the gamepad. A click waits for the next key, Escape
  cancels, Delete, the right button or X on a gamepad empties. What does two things is told, unless the game itself has
  it so. An arrow brings back one action, `Reset all keys` everything. The file has only what the player has changed, so
  a new version of the game can bring other keys. A key is a place on the keyboard, and shows the letter that the player
  has there.
- `ui.grip()` and `frame.grip()` tell a hint what the player holds: `grip.first("jump")` is `space` or `pad south`, as the
  player has it now, and `grip.written(source)` what stands on that key for them. `grip.gamepad` tells which signs its
  buttons have. `kits ui/prompts` has the pictures.
- `step.keep(name, value)`, `step.kept(name)`, `start.kept(name)`, `ui.kept(name)`, `frame.kept(name)`, `play.kept(name)`.
- `step.rumble(strength, seconds)` gives a `Rumble` to change: `strong` and `weak` are the two motors. Several at once add
  up, and never to more than all. `step.rumble(0.5, 0.2).player = Some(2)` is for one of several people. `play.rumbles()` tells a test what was asked for. It works on Windows and Linux. The
  library for gamepads has none on a Mac, and the row of the page is grey there.

## When the game breaks

A game for players that cannot go on tells it and writes two files into `crash` in the folder of the player: a report,
and a recording of the last 10 to 20 minutes that leads there, or of all if there were fewer. Send yourself both, and play the recording in the version that
the report names:

```sh
cargo run -- --replay climb-1767225600-tick51234.replay            # ends in the same fault, or says that it is mended
cargo run -- --replay climb-1767225600-tick51234.replay --window   # the same to look at, for a fault in a picture
```

- **The engine sends nothing.** The player reads where the files are. A game that wants to have them asks the player
  itself.
- The report has the fault, the versions of the game and the engine, the system, the graphics card with its driver, the
  tick, the seed, the scene, the mods and the last warnings. It has no folders, and no name of the account.
- The recording has the whole state of the game, what it keeps for the player and every command. So a name that the player
  has typed into the game is in there.
- Two copies of the game and about 16 MB of commands lie in memory, and as much of what mods did. Five reports stay, with 64 MB in all. A world with
  more than 100 000 entities has no recording.
- A guest in a room has at most the state of its last picture, because a room runs at its host. There is only a report
  for a panic in the solver of the physics on several threads, and for one that is in no step and no picture. A program
  that the system ends by force leaves nothing, nor does a room that the game opens without `lobby`.

### When the graphics card stops

A driver that starts again or is replaced takes the card away from every game. The state is whole then, so the window
opens the card again, loads everything as at the start and goes on in the same tick. A room goes on meanwhile, and so do
the sound and the connections. The game does nothing for that. Only what belongs to no state begins anew, such as the
pictures before this one that smooth it. For a game without a window the next card draws a `shot` at once, and a film has to be asked for again.

The game ends if no card opens within 15 seconds, if the fourth one goes within a minute, or if the card has no memory
left. Then the engine keeps the state in `player.unfinished.json` beside the profile, and the next start asks whether to
go on from there. No list shows the file, and no saved game of the player is touched. A room is kept at its host as the
saved room `unfinished`, for the menu of `lobby`. A picture that fails for another reason ends the game of a player too,
with a report, and their state is kept in the same way. Your own game leaves a state in `.x/crash`, and says the `--state` that
goes on from it.

`agentengine call card lose=true` takes the card away from a game that runs, other than one with a `lobby`. The log tells
how long the player saw nothing new. Do it four times to see how it ends.

## Saved games

`step.save("quick")` and `step.load("quick")` are all that one saved game needs. For a page on which the player chooses,
the game says what the page shall tell, and `ui.saved()` lists all of them, the newest first:

```rust
use agentengine_game::{canvas::Image, prelude::*};
use serde_json::json;

# #[derive(Clone, Reflect)]
# struct Climb { height: u32 }
#[derive(Clone, Reflect)]
enum Command {
    Save,
    Load(String),
    Delete(String),
}

impl Game for Climb {
#   const NAME: &str = "climb";
#   type Command = Command;
#   fn new(_: &mut Start) -> Result<Self> { Ok(Self { height: 0 }) }
    fn step(&mut self, step: &mut Step<Command>) {
        self.height += 1;
        for command in step.commands {
            match command {
                // It takes a small picture of the scene too, without the interface.
                Command::Save => step.save_with("1", json!({"level": "The ridge", "height": self.height})),
                Command::Load(name) => step.load(name),
                Command::Delete(name) => step.delete_save(name),
            }
        }
    }
    fn ui(&self, ui: &mut Ui, send: &mut Vec<Command>) {
        ui.anchor(Anchor::Center).width(480).id("saved").panel(|ui| {
            for saved in ui.saved() {
                if !saved.picture.is_empty() {
                    ui.width(160).height(90).image(&Image::new(saved.picture.as_str(), 384, 216));
                }
                // One that is damaged stays in the list, and says why it cannot be loaded.
                let level = saved.about["level"].as_str().unwrap_or(&saved.fault);
                let text = format!("{level}, {:.0} minutes ago", saved.ago / 60.);
                if ui.id(&saved.name).disabled(!saved.fault.is_empty()).button(text).clicked() {
                    send.push(Command::Load(saved.name));
                }
            }
        });
    }
}

# fn main() -> Result<()> {
let mut play = Play::<Climb>::new(1)?;
play.step(9).send(Command::Save).step(50).click("saved/1")?.step(1);
assert_eq!(play.game().height, 10);
# play.check()
# }
```

A tick that saves only copies the game, a few milliseconds for a large one. The text and the file are made beside the
next ticks, one file after the other. `ui.saved()` lists it at once, and `step.load` and the end of the program wait for
a file that is not yet written. Save when a level begins or at a checkpoint, not in every tick.

A file has its name only when all of it is on the disk, so a power cut leaves the old game or the new one. The game that
was saved before under the same name stays beside it as `NAME.old.json`. If the newer one is damaged, `step.load` and
`ui.saved()` take the older one: `saved.earlier` tells a page, and the player reads it over the picture for ten seconds.

`kits system/saves` has the page, the places, a sign for what was saved by itself, and the progress of a player.

## Where it lies

| | |
| --- | --- |
| A build for players | Beside their saved games. It is written at most once a second, and at the end |
| A window of `cargo run` | `.x/saves/player.profile.json` |
| Without a window, and in tests | Nowhere: everybody is new. `--player FILE` takes a file, and writes it |

A damaged file is kept as `player.profile.damaged.json`, and the player goes on with the settings from before it, in
`player.profile.old.json`. Without these they begin with the usual ones.

## Recordings and saved games

What was kept is a part of what a recording begins with, so it gives the same game for everybody. A saved game of a
player does not have it: loading an old one closes no level. A file of `agentengine save` has it, for the whole
situation. Neither writes into the file of whoever plays it. Settings and keys are in none of them, as no step sees them.

`agentengine player` shows all, and `player kept/level 3`, `player preferences/music 0.5` or `player keys/jump ["j"]`
changes something. `scenario start` then begins the game with it.

## In a room

A room of `net::lobby` has the settings and the keys of its player, for the host and for a guest. What they change there
stays when the room ends. None of it goes to another computer. What the game keeps is of the solo game alone: a room
begins without it, and `step.keep` in a room writes nothing for the player. What a room saves lies in the folder `room`
beside the saved games of its host, so it replaces none of them, and `ui.saved()` lists only these there. The menu of the lobby
[goes on with them](Multiplayer.md#go-on-with-a-saved-room).
