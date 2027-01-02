# How do two people play with a gamepad each, or one with the keyboard?

<!-- world: flat -->
<!-- words: two gamepads, two controllers, second gamepad, second controller, press A to join, join in, drop in, drop out, lobby, couch co-op, local co-op, player slot, seat, disconnected, battery, reconnect, PlayerInputManager, PlayerInput, device id -->

`input.join("jump", 2)` gives whoever presses that action a place: the first one is player 1, the next one player 2. A
gamepad is one person, and the keyboard with the mouse is one too. `input.player(2)` then has the same methods as
`input`, and the same names, for what this person does. All share one set of bindings. Until somebody has a place, player
1 is everybody, so one person alone just plays.

```toml
[entities.player-2]
at = [5, 3]
character2 = { corner = 0.25, gravity = 42 }
shape2 = { form.capsule = { radius = 0.36, height = 0.96 }, fill = "#4d8de8", layer = 2 }
solid = {}
sounds = {}
second = { speed = 7, jump = 16 }
```

```rust
// At the end of `src/state.rs`:
/// Whom the second player moves.
#[derive(Clone, Reflect, Component)]
pub struct Second {
    pub speed: f32,
    pub jump: f32,
}
// In `types`:
types.add::<Second>();
// In `struct State`:
/// Somebody plays the blue one, and their gamepad is there.
pub second: bool,
// In `Ok(Self { .. })` of `new`:
second: false,
// In `enum Command`:
Second { here: bool, walk: f32, jump: bool },
// In place of `let walk = input.axis("right");`:
input.join("jump", 2);
let second = input.player(2);
send.push(Command::Second { here: second.here(), walk: second.axis("right"), jump: second.pressed("jump") });
let walk = input.player(1).axis("right");
// In place of `if input.held("jump") {`:
if input.player(1).held("jump") {
    send.push(Command::Jump);
}
// In `step`, with the other commands:
Command::Second { here, walk, jump } => {
    if *here && !self.second {
        step.rumble(0.5, 0.2).player = Some(2); // Only theirs.
    }
    self.second = *here;
    self.world.each::<(&Second, &mut Character2)>(|_, (second, character)| {
        character.walk.x = walk.clamp(-1., 1.) * second.speed;
        if *jump {
            character.jump = second.jump;
        }
    });
}
// In `ui`:
if !self.second {
    ui.anchor(Anchor::TopRight).id("join").panel(|ui| ui.label("Press jump to join: first red, then blue"));
}
```

A place belongs to a person, and is in no saved game. When a battery dies, `here()` is false and what was held comes up.
The same gamepad has its place again as soon as it is back, and nobody moves up meanwhile. Only two of the same model
that go away together can come back exchanged. If somebody takes another gamepad, their press of `jump` gives them the
place of whoever is away. `input.leave(2)` frees it. The press that gives somebody a place never reaches a menu, so call
`input.join` only where people come in, and not on a title page whose `Play` is the first press. `input.pressed("menu")`
is still a press of anybody, and anybody can use a menu, unless the game gives it to one of them: `agentengine recipes
menu-of-one-player`.

In a script `player 2` stands before a name, for a player without a gamepad, and `release 'player 2'` is the battery
that dies. `player 3` always means the place 3. What another gamepad gets, such as the place of whoever is away, is
tried with `press 'new pad south'`. Keys have no player before them: `press space` is whoever is at the keyboard. For
hints `ui.grip().player(2)` knows the buttons, as does `player: Some(2)` of the piece `ui/prompts`. Two people at one
keyboard are in `agentengine recipes two-players`, and `agentengine recipes camera-two-players` keeps both in the
picture. A view for each of them is `agentengine recipes split-screen`.

```sh
agentengine run "hold d; step 5; release d; expect world/player/transform2/position/x > 3; press space; step 30; expect second == false; press 'player 2 jump'; expect second == true; step 60; axis 'player 1 right' -1; axis 'player 2 right' 1; step 20; expect world/player/transform2/position/x < 3; expect world/player-2/transform2/position/x > 6; controls; release 'player 2'; step 2; expect second == false; hold 'player 2'; step 2; expect second == true; shot"
```
