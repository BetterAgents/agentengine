# How do I split the screen, so that each player has a view of their own?

<!-- world: space -->
<!-- words: split screen, splitscreen, split-screen, viewport, SubViewport, camera rect, couch co-op, local multiplayer, two cameras, four players one screen, drop in, each player their own camera, own hud -->

Give a camera a `player`. Two to four players with a camera each divide the window: two beside each other, three and four
in quarters. So the game only makes a camera when somebody comes in and takes it away when they go. Here it is a part of
the hero, and whoever presses jump on another gamepad comes in with both.

```toml
# The first one, who is there from the start:
[entities.camera]
camera.player = 1

# In `assets/prefabs/hero.toml`:
spawned = true
character = {}
animator = { model = "mannequin", graph = "person" }
material.color = "#4d8de8"
turns = {}
sounds = {}
player = { speed = 4.5, jump = 1.25 }
# Without a `target` it follows what it is a part of.
[parts.eye]
camera = { fov = 60 }
rig = { kind = "behind", distance = 4.5 }
```

```rust
// In place of `pub held: bool,`:
pub held: bool,
/// As in `input.player(2)`.
#[reflect(default = 1)]
pub number: usize,
// In `enum Command`:
/// A player from the second on comes or goes.
Guest { who: usize, here: bool },
/// What they do, as `Walk` and `Jump` are for the first one.
Act { who: usize, x: f32, y: f32, jump: bool },
// In place of `let (mut walk, mut jump) = (Vec2::ZERO, false);`:
let (mut walk, mut jump, mut acts) = (Vec2::ZERO, false, [(Vec2::ZERO, false); 5]);
// In `step`, with the other commands:
Command::Act { who, x, y, jump } => acts[*who] = (Vec2::new(*x, *y).limit_length(1.), *jump),
Command::Guest { who, here: true } => {
    let changes = json!({
        "transform": { "position": [*who as f32 * 1.5, 0, 6] },
        "player": { "number": who },
        "parts": { "eye": { "camera": { "player": who } } },
    });
    step.spawn(&mut self.world, "hero", &format!("player-{who}"), changes);
}
Command::Guest { who, here: false } => {
    if let Some(hero) = self.world.find(&format!("player-{who}")) {
        self.world.despawn(hero); // And the camera with it.
    }
}
// In place of `let way = View::of(&self.world).along(walk);`:
acts[1] = (walk, jump);
let ways = [0, 1, 2, 3, 4].map(|who| View::of_player(&self.world, who).along(acts[who].0));
// In place of `character.walk = way * f64::from(player.speed);`:
let (way, jump) = (ways[player.number], acts[player.number].1);
character.walk = way * f64::from(player.speed);
// In place of `send.extend(Gaze::read(&self.world, input).map(Command::Look));`:
input.join("jump", 4);
for who in 2..=4 {
    let (own, here) = (input.player(who), self.world.find(&format!("player-{who}")).is_some());
    if own.here() != here {
        send.push(Command::Guest { who, here: own.here() });
    }
    let walk = own.vector("right", "ahead");
    send.push(Command::Act { who, x: walk.x, y: walk.y, jump: own.held("jump") });
    send.extend(Gaze::read(&self.world, &own).map(Command::Look));
}
let input = &input.player(1);
send.extend(Gaze::read(&self.world, input).map(Command::Look));
// In `ui`:
for (hero, player) in self.world.all::<Player>() {
    ui.in_view(player.number, |ui| {
        let high = self.world.global(hero).origin.y;
        ui.anchor(Anchor::BottomLeft).id("high").panel(|ui| ui.label(format!("{high:.1} m up")));
    });
}
```

- **The interface.** `ui.in_view(2, ..)` takes the view of player 2 for the window, also for an `anchor` or a `modal`, and
  only they can use what is in it. What is described outside of it lies over the whole window, such as the score.
  `draw` is called once for each view, and `frame.player` says whose it is.
- **Who aims where.** `View::of_player` and `Eye::of_player` are the camera of one player, and `Gaze` turns only theirs.
  `input.player(2).ray()` goes through their view.
- **Who is hit, and who talks.** `View::players` are the numbers of all who have a view, and
  `step.rumble(0.5, 0.2).player = Some(who)` is for one of them. The pieces `feel/hit` and `system/dialogue` do so by
  themselves.
- **A scene for all.** A camera without a `player` and with a higher `priority` than theirs has the whole window, until it
  is gone. With three players one whose priority is not higher, for example a map from above, is seen in the last
  quarter.
- **What is heard.** Each sound comes once, as the nearest of the players hears it.
- **A large world.** On a [map](../../crates/game/Maps.md) each player with `anchor = {}` has the cells around them, and
  fog and shadows of a view reach as far as its own.
- **The critic.** It judges the view of each player. Without a script it plays alone for the first half, and then lets a
  second one come in with the action of `input.join`, or earlier if a lobby closes. A script of your own says itself who comes:
  `agentengine critic "step 30; press 'player 2 jump'; step 120"`.
- **What it costs.** All pixels together are as many as before, but shapes, shadows and choosing what is drawn come once
  for each view. In a finished racing game at 1080p on an Apple M5 Pro one view takes the card 4 ms and the processor
  1.2 ms, two take 7 and 3.6 ms, and four take 11 and 6 ms. `agentengine stats` tells it for yours. If it is too much,
  a shorter `shadow_distance` or a smaller `render_height` of the sky helps.

A flat game does the same with `camera2.player`. Such a camera has no `priority`: for a scene for all, set `active` of
those of the players to false. To keep two players in one picture instead: `agentengine recipes
camera-two-players`.

```sh
agentengine run "step 30; press space; step 2; press 'player 2 jump'; step 40; expect world/player-2/player/number == 2; axis 'player 1 ahead' 1; axis 'player 2 ahead' -1; step 60; expect world/player/transform/position/z < 4; expect world/player-2/transform/position/z > 8; shot; release 'player 2'; step 2; expect world/player-2 gone"
```
