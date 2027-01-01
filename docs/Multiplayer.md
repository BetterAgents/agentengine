# Multiplayer over peer connections

## Start with a game

```sh
agentengine new glow --multiplayer
cd glow
agentengine describe net
agentengine net test --rtt-ms 100 "step 24; peer 2 hold d; step 60; peer 2 release d; step 30; peer 2 expect score == 1; net check"
```

The [3D](../kits/start/beacons/game/src/state.rs) and [2D](../kits/start/beacons-flat/game/src/state.rs)
starters share a [movement function](../kits/move/glide/src/glide.rs) and [room menu](../kits/ui/room/src/room.rs).
Use `--flat` for 2D. The guest can see its pilot move one tick after pressing a key. The point only counts
when the host confirms the touch. Try the [prediction comparison](recipes/prediction.md) or follow the
[conversion recipe](recipes/multiplayer.md) to add this to an existing game.

Open two copies with `cargo run`. On **This computer**, choose **Host a room** in the first, **Copy invite**,
then **Join from clipboard** in the second. Each guest needs a fresh private invitation within two minutes.
**Revoke** cancels unused invitations. Escape or a gamepad's back button moves focus to the room controls.
The game goes on meanwhile. Leaving as host ends the match for everyone. **Play solo** opens no connection, and there the
game waits while Escape shows the controls.
A room has the [mods](Mods.md#in-a-room) of its host. Each guest needs the same files of them, and their code runs at the
host alone.

For LAN play each player chooses their private interface. Cycling from **This computer** checks the
current interfaces, so you can connect to a LAN with the menu already open. For internet play set
`AGENTENGINE_RELAY` at build time to the same trusted HTTPS iroh relay URL for all players.
Choose the same route at both ends.
**Internet via relay** hides addresses from the other player. **Internet with direct paths** lets the
peers see one another's addresses. Read [the connection requirements](#open-a-live-room) before distributing
a game. Use `cargo run -- --export dist` to keep gameplay networking and remove development commands.

## Test a room in one process

Enable `multiplayer` on the `agentengine-game` dependency. In a test, `NetPlay` creates a host (player 1)
and independent guests. It needs no window, GPU or sockets. Implement [`Multiplayer`](../crates/game/src/net.rs)
beside `Game`. Only the host runs the rules. Even the host's player supplies input through `input`, in place
of `Game::controls`. The host turns each input into a command with the sender it knows.

```rust
use agentengine_game::prelude::*;

#[derive(Clone, Default, Reflect)]
struct Line { x: [i32; 2] }

#[derive(Clone, Reflect)]
struct Move { player: net::PeerId, dx: i8 }

impl Game for Line {
    const NAME: &'static str = "line";
    type Command = Move;
    fn new(_: &mut Start) -> Result<Self> { Ok(Self::default()) }
    fn step(&mut self, step: &mut Step<Move>) {
        for m in step.commands {
            if let Some(x) = self.x.get_mut((m.player - 1) as usize) {
                *x += i32::from(m.dx);
            }
        }
    }
}

impl Multiplayer for Line {
    type Input = i8;
    type View = [i32; 2];
    fn input(&self, _: net::PeerId, keys: &Controls) -> i8 {
        i8::from(keys.held("right")) - i8::from(keys.held("left"))
    }
    fn validate(dx: &i8) -> Result {
        if (-1..=1).contains(dx) { Ok(()) }
        else { Err(Fault::new("bad direction").fix("send -1, 0 or 1")) }
    }
    fn command(player: net::PeerId, dx: i8) -> Move { Move { player, dx } }
    fn view_for(&self, _: net::PeerId) -> Self::View { self.x }
    fn apply(&mut self, _: net::PeerId, view: Self::View) -> Result { self.x = view; Ok(()) }
}

# fn main() -> Result {
let mut room = NetPlay::<Line>::new(7, 2)?;
room.hold(1, "left")?.hold(2, "right")?.step(60)?;
room.release(1, "left")?.release(2, "right")?.step(1)?;
assert_eq!(room.peer(2)?.game().x, [-60, 60]);
room.check()?;
# Ok(()) }
```

- Use `net::message!` for several [typed fields](../crates/net). For player-specific state, return only
  what that player may see. After `apply`, reading `view_for` from the guest must give back the same view.
  Implement `replica` to start the guest separately. `joined` supplies an optional command before any moves.
- `NetPlay::<Line>::with(7, 2, net::Network::rtt(100))?` gives each direction 50 ms of delay. Set
  `to_host` and `to_guest` on the network for separate `delay_ms`, `jitter_ms`, `loss` and `duplicate`.
  The last two are probabilities from 0 to 1. Use `room.link` to change them mid-test. An input packet
  includes the two preceding samples. `missing` supplies the fallback if all copies miss the deadline.
- `room.peer(2)?.value("x/1")?` reads a path. `room.stats(2)?` gives the last confirmed tick and traffic.
  `room.until(2, 90, |g| g.x[1] > 0)?` steps everyone. Only `room.shot(2, "guest.png")?` needs a GPU.
- `room.record("tests/room.replay")?` saves the host's commands for ordinary playback. `room.check()?`
  verifies every host hash. The harness also checks each guest view when its packet arrives. This allows
  a delayed guest to trail the host without a false failure.

## Run a room from the command line

Start a game that implements `Multiplayer` with `net::run::<State>()` or `net::lobby::<State>(...)`. Keep the
`remote` feature in the development build for the commands below. One short-lived process reads the
test on standard input, with no development socket and no live network. The ordinary game commands
still work. The Rust harness also works without `remote`.

```sh
agentengine describe net
agentengine net test --players 2 --seed 7 --rtt-ms 100 --loss 0.05 \
  "peer 2 hold right; step 60; peer 2 release right; step 30; net stats; net check"
agentengine net test --seed 7 --jitter-ms 15 --duplicate 0.2 --trace .x/guest.net \
  "step 30; peer 2 link --loss 1; step 60; peer 2 link --rtt-ms 100; step 30; net check"
agentengine net replay .x/guest.net
```

`describe net` lists input and view types, ownership, delivery, limits, prefabs, fields, requests,
events and prediction. A script can also be a file or `-` for stdin. Steps run in order and everyone
stands still until `step` or `until`. Use `--json` for structured output.

| Step | What happens |
| --- | --- |
| `step 60`, `back 10` | Advance everyone, or reconstruct the room just after an earlier tick. Later inputs and pending deliveries from the abandoned branch disappear. |
| `peer 2 hold right`, `peer 2 release right`, `peer 2 press space`, `peer 2 axis walk 0.5` | Change just one player's controls. The host is peer 1. |
| `peer 2 state x/1`, `peer 2 shot .x/guest.png` | Read state or render a guest's picture. A picture needs a graphics card. |
| `peer 2 until x/1 >= 10 --max 120`, `peer 1 expect x/1 == 10` | Wait for a condition, or check it immediately. Use paths from your own game. |
| `peer 2 predict off`, `peer 2 predict on` | Compare the same controller with and without local prediction. |
| `peer 2 link --up-ms 30 --down-ms 70 --loss 0.01` | Replace conditions on this link. Unspecified values return to zero and queued packets keep their times. |
| `peer 2 speak`, `peer 2 speak off` | Hold the talk key of the game, with a generated voice as the microphone, or take both away. Needs the feature `voice` and `settings.voice.on`. |
| `peer 1 hears 2 --max 30`, `peer 3 hears 2 --not` | Whether speech of player 2 was audible here in the last 200 ms, how loud, and how many packets the host sent on. `--not` wants 200 ms in which the host had the speech and would send none of it here, or nothing on its way after `speak off`. Four louder speakers are no reason for it. `--max` waits for either so many ticks. |
| `peer 2 leave`, `join`, `join --rtt-ms 50` | Remove a peer or add one with a fresh id. A plain join takes the initial settings. |
| `net stats`, `peer 2 stats` | Read the configured delay and jitter, traffic in both directions, queue sizes, substitutions, prediction, corrections and presentation. |
| `net check`, `record .x/host.replay` | Verify the host against every recorded hash, or save the recording for `agentengine replay`. |
| `peer 3 trace .x/third.net` | Save this guest from the beginning. The shorthand `--trace FILE.net` selects guest 2. |

Output files must be new. A script allows 4,096 operations and 36,000 ticks including rewinds. Each
delivered field is compared with its original bytes after decoding, before prediction and smoothing.
A guest trace records the seed, setup and control changes followed by at most 8 MiB of tick records.
Each includes the guest's input packet, scheduled and delivered packet hashes, losses, the host's input
decision, confirmed and predicted times, visible field hashes and display offsets. In Rust use
`room.trace(2)?` before stepping and read `room.frames()`. The CLI replay rebuilds from controls
and reports the first different peer, tick and field when available. Only control changes are accepted
from a recording. Replaying a guest never repeats screenshots or writes a host recording.

With MCP, call `look` with `{"what":"describe","name":"net"}`. Call `test` with
`{"net":"peer 2 hold right; step 60; net check","players":2,"seed":7,"rtt_ms":100,"loss":0.05}`
or with `{"net_replay":".x/guest.net"}`. The same script and peer selectors work in either interface.

## Stream a map for each player

Open the [same map](../crates/game/Maps.md) in `Game::new` and
`Multiplayer::replica`. Both return it through `Game::map` and
`Game::map_mut`. The initial view checks the map's file hash. Files,
cell schedules and changes to scenery stay on each machine.

Give each player a root with `agentengine_game::scene::Anchor` and
`net::Owner(peer)` on joining. Remove it on leaving. The host advances
the map before every game step, so a new player starts requesting cells
on the tick after joining. A guest follows only its own player, even if
other visible players also carry anchors. Explicit holds still apply.

With replicated roots, give the player an anchor in the local prefab or
in `Multiplayer::present`. With a custom absolute view, update a local
marker from that view and return it from `Multiplayer::map_anchor`.
On joining, the guest finishes the first set of local cells as soon as
the marker is available. Later updates advance one local map tick per
presentation, even across dropped snapshots. Guest scenery never runs
`Game::step` or replays the history of the host.

Keep file scenery static. A network marker on a file entity would create
two copies, so a room does not begin with it, and one that runs leaves
the entity out and says so once in the log of the host. The same holds
for a root with the markers of two kinds. Spawn changing objects separately on
the host and replicate just the fields the player may see. Use an absolute
view for small changes such as whether a door is open. Streaming edited
files, saved worlds or arbitrary cell changes over the connection is
unsupported.

## Replicate part of a world

Register marker components in `Multiplayer::network`. When the host adds a marker to a root, every guest
allowed to see it creates a local copy. `entity` starts with an empty entity. `prefab` fills it from a
local prefab first. Give `Game` both world accessors. Build static scenery in `replica`, leaving creation
of marked roots to the host. A game can use `type View = ();` if the fields below cover everything.

```rust
# use agentengine_game::prelude::*;
#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
net::message! {
    #[derive(Clone, Reflect, Component)]
    struct Health { points: u16 }
}
net::message! { struct Use { target: net::NetId } }
net::message! { struct Used { times: u16 } }
# #[derive(Clone, Reflect)] struct Round { shown: u16 }
# #[derive(Clone, Reflect)] enum Command { Use(Entity), Wait }
# impl Game for Round {
#     const NAME: &str = "round";
#     type Command = Command;
#     fn new(_: &mut Start) -> Result<Self> { Ok(Self { shown: 0 }) }
#     fn step(&mut self, _: &mut Step<Command>) {}
# }
# impl Multiplayer for Round {
#   type Input = ();
#   type View = ();
#   fn input(&self, _: net::PeerId, _: &Controls) {}
#   fn view_for(&self, _: net::PeerId) {}
#   fn apply(&mut self, _: net::PeerId, _: ()) -> Result { Ok(()) }
#   fn command(_: net::PeerId, _: ()) -> Command { Command::Wait }
    fn network(plan: &mut net::Plan<Self>) {
        plan.prefab::<Pawn>("pawn").on_change::<Health>().sample::<Transform>();
        plan.request::<Use>(|_, sender, request| Ok(Command::Use(sender.owned(request.target)?)));
        plan.event::<Used>(|game, cue| game.shown = cue.times);
    }
# }
# fn main() -> Result { assert!(net::Plan::<Round>::of()?.describe().contains("health")); Ok(()) }
```

- Add `net::Owner(peer)` to a driven root. Its owner is sent automatically. A change of owner invalidates
  buffered input and outstanding requests from the previous control grant. `visible` filters a whole root
  before it is encoded. `owner_only` sends a field only to that owner and clears it on transfer.
- `on_spawn` initializes a field once per visible lifetime. `on_change` sends reliable changes, including
  removals. `sample` sends absolute values every third tick, within a budget of eight 1,000-byte packets per
  guest, nine while a figure falls, and fewer while the link still has earlier ones to send. The owner comes
  first, then roots waiting longest. [What stands](#when-there-is-much-to-see) goes seldom.
  `step.cut(entity)` sends a discontinuity reliably.
- `speech()` sends what the root says with `step.say`. Its guests hear the voice and see the mouth move, also when they
  join in the middle of a word. The root of a guest needs no figure for the voice.
- Use `reference::<Target>(|t| t.0, Target)` for a component holding an `Option<Entity>`. A hidden target
  becomes `None`, and so does one that [comes later](#when-there-is-much-to-see). Never `unwrap` it on a guest.
  Cycles work because all visible roots are created before any references are resolved.
  Use `room.id(host_entity)` for the network number and `room.entity(peer, number)` for a local handle.
- `room.request(2, Use { target })?` gives the request number. `room.receipt(2, number)` reports pending,
  admitted as a command, or refused. `sender.entity` requires visibility. `sender.owned` also checks control.
  Check gameplay rules again in the step, after earlier commands. Use `step.event(net::Audience::Seeing(e),
  Used { times: 1 })` for a confirmed effect on guests. `One(peer)` and `All` are also available.
- A reliable frame holds at most 64 KiB, and a guest sees at most 1,024 roots. Requests and events each carry
  up to 4 KiB, with 32 per tick. A simulated stream queues up to 256 frames or 256 KiB. Inspect the pending
  bytes with `room.stats(2)?` and the schema with `room.describe()`.
- `room.join(net::Network::default())?` returns a fresh player number and applies a baseline immediately.
  The host steps the join next. `room.leave(peer)?` clears that connection. A leave before the first step
  produces no membership commands. Run `room.check()?` after exercising either case.

- Ground of [`blocks`](../crates/game/Blocks.md#in-a-room) needs no line in the plan: each guest gets what is dug and built.

### When there is much to see

No size of the world sends a guest away. What does not fit comes later or is left out, and the log of the host says so.
A guest whose game stands still for a moment holds the host back. A guest that takes nothing for ten seconds is gone.
A thin link alone sends nobody away: [this was measured](#voice-chat) down to 300 kbit/s. But when a root appears and
another one goes in every tick, as with many shots or drops, a guest at 600 kbit/s never has the state that a view
belongs to, and is gone after ten seconds too. At 1,300 kbit/s it stays.

- A guest sees up to 1,024 roots. Of more it sees its own, those they name with a `reference`, are joined or attached to
  or stand on, the roots of other players, kinds with `always()`, those without a place, and then the nearest. Of too
  many players the nearest count as well. If its own roots alone are too many, the one with the motor comes first. A
  root that only names one of the player goes by its distance. The host chooses again four times a second. A root that
  the guest sees counts as a fifth nearer, so nothing flickers at the edge.
- The distance goes to the edge of the box around the colliders and models of a root and of the parts that hang on it.
  The box is made once and does not follow later changes of the parts. A root with neither, or with a collider from a
  named model alone, counts as a point at its origin. So does every root in a room with at most 1,024 of them, where
  the distance only orders what waits.
- Somebody who joins has no figure yet. Until then the distance goes to `map_anchor`, or the oldest roots come first.
  Who loses the figure still sees what was around it.
- `visible` still decides what a guest may see. Use it for secrets and for what nobody needs from afar.
- One tick sends up to 64 KiB of changes. The rest waits, and the nearest go first. What has waited gets 8 KiB a tick.
  While the link is busy, with a datagram or more that waits, a tick sends up to 8 KiB, and what has waited gets 2 KiB
  of it four times a second. Then at most 16 KiB of changes stand before the next event, and while any stand there,
  the samples take about half of what the link has taken lately. The own roots go first, then what has waited longest.
  There a root of another player counts as a minute older, so it goes before nearly everything and yet keeps nobody
  waiting for ever. A larger root goes alone. A guest gets the newest state, not each step to it.
- What the link carries in two round trips may be on its way to a guest, from 32 to 256 KiB. An event stands behind no
  more. The guest measures this and starts with 32 KiB, so the first large changes can come two round trips later. After
  that an event needs no longer than its way, measured with up to 20 kB in every tick at 150 ms. When a link fell to
  600 kbit/s in the middle of a game, an event took up to 1.5 s with 5 kB of changes in every tick, and up to 8 s with 84 kB.
  About 3 and 9 seconds after the change it was 1 s again, and the guest stayed.
- Each root arrives whole. But two that change in the same tick can arrive in different ticks when that tick is too
  large. If a thing goes from one chest into another, a guest can see it in both or in neither for a while, and then in
  exactly one. Keep what must agree in one root.
- A reference is `None` until its target has come. When a target goes and the change of the reference has to wait, the
  handle names an entity that the world no longer contains.
- A root goes in each sample as long as a sampled field of it changes. After that its last place goes again 3, 6, 9,
  15, 27, 51 and 99 ticks later, and then every 1.8 seconds. So if a guest has heard nothing for half a second, it has the
  right place about half a second later. The root with the motor of the guest always goes. A place that changes in every
  tick never rests, so let a body sleep, and do not write tiny movements into the `Transform` for the picture.
  20 roots of which one moves take 3.8 kB a second to each guest, and 24 kB if all move.
- When not all roots fit into the samples, the own roots go first, but in at most half of the space. What a player owns
  beyond that takes turns with all others. Then come the roots of other players and then what has moved. The last place
  of what stops goes twice more before the others, and a part of each sample is for the roots that have waited
  longest. In a test with 1,024 roots of which 400 move, each that stands is confirmed again within 2 seconds.
- The host logs a warning at four fifths of a limit, when roots are left out, and when something has waited for more
  than five seconds. It names the kind that takes the most, and says it again only after a calm time.
  `room.stats(2)?` and `net stats` show `waiting_roots` and `left_out` for each guest.
- One root with more than 64 KiB of fields never arrives. The host names its kind.
- A number that is not finite cannot be sent, and neither can the sampled fields of one root if they need more than one
  packet. Then nobody has to leave. Guests keep what they last heard of these fields, and who joins does not get the
  root. The host names the root and the field once, and the root goes again as soon as the value is right.

QUIC sends datagrams before the reliable stream, so what waits hardly delays [voice](#voice-chat).

### Figures of others

Animate a figure on the host as in a game for one, and do nothing else. Every guest sees the others stand, walk,
turn, jump and wave. This works for the `Animator` on a replicated root, or on the first of its children that has one.
Give the guest the same prefab, with the same model, clips and graph, and sample the `Transform` of the root.

- In each update a guest works out from the places that it shows how fast the figure goes and turns. It sets `speed`, and
  `ahead`, `side`, `rising` and `turning` if the graph says `"told"`. Then it lets the clips go on. Root motion moves
  nobody on a guest, because the place comes from the host.
- `speed` is in metres per second, whatever the game sets on the host. So use that there too. With a measure such as 0 to
  1 a guest shows the wrong clip.
- The host sends the rest reliably and only when it changes: `grounded` and `crouched` if the graph has them, the state
  and the layers, up to 32 at once and with names of up to 256 bytes. Standing and walking at any speed cost nothing if
  one state blends them. With a state for each, every change between them is sent. The changes count and wait like those
  of the registered fields.
- A figure that leaves the ground is told after 8 ticks, with the tick in which that was. Whoever is back by then, as
  after a bump, costs nothing. What else begins in these ticks can show up to 7 ticks early.
- The host decides when a figure leaves the state that the host shows. Whoever joins late sees a wave from its middle.
  Which foot is in front can differ. If a change comes late, the figure fades from now on into the state where it is by
  then, within 0.2 seconds if the change has no fade. An arm that is up by then rises faster than on the host.
- **After a break in the line a figure jumps to its new place.** It stays where it was last seen, and with the next
  packet it is where the host has it. After one second without a packet somebody who walks jumped 1.3 m, and a body that
  falls or gets up 1.0 to 1.6 m. After 0.3 seconds it was 0.2 to 0.5 m.
- The own figure takes its speed from the predicted place, and with `plan.character` also the ground, so it runs and
  jumps at once. Its layers, and states that depend on what only the host knows, come after a round trip. To show a wave
  at once, begin it in `plan.cue`. The guest does not begin it again when the host confirms it, unless the
  game begins three within one round trip.
- A game can begin a clip in `Multiplayer::present`, and the walk goes on below it. If the game itself writes the times
  of the clips, the engine leaves that figure alone in this update, and takes it back in the first one without a change.
  `inspect` lists under `figures` who moves the clips of each, `engine` or `game`.
- Remove code that moves the clips on a guest by the way that a figure goes. The engine does it now. When such a figure
  stands, that code changes nothing, so the engine takes over and the clip runs on in place.
- A fall goes before all this until the figure has risen.

These stay on the host: sounds and events of the clips, `aim` and the parameters of the game, pauses, the sway after a
blow, and hands that reach or hold. To let guests hear steps, send an event. A figure that stands on a moving platform
walks on a guest, because its place moves. Further figures below one root get its speed, and their graph does the rest. A
figure that only the guest has, such as one of the scenery, stands still. In a state with
[`match`](../crates/animation/Matching.md#limits) a guest chooses the frame of the recording itself, by how it sees the
figure go and turn. So a foot can be at another point of the step than on the host.

**A guest plants no feet.** `feet = {}` puts them onto slopes and stairs only on the host, in `step.physics`. A guest runs
no step, and its physics does not hold the ground. On level ground nobody sees it. On a slope of 15 degrees the soles are
2.5 to 3.1 cm in or above the ground, and the hips 3 cm higher than on the host. With `feet.stay` no foot is held either,
and a figure from recordings shows its head and hips up to 13 cm higher for 0.4 seconds after it sets off.

### Figures that go limp

Call `step.limp(...)` on the host and do nothing else. Every guest sees the same body fall, and somebody who
joins later sees it lie in the same place. This works for the animator on a replicated root and on any part of
its prefab, one figure for each root.

- Give the guest the same prefab, with the same model, clips and `[doll]` graph. Without them it logs what is
  missing, shows no fall and stays in the room.
- A guest creates no limbs and needs no physics for this. The host sends 20 poses a second with the samples of the
  root while the body moves, then the last one reliably. For a figure of 24 limbs that adds less than 2 kB a second
  to what its root costs anyway. A body that sleeps adds nothing.
- The poses of other players' figures share one packet a sample. When more than about ten move at once, each gets
  its pose less often. On a thin link their poses and the places of other roots become rarer in turn. The own figure
  and its fall keep coming. Roots that sample hundreds of bytes wait longer while something falls.
- The fall is not predicted, not even for the player who owns the figure, who sees it as late as every other guest
  does. Prediction stays paused until the figure stands again.
- Guests also see the figure get up, because the host sends its pose until it has risen. Then a guest goes over to its
  own clips within 0.15 seconds. They have gone on below the fall.
- Only the limbs of the doll follow the host. Other bones, such as fingers, keep the pose of the guest.
- Without a character on the root, a part stands up where it fell. Somebody who joins after that sees it where the
  prefab has it, because only the root has a place on the network. So does a guest whose connection stalls through the
  whole fall.
- Somebody who joins gets the lying bodies in the first frame of 64 KiB, in a test 219 of them with 24 limbs. More come
  in the ticks after it.
- A root with more than 888 bytes of sampled fields has no room for a pose. Its figure goes from the start of the fall
  to the pose at rest at once.

## Open a live room

For a standard window, add `ui/room` and call
`agentengine_game::net::lobby::<state::State>(option_env!("AGENTENGINE_RELAY"), kit::room::draw)` from
`main`. The optional relay address is read when Cargo builds the game. Keep invitations and relay credentials
out of the executable.

For a custom lobby, pass a function drawing `&net::Lobby` with `&mut Ui` and returning
`Option<net::LobbyAction>`. Use `ui.no_focus()` for visible in-game controls so the game still gets movement
keys. The engine owns the pending join, clipboard and sessions. A room has the settings and keys of its player, and
[what they change in it stays](Player.md#in-a-room). For full control over connection management, use `Room` directly
as below. Such a room begins with a new player, whose settings end with it.

Enable `p2p` on `agentengine-game`. This includes `multiplayer`. Keep the game's normal `Game` and
`Multiplayer` implementations. Only hosting and joining start network workers. Use `Route::local()`
for two processes on this machine. Each LAN participant selects their own private interface with
`Route::Lan(ip)`. Share a fresh invitation privately with each guest.

```no_run
# #[cfg(feature="p2p")]
# mod example {
use agentengine_game::prelude::*;
use std::time::Duration;

fn host<G: Multiplayer>(share: impl FnOnce(&str) -> Result) -> Result {
    let room = net::Room::<G>::host(7, net::Route::local())?;
    let mut send = Some(share);
    room.headless(|room| {
        if room.connection.can_invite() && let Some(send) = send.take() {
            let invitation = room.connection.invite(Duration::from_secs(120))?;
            send(invitation.text())?;
        }
        Ok(true)
    })
}

fn guest<G: Multiplayer>(private_text: &str) -> Result<net::Joining<G>> {
    let pass = net::Invitation::parse(private_text)?;
    net::Room::<G>::join(net::Route::local(), &pass)
}
# }
```

- For a playing host use `room.window()?`. Use `Multiplayer::local` for menu actions such as copying an
  invitation, requesting an action and leaving. It runs once per local update, receives the commands
  from the UI and can call `connection.request(value)?`. The default refuses unregistered UI actions.
  Keep this handle and the invitation out of the simulation, logs, command line, files and recordings.
  Each invitation expires in at most ten minutes. `connection.revoke()?` cancels unused invitations.
- For an unattended authority use `Room::host_in(folder, seed, scene, route, false)` and `headless`.
  No local pawn is spawned. The host still occupies number 1. The callback can stop the loop by
  returning `Ok(false)`. In a custom fixed-rate loop call `room.step()?` until it returns false.
  On the host, `room.record()?` starts a recording and `room.finish()?` returns an ordinary offline replay.
- On a guest, `room.tick()` gives the last confirmed host tick. Two successive reads can give the same
  number or skip several ticks. The `headless` callback can also run between batches of updates. To fire
  an action once, check `room.tick().0 >= target` and remember when it fires. For exact local input timing,
  count calls to `room.step()?` in your own fixed-rate loop.
- While connecting call `joining.poll()?` once per update. When it returns `Some(room)`, use that room.
  Dropping a pending join cancels it. The guest never starts its own authoritative game. The host
  supplies the seed and assigns a new player number on every admission, including after a disconnect.
  Use `Room::join_in` to specify the matching game folder and starting scene.
- `connection.local()`, `roster()`, `change()`, `is_mine(world, entity)`, `id(entity)` and
  `entity(number)` work without reading the wire. On a guest use `stats(net::HOST)?`, on a host
  `stats(guest)?`. The counters separate application bytes from QUIC transport bytes. The latter
  exclude external relay framing. Each connection keeps the 64 most recently arrived datagrams.
  If a game pauses, `stats.route.dropped` counts evictions and `stats.resets` counts times the guest
  had to [restart prediction](Prediction.md#the-tick-contract). Control and baselines use separate
  reliable streams. Use `connection.leave()` to stop, or `room.close()` to wait for the worker to shut
  down outside the tick. Host loss ends the match.
- For internet play configure `Route::Internet { relay, relay_only }` with the same HTTPS relay on
  both machines. **Direct connections expose peer addresses to one another.** Choose `relay_only: true`
  to disable direct candidates on both ends. The relay operator can still see its clients. The
  invitation carries a fingerprint of the configured route and cannot choose another provider.
  There is no default public relay, discovery service or port mapping. Arrange a managed or self-hosted
  relay before distributing an internet game. During a relay outage, `connection.can_invite()` turns false
  and the host menu disables **Copy invite**. Existing direct connections can continue. Relayed players
  can time out and need a fresh invitation. Once the host reconnects to the relay, it can invite guests
  into the same match. Local rooms are independent of the relay.

### Go on with a saved room

`step.save` in a room writes all of its world, for the host alone. In the menu of `net::lobby` these are in
`Lobby::saves`, and `LobbyAction::Continue(place)` hosts one. Games that the player has saved alone are there too, with
`solo`: a room goes on with a copy, and the game alone keeps its own. Without the menu use `room.save_bytes()?` and
`Room::host_from(folder, &bytes, scene, route, play)`.

A player has a new number each time they join, so a character that belongs to a number is lost when they leave. Implement
`joined_as` in place of `joined`: it also says `Who` it is, which stays the same in this world. Keep what belongs to
them under it:

```rust
use agentengine_game::{net::{PeerId, Who}, prelude::*};
use std::collections::BTreeMap;

#[derive(Clone, Default, Reflect)]
struct Camp { coins: BTreeMap<Who, u32>, here: BTreeMap<PeerId, Who> }

impl Camp {
    // `Multiplayer::joined_as(peer, who)` sends the command that leads here, and `left(peer)` the other one.
    fn come(&mut self, peer: PeerId, who: Who) {
        self.here.insert(peer, who);
        self.coins.entry(who).or_insert(10);
    }
    fn go(&mut self, peer: PeerId) { self.here.remove(&peer); }
}
```

- When a saved room goes on, `left` is told for everybody who was in it, and then `joined_as` for those who come. Nothing
  is told for a host who is still the same person. A game that was played alone had nobody in it, so its host joins as in
  any room, and `joined_as` must accept a character that is already there.
- Only the host has a `Who`. It is no `Wire`, so it cannot go to a guest in a view or a message. It comes from a key that
  the player has proved, mixed with a random number of this world, so in another world they are somebody else. If the
  saved game goes to a friend, that friend can host it, and everybody is still known.
- The key is in the saves folder of each player. A second copy of the game from the same folder, or a player whose folder
  is lost or damaged, is somebody new. Whoever joins again while the old connection is still open takes its place. In
  a full room they first wait ten seconds, until the old one has ended.
- A game saved in a room by an older engine does not say who was there. The next guests can then get numbers that its
  state still has.
- In a test, `NetPlay::host_from(play, &bytes)?` and `room.join_as(Who(2), network)?` do the same. There the person who
  first came as player 2 is `Who(2)`.

### What must match

Use `Multiplayer::PROTOCOL` to version incompatible changes. The engine adds a number of its own, so a build with an
older engine is refused with a different protocol version. Change `Multiplayer::RULES` when a
movement function, permission check or other simulation rule changes. The engine also compares game
name, tick rate, scene, registered wire schemas, movement settings, table contents and the names and
content hashes of cooked assets. That includes models, collision data, animation and cosmetic files.
The development build cooks into `.x/assets` once when opening a room. The player build reads its pack.
Mods are compared apart from this, by name, version, content and order. The room menu names each difference.
Both peers keep the asset index they compared, including scenes, prefabs and sounds first used later.
Playing a sound cannot start a file watcher during a tick. To use an asset edit, leave and open a new
room with matching content. Ordinary development play keeps live reload.

The number of threads of the physics does not have to match, and neither does its feature `threads`. The engine steps
the physics only on the host. A guest shows what it receives, and for its own character it only asks its physics what is
in the way.

A development peer reads each table file once per admission. A table can refer to a name in a later
file, or select another table. The engine retries pending references as tables load, derives the settings
from the selected values and checks the final references before comparing peers. An invalid edit stops
admission. Removing an override restores the compiled values when opening the next room.
A custom `Reload` table must provide `source()` for player builds. Tables are shared within a process,
so use separate processes when testing different tuning values. Bindings and player progress are local.

[The live adapter](../crates/net/src/peer.rs) authenticates the expected host before sending a
single-use capability. A reserved player receives a bounded baseline on its own stream. The host
queues at most 128 changes or 128 KiB during loading, then replaces a stale baseline at most twice.
Only an acknowledgement for the latest baseline activates the player. The host drains at most
32 requests and 32 input datagrams per guest per tick. [Early inputs](Prediction.md#the-tick-contract)
after a route change share that datagram budget. A stalled connection times out after ten seconds.
Each side leaves out the time in which it stood still itself, for then it could not have heard anybody. The other side
counts it. Opening the endpoint has no limit, and a player can leave meanwhile. A configured relay has ten seconds to
answer, and then the host has as long.
Malformed traffic ends that connection. The same host still runs the other players.

`cargo test -p agentengine-game --features p2p --lib net::` exercises real processes and the simulated
room. `cargo test -p agentengine-net --features relay-tests` starts a temporary TLS relay on loopback.
The latter test checks relay-only privacy and a direct path after relay-assisted connection.
After the relay restarts, the same room admits a guest without UDP while its first guest stays direct.

## Voice chat

Add `"voice"` and `"p2p"` to the features of `agentengine-game` for a live room.
Voice is off by default. In the game's existing `Game::settings`, turn on push to talk.
Here music drops by up to 6 dB while someone is audible. While this player holds the talk key it drops by 12 dB,
which is on by default. See [loudspeakers and headsets](#loudspeakers-and-headsets).

```rust
# use agentengine_game::prelude::*;
fn settings(settings: &mut Settings) {
    settings.voice.on = true;
    settings.voice.duck_db = -6.;
}
```

**Choose a host you trust.** The host receives the speech and chooses who gets it.
The host can hear even a whisper meant for one player. A relay does not change this.
A recipient can make a separate recording.

### Choose the listeners

By default everyone in the room can hear everyone else, at a steady level
(`net::Hears::Plain`). For nearby team chat, implement `Multiplayer::hears`. In this
example the game keeps two maps keyed by `net::PeerId`. One holds team numbers
and the other holds the current entity for each player.

```rust
# use agentengine_game::prelude::*;
# use std::collections::BTreeMap;
# struct Round { teams: BTreeMap<net::PeerId, u8>, players: BTreeMap<net::PeerId, Entity> }
# impl Round {
fn hears(&self, speaker: net::PeerId, listener: net::PeerId) -> net::Hears {
    let Some(team) = self.teams.get(&listener) else { return net::Hears::No };
    if self.teams.get(&speaker) != Some(team) {
        return net::Hears::No;
    }
    self.players.get(&speaker).copied().map_or(net::Hears::No, net::Hears::At)
}
# }
```

The host checks the rule ten times a second of game time and when membership or
permissions change. A closed route stops forwarding packets. A player joining or
leaving can briefly interrupt speech while the new listeners are confirmed.
The listening game uses its own world to place
the speaker. Return `At` for `(listener, listener)` to place the ear too. Otherwise
it follows the map anchor or the listener's single owned root. A missing place,
incompatible dimensions or a distance at or beyond `settings.voice.range` (20 metres
by default) closes a placed route. It opens again at 95 % of that distance. Packets that
the network already has can still arrive after a route closes, and the listener drops them. Walls and doors shape the sound. Use `No` for
privacy, since a sound behind a wall can still be heard.

### Let the player decide

Joining a room opens no microphone. Press **V** to request it. After the notice
appears, **Enter** or **Y** allows capture, **Esc** or **N** keeps the player listening
only. Hold the talk key through the notice, or press it again after accepting. Then macOS asks
as well, once, before the microphone opens. If the key is up by the time of a yes, a notice says that the
next press talks. After a refusal nothing opens, and the fault says where to
change it. Windows and Linux ask nothing: there the microphone gives an error, or only silence. After a
second of silence a notice says so, once for each time the microphone was switched on, and what to check,
as the reason cannot be known.
A game that asks the system itself does so in `settings.voice.permission`, and a release cancels the
request while that returns `false`. Speech can continue for 200 ms after a talk release. If the game stands
still for 1 s, the microphone closes, and push to talk needs a fresh press. With `settings.voice.open = true`, the same deliberate start
enables automatic speech detection until the player leaves or switches windows.
Localize the notice with `settings.voice.notice`. Keep the host warning, the mode
and the answer keys visible.

Use the live `Connection` in `Multiplayer::local` for player controls. Identify a player
with a `PeerId`. A vacant voice slot can be given to somebody else.

| Player action | Call on the connection |
| --- | --- |
| All of these but the headset, ready to use | `agentengine add system/voice` brings a sign over whoever speaks and a list with mute, volume and block. |
| Show a speaking indicator | `room.speaking(peer)` measures audible speech from 0 to 1. |
| Silence one player | `room.mute(peer, true)?` stops reception. Pass `false` to undo it. |
| Set a slider | `room.volume(peer, gain)?` accepts 0 to 2. Zero closes reception. |
| Stop both directions | `room.block(peer, true)?` also remembers the identity in the local profile. Guests rely on the host for other guests' identities. |
| Tell of a headset | `room.headset(on)` removes no echo and leaves the music alone. Call it in every tick, [see below](#loudspeakers-and-headsets). |
| Select a microphone | `room.microphone(Some(name))?` asks again on the next press. `None` selects the source in `settings.voice.from`, or the system default without one. |

When `room.voice()` returns `Some(chat)`, use `chat.consent()` for the prompt state,
`chat.devices()?` on opening the input menu and `chat.state()` for levels and faults.
A dedicated host has no local chat. If the input fails, incoming speech can continue.
Check microphone access, the selected device and its mute switch. For a custom source,
supply a `settings.voice.from` factory. To carry audio through a game's own service, install a
`voice::RoomLine` with `Voice::with_line` on the host and every guest.
Enforce the host's latest `Routes` before
forwarding and clear queued packets on revocation, replacement or departure.

Speech takes 40 ms on top of the network, plus a waiting buffer that follows the jitter and
the buffer of the device. In simulated rooms with 80 ms of delay and 80 ms of jitter for each
leg, a word usually starts after 200 ms between host and guest, and after 270 to 280 ms between
two guests. There, with 5 % loss, 20 of 240 words took longer than 310 ms, at most 380 ms. The first word on such
a line is nearly whole: 94 to 97 % of it is heard.

On a link that is too thin the packets wait before they are sent, and speech waits with them. This was measured for
60 seconds with a relay on one computer that delays by 30 ms, holds 100 ms of packets and drops the rest. The host
spoke, moved 200 roots and sent an event each second. In the last column it also wrote 84 kB of changes in every tick,
which is more than any of these links takes. The age of a view stands for that of speech, which goes the same way:

| Link to the guest | Speech lost | A view arrives after, middle and 99 % | An event, middle and most | An event beside the changes |
| --- | --- | --- | --- | --- |
| 300 kbit/s | 5 to 8 % | 250 and 320 ms | 0.2 and 0.3 s | 3.5 and 4.0 s |
| 600 kbit/s | 2 to 3 % | 170 and 220 ms | 0.15 and 0.3 s | 0.9 and 1.3 s |
| 1,300 kbit/s | 1 to 2 % | 150 and 170 ms | 0.13 and 0.2 s | 0.4 and 0.7 s |
| Free | below 1 % | 50 and 70 ms | 0.07 and 0.07 s | 0.07 and 0.09 s |

Nobody lost the connection.

To hear what a line makes of speech, send a WAV over a simulated one. It needs no device
and no second player, and goes the way of a live room from the cleaning to the mixer:

```sh
agentengine voice --from a.wav --loss 10 --jitter 40 --out heard.wav
agentengine voice --from a.wav --game b.wav    # b.wav plays in the room of the speaker: how much echo is left while nobody speaks?
```

It prints the delay from mouth to ear, what became of the packets and how far the sound is from the
original, beside the same line without faults. `agentengine help voice` has the options.

To test who hears whom in your game, let its players speak in a simulated room. Here player 3 walks away first:

```sh
agentengine net test --players 3 --rtt-ms 100 --jitter-ms 15 --loss 0.05 \
  "peer 3 hold right; step 240; peer 2 speak; peer 1 hears 2 --max 60; step 30; peer 3 hears 2 --not"
```

To check your own devices, `agentengine voice --test` records three seconds after a tone, plays them and prints the
device, the level and the noise. It is the only command that opens a microphone, and it keeps nothing. It ends when
nobody waits for it any more, and with code 1 if it heard only zeros or could not play. macOS asks
first whether it may, in the name of the terminal or editor in which the command runs.

The [identity](#go-on-with-a-saved-room) and the blocked players are in the saves folder. During development two copies
of a game that run from one folder can meet: the second one says so and gets a new identity
until it ends, so nobody can block it for longer. If a file is damaged, only the voice of that
player is off and a saved room takes them for somebody new, and `chat.state().fault` says how to repair it.

An exported Mac app with `voice` and `p2p` tells the system why it asks for the microphone.
Its signature has the entitlement `com.apple.security.device.audio-input`, which the hardened runtime
needs. If you sign it with your own identity, keep that:

```sh
codesign --force --options runtime --timestamp --preserve-metadata=entitlements --sign "$IDENTITY" Game.app
ditto -c -k --keepParent Game.app Game.zip
xcrun notarytool submit Game.zip --keychain-profile "$PROFILE" --wait && xcrun stapler staple Game.app
ditto -c -k --keepParent Game.app Game.zip
```

The third line lets Apple check the game and fastens the answer to it. Without it macOS stops a player who
opens the downloaded game. The last one packs it again, with the answer, for the players.

With `settings.voice.mic_axis = true`, the level is available as the `mic` axis.
The game can include it in ordinary input, so other players and replays can see the
level. The engine keeps speech samples out of game state, saves, recordings and film.

### Loudspeakers and headsets

Loudspeakers play the game into the microphone, and the engine removes that echo. A loud one costs words, so
the music drops by 12 dB while the player holds the talk key. This is on by default with voice.
`settings.voice.talk_duck_db` changes it and 0 turns it off. `duck_db` is for the voices of the others. If both apply,
the lower one counts. Only the sound on this computer changes. While the music is low, `inspect` tells under it
`lowered`, by how much and by which setting.

A headset has no echo, but nothing here can tell, and then the canceller takes a part of the voice for one.
**So offer the choice in your menu.** No echo is removed then and the music keeps its level. A room begins with
`settings.voice.headset`, which is the value of the game and not of the player, and without what `step.keep` has kept.
So the game keeps the choice outside of its state and tells it in every tick. Then it also counts after the next join,
and it can change while the microphone is open:

```rust
# use agentengine_game::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Of this player on this computer, until the game ends.
static HEADSET: AtomicBool = AtomicBool::new(false);

// In the menu:
fn headset(ui: &mut Ui) {
    let mut on = HEADSET.load(Relaxed);
    if ui.toggle("I wear a headset", &mut on).changed() {
        HEADSET.store(on, Relaxed);
    }
}

// In `Multiplayer::local`, which has the room:
# #[cfg(all(feature = "p2p", feature = "voice"))]
fn local<G: Multiplayer>(room: &mut net::Connection<G>) {
    room.headset(HEADSET.load(Relaxed));
}
```

To have it at the next start too, the game writes it into a file of its own.

This much speech was lost in simulated rooms with 20 pieces of music:

| | In the first 2 s | After that |
| --- | --- | --- |
| Loudspeakers, the echo twice as loud as the voice | 55 % | 33 % |
| The same with music 12 dB lower | 14 % | 1 % |
| Headset, `headset` false, music at full level | 61 % | 17 % |
| The same with music 12 dB lower | 9 % | 2 % |
| Headset, `headset` true, music at full level | 0 % | 0 % |

**An open microphone does not lower the music.** Over loud loudspeakers it loses about a third of the words, so push to
talk or the headset setting is better there. The music would have to fall when somebody speaks, but what is left of its
echo can count as speech too: a melody without other instruments kept itself low for most of a minute with nobody speaking.
Such a melody is hardly removed at all, so the others hear it from loudspeakers.

**One piece of music can be much worse than these means.** In another trial over loud loudspeakers 24 of 41 pieces of
speech arrived, and 31 with the music 12 dB lower. Without music all 41 did.

All voices were made by the computer, and no real device or headset was measured.

## Design

See [movement prediction](Prediction.md) for the working motor API, tick algorithm and physics tests.

Target **2–8 desktop players in a private room**, including the host. One player runs the authoritative game.
Each guest connects to that player, sends input, predicts its own movement and sees the others a little in the
past. The host decides what actually happened. The goal is to invite a friend without deploying a dedicated
game server or configuring a router. Internet play still needs a relay service when peers cannot connect directly.

At eight players that is seven connections instead of the 28 in a full mesh. There is one answer to who got an
item, one recording to check and one place to validate moves. The costs are host upload, an advantage for the
host's own player and trust in that machine. A host can cheat or quit. End the match cleanly on host loss in
the first release. For competitive play, run the same authority without a local player on a trusted server.
Host migration, shared authority, public matchmaking and full-world rollback can wait for separate use cases.

## What an agent writes

Keep [Godot's high-level workflow][godot] and give it the vocabulary of this engine. Godot itself treats the
[wire protocol][scene-api] as internal. There is no interoperability goal.

| In Godot | In Agent Engine |
| --- | --- |
| `MultiplayerAPI` with a replaceable `MultiplayerPeer` | One session with host, join, leave, local peer, roster and connection events. The same game can use an in-memory link or an internet link. |
| Authority and `get_remote_sender_id()` | The host assigns a `PeerId` to an admitted connection. An owner may submit input for its pawn. The host owns its state. |
| `@rpc`, `rpc_id`, transfer modes and channels | Typed requests to the host, typed events to one peer or a group, and a separate stream of ticked input. The registration chooses direction and delivery. |
| [MultiplayerSpawner][spawner] | Register a local prefab. When the host creates or removes a marked root, its visible peers follow. |
| [MultiplayerSynchronizer][sync] and [SceneReplicationConfig][config] | Declare fields for spawn, reliable changes or frequent samples, with a visibility rule per peer. Add prediction only to the owner's movement. |

Godot's [scene replication example][godot-input] separates player input from character authority. That maps
well to `Game::controls` and `Game::step`. A game should write the movement rule once. The registration above
covers state and messages. Add a [predicted motor](Prediction.md#add-prediction-to-a-game) for responsive movement.

- `Multiplayer::input` reads `Controls` once after UI capture. Include bounded axes, aim and a jump edge.
  `Multiplayer::missing` specifies how long to hold the axes and clears the edge.
  A reliable `Use` carries a target ID. The host resolves it, and the game checks reach and permission in the
  step. If accepted, emit `Used` as a typed tick result like a sound in [`Told`](../crates/game/src/game.rs).
  After the step, the session delivers it to the peers who should hear it. Late joiners get the changed
  state without hearing an old event.
- In `Game::step`, `Joined(peer)` uses [`step.spawn`](../crates/game/src/game.rs) and adds `Pawn` and `Owner(peer)`.
  `Move` calls `walk` on that peer's motor. `Left` releases it and applies the game's removal rule. The
  registration tells the guest which function to replay. It never calls the host's movement a second time.
- `Motor` is the small restorable state that determines the next move. The owner receives it in full. Others
  receive the pose needed for drawing. A game can register just a sampled pose, or use only requests and
  changes for a turn-based game. A game without a `World` can publish a typed view of its own state.
- The lobby receives presentation data. A separate `Connection` handles membership and typed actions.
  Use `Multiplayer::present` with the local peer ID to follow the right pawn. Keep the connection handle
  outside the game state and the recording.

## Where it fits

Generated games select [features](../crates/game/Cargo.toml) explicitly. An offline starter omits
`agentengine-net`. Using the default features of `agentengine-game` includes the in-memory harness.
Only `p2p` adds the live transport. Keep the [layer rules](Design.md) when extending it.

| Boundary | Work |
| --- | --- |
| An optional `agentengine-net` | Small, synchronous protocol with inputs, outputs and explicit time. Own IDs, bounded codecs, queues, snapshot history, the prediction algorithm and a seeded fake link. No dependency on `game`. |
| Its optional `iroh` adapter | Own the async runtime, endpoint, connections and shutdown on the program side. Pass bounded messages to and from the game thread. A slow peer cannot make a tick wait. |
| [`agentengine-game`](../crates/game) | A `multiplayer` feature for the plan, replica, presentation and test runner. A `p2p` feature adds the real adapter. Re-export the public types under `net`. Ordinary `run::<G>()` stays as it is. |
| [`sim`](../crates/sim), [`world`](../crates/world), [`physics`](../crates/physics) | Keep fixed steps and recordings. Add only deterministic, generally useful movement queries and checkpoints to physics. No sockets, wall time or peer discovery in these crates. |
| [`cli`](../crates/cli), [kits](../kits) and [recipes](recipes) | Generate the opt-in features, runner and tests. Copy the lobby and movement examples as pieces. Prove each recipe by creating and playing a fresh game. |

### One authoritative tick

1. Poll connections outside the step. At a fixed boundary, drain a bounded batch and freeze the inbox for
   tick `T`. A network worker may pass bytes and connection events. It never borrows the world.
2. In [`Session::compute`](../crates/game/src/session.rs), split sampling from applying commands. Route local
   controls, UI actions and test input through the same registered intent path. A network sampler replaces
   the corresponding `controls` work. Unregistered UI commands stay local or are refused. The host's own
   player enters the same validation and ordering path once, without waiting for a network trip.
3. [The authority](../crates/game/src/net/room.rs) orders commands by phase. Leaves come before joins,
   then one resolved input per active player and finally accepted requests. Each phase visits peers in
   ascending ID order. Requests from one peer keep their sequence. Check simultaneous claims and any
   changed permissions when the commands take effect. The host runs one game step and records this list.
4. After the step, extract the allowed view for each peer. Send lifecycle changes, confirmed events and
   periodic snapshots. Keep a snapshot's tick, finalized input and resulting state together.

For a guest, initialize a presentation copy of `G` from local static content with no networked roots.
Provide a separate initializer if `Game::new` would spawn them or load private progress. Apply a deterministic
replica step over received data and local input. Reuse the game's world, draw and UI accessors. Only the
authority runs the full gameplay step. Keep camera, menus, preferences, cosmetic effects and prediction
history local. A host that also plays uses its authoritative world directly. The first test must catch double
input, double spawns and a guest accidentally running the host's rules.

Use the actual [window and headless loops](../crates/game/src/run.rs) and [`Host::step`](../crates/game/src/host.rs).
The game already owns its loop. Adding a second `sim::Worker` would give it two clocks. Live sessions run at
normal speed. Focus loss clears input and keeps the host ticking. Guard pause, slow motion, `back`, `set`,
`load`, restart, tuning and simulation reloads while connected. Let a test pause or rewind all peers together.
An unattended authority uses [`Room::headless`](../crates/game/src/net/live.rs) to pace the simulation
without a GPU or a developer socket.

## Getting two players connected

The [Godot ENet example][godot] explains how to forward a UDP port through a home router. For an agent
making an internet game, reachability should be part of the provider. The game just hands out an invitation.

The optional adapter uses [iroh][iroh]. It provides authenticated peer connections, ordered QUIC streams, unreliable
[datagrams][datagrams], relay-assisted connection establishment and direct path discovery. It can start
relayed, upgrade to a direct path and stay relayed if UDP cannot get through. Keep the game protocol
independent of those choices. Show the selected route, RTT and route changes in diagnostics.

| Candidate | What changes for the game author |
| --- | --- |
| [iroh][iroh] | An invitation can carry the host identity and a route. The operator still needs production relays. The largest dependency graph of the three Rust options tested. |
| [Quinn][quinn] | A small option for reachable hosts, LAN or dedicated servers. A general internet invitation would still need reachability, rendezvous and relay work. |
| [Matchbox][matchbox] | WebRTC on native and web, with reliable and unreliable channels. Needs signaling, [TURN][turn] for hard networks and a host topology in place of the stock full mesh. Revisit for a browser target. |
| [Steam Networking][steam] | A good optional provider for Steam distribution. Steam's identity, signaling and relay services do [not come with the open-source library][gns]. Keep the SDK out of the engine's default path. |

Reuse the transport's delivery guarantees. [Renet][renet] provides message channels and reliability, which
overlap the QUIC streams and datagrams. Reconsider it for a raw UDP provider. [Lightyear][lightyear]
is a useful reference for input buffering and prediction, but its replication and scheduling use Bevy's ECS.
Keep Agent Engine's existing world and tick order. Build only the parts that need to understand them.

**What was checked.** In isolated probes on macOS with Rust 1.100.1, two iroh 1.7.0 endpoints verified peer
identities and exchanged a control message and ten pairs of 32-byte and 1,000-byte datagrams with a 64 KiB
stream pending. This passed directly and through a local TLS relay with direct paths disabled. A third run
started on the relay, selected a direct path and still delivered data. The direct probe also type-checked
for Windows with the repository's C stubs. All traffic stayed on loopback. These checks say nothing about
real NAT success rates, internet latency or Windows runtime behavior.

The build cost matters for this engine. Starting from the lockfile at `bbbfa7b`, a temporary manifest with
`agentengine-game` features `packaged,physics` and no defaults resolved 236 external normal and build packages
on Apple Silicon and 221 on Windows x64. Enabling each candidate separately with Tokio added **202 / 194**
for iroh 1.7.0, **22 / 22** for Quinn 0.11.12 and **168 / 166** for Matchbox Socket 0.15.0. Counts are unique
registry package IDs reachable via Cargo metadata filtered by target. We used iroh with only
`tls-ring-ml-kem`, Quinn with `runtime-tokio,rustls-ring`, Matchbox defaults and Tokio with `rt,time,macros`.
These are dependency counts. Measure cold builds, an edit to first answer and exported size separately.

### Invitations and admission

1. **Offline** starts no endpoint. **LAN** uses an explicit address and a temporary host identity with
   [minimal settings][minimal]. Disable public address publication, port mapping and relays. Merely choosing
   [`N0DisableRelay`][n0] still publishes addresses. **Internet** adds configured relays. Support an explicit
   relay-only policy for rooms that must keep peers' IP addresses private. Disable direct candidates and
   verify what the other peer can see. Explain direct IP exposure before joining.
2. Start with a copyable invitation containing the protocol family, host endpoint ID, allowed route hint,
   room epoch and a short-lived, single-use random capability. Restrict relay hints to configured providers.
   Authenticate the expected endpoint before presenting the capability. Verify it at the host and bind
   the admitted identity to a fresh `PeerId`.
   A short human code would need a separate rate-limited rendezvous service. Keep invitations out of command
   arguments, logs, crash files, traces, replays and source control. Accept them in the UI or via standard input.
3. During a time-limited handshake, check capacity, game ID, protocol and schema versions, tick rate, scene,
   content fingerprint and prediction rules. Hash the shared simulation inputs, including tuning, collision
   data and movement-affecting animation. [`Scenes::hash`](../crates/scene) alone misses some of these.
   Report the differing part and a fix before spawning. Avoid using executable hashes across platforms.
4. Load local content, then apply a reliable, per-peer baseline at tick `B`. Stage the visible roots first,
   resolve references second and commit atomically. Catch up ordered changes after `B`, acknowledge readiness
   and schedule the player's join at a host tick. Bound the catch-up queue and restart from a newer baseline
   on overflow. Someone who leaves before readiness never gets a pawn.
5. On timeout, neutralize input, invalidate the binding and emit one leave command. Rejoin with a fresh
   invitation, connection epoch and baseline. Reject messages from previous epochs. The game decides whether
   a returning player may reclaim a slot, see [`joined_as`](#go-on-with-a-saved-room). Purge already queued input and pending requests when a control
   grant ends. A route change on the same connection keeps the player and their grant.

The [public iroh relays][relays] are for development. Before shipping, choose self-hosted or managed
infrastructure, regions, quotas, access control, outage behavior and an operating budget. Keep service
credentials off player machines. Measure relayed bytes and peak concurrent rooms with every guest relayed.
Allow local play during a service outage. Give a failed internet join a specific cause and a way to retry.

### What crosses the wire

| Delivery | Messages | Bound and recovery |
| --- | --- | --- |
| Reliable ordered control | Admission, ownership, spawn, hide, despawn, durable changes, request results | Length-prefixed, capped frames with a sequence per stream. Use a separate bounded stream for baselines. |
| Typed requests and events | A guest asks to use something. The host sends a result or a visible effect. | Reliable by default with request IDs and a bounded duplicate window. Separate chat or bulk data. A disposable cosmetic cue may expire. |
| Unreliable input | New intent plus recent inputs, indexed by target tick | Validate each enclosed tick independently. A reordered packet can still fill a hole. |
| Unreliable snapshots | Host tick, lifecycle revision, owner checkpoint and visible moving objects | Start with absolute samples every third tick. Supersede stale data per object. Loss heals on a later sample. |

- Use a versioned binary envelope with explicit widths, lengths, byte order and type IDs. Derive a schema
  fingerprint from canonical names, types, limits, quantization and directions. Reflect helps with descriptions
  and local configuration. Its [tolerant save reader](../crates/reflect) is unsuitable for untrusted messages.
  Decode bounded data, check finite values and ranges and pass only registered types. No arbitrary paths,
  method lookup, scripts, asset downloads or whole saves. A host is also an untrusted sender to guests.
- Use host-issued, monotonically allocated `NetId`s within a match epoch. Map them to local [`Entity`](../crates/world/src/entity.rs)
  handles. World indices are reused and spawn order differs with visibility. Tag each visible lifetime and
  control grant with a revision. Mark spawn, hide, teleport and despawn explicitly. Old movement cannot create
  an object or move its replacement. Resend the full visible state on re-entry. Never disclose hidden fields
  or references to hidden roots.
- There is no ordering across streams and datagrams. Gate samples on the matching lifecycle revision.
  Drop unknown or obsolete samples and request a bounded refresh if the gap persists. Send complete owner
  state together. Delay delta compression until profiling justifies it, then base deltas on a snapshot the
  receiver has acknowledged and support a full refresh. [`World::version`](../crates/world) only hints that
  a component type may have changed. Compare the selected encoded values for each recipient.
- Start with at most 1,000 application bytes per datagram, including headers, further limited by the
  [connection's current maximum][connection]. Disable the path with an actionable fault if required data
  cannot fit. Split independent remote samples by priority and age. Never split the owner correction across
  lossy packets. At one full snapshot datagram per guest at 20 Hz, seven guests cost 140 kB/s of host
  payload before headers at lower layers and reliable traffic. Add one 32-byte input packet per guest at
  60 Hz. If every packet crosses one relay, it forwards about 552 MB per room-hour across both directions
  (`7 × (20 × 1,000 + 60 × 32) × 3,600` bytes). Measure actual totals, including overhead and additional hops.
- Cap peers, queued bytes, outstanding requests, objects, message rates and work per tick. Reserve space
  for control and owner input, replace stale motion, time out slow streams and close persistently invalid
  connections. QUIC [shares congestion control][datagrams]. Streams alone give no bandwidth guarantee.
  Accept gameplay only after admission. Check ownership, timing and game rules again at execution. Exercise
  truncation, invalid IDs, oversized data, wrong directions and slow consumers in local tests. An invalid
  message cannot partially mutate state, panic the game or block other peers.

## Verification and limits

The [measurements](benchmarks/2026-12-26-multiplayer.md) include the harness, repeated movement,
eight players, a private TLS relay and the offline [pace](../crates/game/examples/pace/main.rs) comparison.

| Boundary | Repeatable check |
| --- | --- |
| Two peers without sockets | [Opposite inputs](../crates/game/src/net/tests.rs) move once for 60 ticks. Duplicating delivery leaves both views and every byte of the recording unchanged. |
| Spawn, sync and inspect | [Replication tests](../crates/game/src/net/tests/replication.rs) hide and show roots, reuse slots, lose and reorder messages, transfer ownership and admit another player mid-match. |
| Responsive movement | [Prediction tests](../crates/game/src/net/tests/prediction.rs) cover input loss, rejected jumps, teleports and authority changes. [Release tests](Prediction.md#release-tests) include the display checks still needed on hardware. |
| Live play | [Two processes](../crates/game/src/net/tests/live.rs) and [local relay tests](../crates/net/src/peer/tests.rs) exercise direct connections, forced relay, a path upgrade, relay loss and return, and a fresh room after host loss. |
| Shared content | [Live room tests](../crates/game/src/net/live.rs) edit a file, delete a scene and rename a sound between admission and first use. Only a new room sees the edits. [Table tests](../crates/game/src/net/live/identity.rs) cover rejected and removed overrides. |
| Shipping | [CLI tests](../crates/cli/tests/all/new.rs) create the starters, run their own tests and replay a guest trace. `--export` builds with `--no-default-features --features packaged`. The gameplay transport is a dependency feature independent of the development-only [socket](../crates/remote). |

Use `record` to reproduce the authoritative game offline, starting with its initial state and final commands
in tick order. Use a separate bounded `.net` trace to reproduce the guest's samples, delivery times, losses,
decisions and corrections. Compare only the visible fields at the same confirmed tick. A predicted guest's
whole-world hash can legitimately differ. Inspect input, traffic and prediction counters with `net stats`.

Local tests and Windows type checks do not establish real-world reachability. Before a public release,
run both host roles on macOS and Windows across separate networks. Check blocked UDP, loss of a network
interface, relay outage, focus loss, host exit and fresh invitations after reconnecting. Verify packaged
games on those machines with the [Windows proof](Windows.md). Use an operator-approved relay, test its
capacity with every player relayed and check which addresses a peer sees under each policy.

[godot]: https://docs.godotengine.org/en/stable/tutorials/networking/high_level_multiplayer.html
[scene-api]: https://docs.godotengine.org/en/stable/classes/class_scenemultiplayer.html
[spawner]: https://docs.godotengine.org/en/stable/classes/class_multiplayerspawner.html
[sync]: https://docs.godotengine.org/en/stable/classes/class_multiplayersynchronizer.html
[config]: https://docs.godotengine.org/en/stable/classes/class_scenereplicationconfig.html
[godot-input]: https://godotengine.org/article/multiplayer-in-godot-4-0-scene-replication/
[iroh]: https://docs.rs/iroh/latest/iroh/
[datagrams]: https://www.rfc-editor.org/rfc/rfc9221.html
[connection]: https://docs.rs/iroh/latest/iroh/endpoint/struct.Connection.html
[minimal]: https://docs.rs/iroh/latest/iroh/endpoint/presets/struct.Minimal.html
[n0]: https://docs.rs/iroh/latest/iroh/endpoint/presets/struct.N0DisableRelay.html
[relays]: https://docs.iroh.computer/add-a-relay
[quinn]: https://docs.rs/quinn/latest/quinn/
[matchbox]: https://docs.rs/matchbox_socket/latest/matchbox_socket/
[turn]: https://webrtc.org/getting-started/turn-server
[steam]: https://partner.steamgames.com/doc/features/multiplayer/networking
[gns]: https://github.com/ValveSoftware/GameNetworkingSockets
[renet]: https://docs.rs/renet/latest/renet/
[lightyear]: https://docs.rs/crate/lightyear/latest
