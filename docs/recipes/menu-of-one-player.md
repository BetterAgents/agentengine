# How do several people choose at the same time, each in a menu of their own?

<!-- world: flat -->
<!-- words: character select, choose a character, colour select, lobby, ready up, two menus at once, each player their own menu, menu for one player, split focus, MultiplayerEventSystem, InputSystemUIInputModule, couch co-op, local multiplayer, who paused, only player 2 -->

`ui.for_player(2, |ui| ..)` gives what it describes to player 2, by the place that `input.join` gave them. Only their
gamepad or keyboard moves the focus there, presses and goes back, and each player has a focus of their own. So four
pages can stand side by side. `ui.back()`, `ui.device()` and `ui.grip()` in it are theirs too, and so the piece
`ui/prompts` shows the buttons of their gamepad. The mouse is in the hands of whoever has the keyboard. If nobody has it,
it can use all pages.

```rust
// In `struct State`:
/// What each of the two has chosen, and who is done.
pub colors: [usize; 2],
pub ready: [bool; 2],
// In `Ok(Self { .. })` of `new`:
colors: [0, 1],
ready: [false; 2],
// In `enum Command`:
Color { who: usize, color: usize },
Ready { who: usize, ready: bool },
// In `step`, with the other commands:
Command::Color { who, color } => self.colors[*who - 1] = *color,
Command::Ready { who, ready } => self.ready[*who - 1] = *ready,
// In `controls`:
input.join("jump", 2);
// In `ui`:
if self.ready != [true; 2] {
    ui.anchor(Anchor::Center).id("lobby").row(|ui| {
        for who in 1..=2 {
            ui.for_player(who, |ui| {
                ui.id(format!("player-{who}")).width(260).panel(|ui| {
                    if ui.whose() == 0 {
                        ui.label("Press jump to join");
                        return;
                    }
                    let (mut color, mut ready) = (self.colors[who - 1], self.ready[who - 1]);
                    if ui.dropdown("Colour", &mut color, &["Red", "Blue", "Green"]).changed() {
                        send.push(Command::Color { who, color });
                    }
                    if ui.toggle("Ready", &mut ready).changed() {
                        send.push(Command::Ready { who, ready });
                    }
                    if ui.back() {
                        send.push(Command::Ready { who, ready: false });
                    }
                });
            });
        }
    });
}
```

`ui.whose()` is the player who has the page, or 0 if anybody can use it. That is so before they have come in, and while
their gamepad is away. Then the mouse can press in it, and whoever has no page of their own open. So a pause whose player
has gone is closed by the others. When they are back it is theirs again.

A pause that only one may close is the same: keep who has pressed it, by `input.player(who).pressed("pause")`, and
describe the page in `ui.for_player(self.paused, ..)`. The menus of `system/menus` do this by themselves. A `modal` in
it lies over the pages that are for anybody, and over no page of another player: leave those out while it is open.

In a script `press 'player 2 pad down'` moves in the page of player 2 alone, and `act 'player 2 player-2/ready' click`
is refused where that player could not press it. `agentengine ui` says behind each widget whose it is.

```sh
agentengine run "press 'player 1 pad south'; step 2; press 'player 2 pad south'; step 2; press 'player 2 pad right'; step 2; expect colors == [0, 2]; press 'player 1 pad right'; press 'player 2 pad down'; step 2; expect colors == [1, 2]; shot; press 'player 2 pad south'; step 2; expect ready == [false, true]; act 'player 1 player-1/ready' click; step 2; expect ready == [true, true]"
```
