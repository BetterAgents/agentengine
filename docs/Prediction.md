# Movement prediction

In [peer-hosted multiplayer](Multiplayer.md), a player can see their own move on the next
local simulation step, even while a packet is in flight. The host still decides whether the move was legal.
If they disagree, correct the movement state immediately and ease small visible errors out of the picture.

Use [client prediction and reconciliation][gambetta] for the local player and [snapshot interpolation][fiedler]
for other players. This works for a guest with only a partial view of the game. Full [rollback netcode][ggrs]
predicts other players' inputs and repeats a shared simulation. It is worth a separate mode for small games
that can afford to restore the entire state, share it with every player and repeat every affected system.

For a complete example, run `agentengine new glow --multiplayer` or add `--flat`. Both versions use
[`move/glide`](../kits/move/glide/src/glide.rs). The [prediction recipe](recipes/prediction.md) compares
the first sampled move with and without prediction and replays a lossy session.

## Add prediction to a game

Register a root with a sampled transform. On the host add `net::Owner(peer)`, a motor and a transform.
Put every value the next movement reads in the motor or the tick's input. In the game step, run `walk`
once for each accepted move and set its transform from `pose`. Register those same functions for guests.

```rust
# use agentengine_game::prelude::*;
#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
net::message! {
    #[derive(Clone, Reflect, Component)]
    struct Motor { centimetres: i32 }
}
fn walk(m: &mut Motor, dx: &i8, _: Tick) {
    m.centimetres = (m.centimetres + 10 * i32::from(*dx)).clamp(-500, 500);
}
fn pose(m: &Motor) -> Transform {
    Transform::at(vec3(f64::from(m.centimetres) / 100., 0., 0.))
}
# fn network<G: Multiplayer<Input = i8>>(plan: &mut net::Plan<G>) {
    plan.entity::<Pawn>().sample::<Transform>();
    plan.predict::<Pawn, Motor>(walk, pose).smooth_below(0.75);
# }
```

- For a flat game, use `Transform2` and `predict2`. For an engine character, use
  `plan.character::<Pawn>(|g| &g.physics, drive)` or `character2`. The drive function takes a mutable
  `Character` or `Character2`, the input and a tick, and sets movement intent. On the host use it before
  `step.physics` or `step.physics2`. The [room tests](../crates/game/src/net/tests/prediction.rs) show both.
- Predict one root per owner. Sample the pose for other players. The motor checkpoint is private.
  Use a complete baseline, identical static geometry, units, gravity and collision layers. Give every
  support collider a stable name, including a part attached to a larger object. The movement query
  builds a local copy of the scenery once and reuses it. Make a cut when changing that scenery.
  A guest that lacks the named support or has other layers stays in the room. Its log says so once, it sees its own
  root like those of others, and it tries again every half second.
- Characters use a capsule, box or ball. The host selects interpolation when a character could hit
  another moving body, has a parent, uses a different shape or stands on an unnamed collider. Use
  separate collision layers for independent players. Moving platforms, body pushing, root motion,
  freeze and animation limits require a richer replay context. Use a sampled pose alone for those.
- **Digging ahead.** After `plan.character(..)`, `plan.acts(|game, physics, who, input, tick| ..)` has the rule for what a
  hand does to [blocks](../crates/game/Blocks.md#in-a-room). The guest calls it once per input, before it walks, and the
  host does the same in `step`. Cells of `Blocks` are put right by the host. Nothing else is, so do not take
  from a bag there. `physics` has the ground and what stands still, and no other player.
- A teleport calls `step.cut(entity)`. Corrections smaller than the chosen distance ease out over
  six ticks. Set the distance to zero where an offset can take the camera through a wall.
  `Multiplayer::present` runs once per guest update to select a camera or change local cosmetics.
- For a speculative cosmetic effect register `plan.cue::<Jump>(trigger, show)`. The trigger returns
  an optional value from the live input. Confirm it with `step.cue(entity, jump)`. Only one cue per
  root, type and tick counts. A refused jump can leave its immediate sound. Keep rewards and damage
  in the host step. Confirmed remote cues wait for the displayed tick.
- `room.predict(2, false)?` gives a comparison without prediction. `room.stats(2)?` includes the input
  lead, late and missing input, corrections, deepest replay, resyncs, remote holds and whether a
  character fell back to interpolation. `room.shown(2, entity, weight)?` and `shown2` sample the pose
  for a picture. The weight runs from zero to one. The host recording omits those presentation choices.

## Three times on one guest

| Time | Used for |
| --- | --- |
| Estimated host tick `H` | Which step the host is doing now. Estimate it outside the simulation from timestamp echoes, RTT and snapshot ticks. |
| Predicted tick `P`, ahead of `H` | The next movement input and the owner's local simulation. The lead gives that input time to arrive. |
| Presentation tick `R`, behind `H` | A point between received samples of other players, chosen so two samples usually surround it. |

Keep [`Tick::RATE`](../crates/core/src/time.rs) at 60 Hz. Start with one input packet per tick, snapshots every
three ticks (20 Hz) and a prediction lead of `ceil(RTT / 2 / tick_duration) + 2` ticks, capped at 12. These
are tuning hypotheses. Half the RTT is only an initial estimate. Have the host report the difference between
target and actual arrival tick for the first copy of each input, even late arrivals. Increase slack on
sustained late arrivals and decay it slowly on good links. Adjust the client's scheduling rate gradually.
Keep ticks consecutive and `Tick::DT` constant. [Unity's network time system][time] describes the trade-off.

The direction matters. In a model with 95 ms from guest to host and 5 ms back, the five-tick lead for a
100 ms round trip missed every deadline. Six ticks covered the outbound path. Eight allowed two more for
redundancy. If the required lead exceeds the cap, report a degraded link and offer a nearer host or relay.

Initialize from a confirmed baseline and agree on a first controlled tick. Simulate neutral input up to that
tick for a new pawn. Never label the same local input with two different target ticks. When catching up, hold
level inputs and consume each button edge or mouse delta once. If time is dropped by [`Clock`](../crates/sim/src/clock.rs)
or the route changes sharply, measure the error again. Rebase if it no longer fits the working window.

### One move over a 100 ms round trip

Assume two 50 ms paths, no jitter, synchronized ticks and an input pressed just after tick 0. A synthetic
motor moves 0.10 m per tick. The guest leads by five ticks. Ship the current input and two previous ones
as [redundancy][commands]. In this example arrivals at the tick boundary count before the host steps.

| Elapsed | What happens |
| --- | --- |
| 16.7 ms | The guest samples its first move for tick 6, runs it locally and sees 0.10 m of simulated movement. |
| 66.7 ms | The packet arrives for tick 6 while the host is at tick 4. The host queues it. |
| 100 ms | The host runs tick 6 and sends its state **after** that step. |
| 150 ms | The guest has predicted through tick 14. It compares the received tick 6 with its saved tick 6. With uninterrupted movement both say 0.10 m there. The current position stays at 0.90 m. |

Lose the first two packets and the third copy still arrives by tick 6. Lose all three and the host uses
neutral input for tick 6. The guest restores 0.00 m at tick 6 and replays ticks 7 through 14 to reach 0.80 m.
That is a 0.10 m correction. Applying the old position directly to the present would wrongly erase eight moves.
These are simulation times. Display refresh, render interpolation and input sampling add their own delay.

## The tick contract

**On the owner** sample after UI handling. Bound and quantize movement axes and aim before using them locally.
Store exactly the input bytes the host will decode, the tick, the control epoch and the resulting movement
state in a fixed-size ring. Start with 128 slots, tagged with the full tick to detect reuse. Keep the last two
inputs available for retransmission. Never read live controls, a clock or a changing tuning table during replay.

**At the host** map the authenticated connection to the controlled pawn. Accept one valid input per
`(control epoch, target tick)` within a 16-tick window. Ignore identical duplicates.
Reject conflicting replacements, stale ownership, late ticks, impossible magnitudes and excessive rates.
Use only the input for this tick, even if ten packets arrived together. Hold the last valid axes for up to
three missing ticks, then use neutral. Clear jump, drop, other edges and relative look deltas immediately.
Prefer absolute aim with bounded change. Never run a second movement step to satisfy a late packet.

On a live connection the [guest](../crates/game/src/net/live/guest.rs) targets the last confirmed tick
plus one, estimated transit time and the input lead. Transit and lead are each capped at 12 ticks.
If the same view lasts for several updates, stop at the later of that target and the end of the 16-tick
window. This leaves room for a long round trip without adding another 16 inputs to a stale estimate.

After a switch to a faster path, an input may reach the [host](../crates/game/src/net/live/server.rs)
before its slot opens. Hold the packet for at most nine ticks outside the simulation. Other inputs can
pass it. Check the whole packet when the slot opens and report the original arrival time. A change of
control clears held packets. They count against the same budget of 32 datagrams per player per update.
A target more than 25 ticks beyond the host tick is invalid.

After the host has simulated tick `S`, its owner snapshot says **finalized through S**. Every slot up to that
tick has been decided, including missing or refused input. The checkpoint must come from that same tick.
Receiving a packet for tick 105 does not acknowledge a missing move at 103. For actions that must survive
packet loss, use a request ID with reliable delivery, validation and a result. Never send a jump on both paths.
On reconnect, refresh the result from authoritative state before retrying any unconfirmed action.

**On receipt** discard stale snapshots and the wrong epoch. Of several complete owner checkpoints that are
ready at once, reconcile once against the newest. With `P` the most recently predicted tick, the operation is

```text
if S is newer than P, the history has a gap, or P - S exceeds the replay budget
    suspend prediction and rebase from a complete authoritative checkpoint
else if saved_after[S] differs from authority_after[S] or a replay dependency changed
    motor = authority_after[S]
    saved_after[S] = motor
    for t in S+1 through P
        motor = walk(motor, saved_input[t], collision_context[t], fixed_dt)
        saved_after[t] = motor
    replace the current motor and update its visual offset
retire finalized input through S only after accepting the checkpoint
```

Compare **all** future-affecting fields in a canonical representation, even when the position looks close.
Start with lossless owner state. If it is quantized later, make both sides start each step from the same
round-tripped values. A visual threshold is safe only for drawing. See [prediction edge cases][edge-cases].
Keep an independent acknowledged snapshot ID for any later delta compression.

During packet loss the local game may still be sampling input. Stop extending the guess once the last
confirmed checkpoint falls more than 32 steps behind. A complete checkpoint can restore the motor and
replay the remaining inputs within that limit. A character without a supported collision context uses
the sampled pose. An invalid baseline fails the join.

A live guest can fall behind when it stops sampling input. A delay estimate can also jump when packets
arrive in batches. Restart the input history only when the next target is more than eight ticks behind
schedule **and** the host has confirmed a tick beyond the last target sent. Until then, keep the motor
and the previous inputs for retransmission. For example, when the guest has sent through tick 184 and
the host has confirmed 177, the next input still targets 185 even if the new estimate calls for 195.
While more than eight ticks behind, sample up to two consecutive inputs per update. Otherwise adjust
the rate every eighth update. A second sample takes the held direction without repeating a button edge.

On a restart, cut the old display history. Use the newest checkpoint for the current grant and revision
if it covers the last input sent and is within the current three-tick sample interval. Install it before
sampling the first new move. Otherwise keep sending input and wait for a fresh checkpoint. A late packet
from before the gap cannot restart the motor. Loss of contact for ten seconds ends the session.

## What can be replayed safely

Start with one pure function for both peers, such as `walk(motor, input, collision_context, dt) -> motor`.
Use [engine maths](../crates/core) and a read-only description of the world it can collide with. The input
and checkpoint have to contain everything the next call reads, including velocity, grounded state, facing,
jump buffers, movement mode and timers. Give a game the hook to add its own fields.

**A character needs more than its components.** The engine's [`Walker`](../crates/physics/src/shared/walk.rs)
remembers the support collider, contact normal and one-way platform being crossed. The next jump consults
that memory. [`Physics`](../crates/physics/src/shared/physics.rs) also holds bodies, contacts and pending pushes.

A local check on `bbbfa7b` reproduced this in both dimensions. Stand a default character on a flat box for
120 ticks. Predict a jump on tick 121 that the host did not make. Replace the guest's transform and entire
character component with the host's. The world hashes now match. Request a 5 m/s jump on both at tick 122.
The host's upward speed was **4.8365 m/s**. A guest with stale physics or freshly constructed physics stayed
grounded at **0 m/s**. A copy of both the world and matching physics agreed with the host for all 60 checked
steps. The [regression tests](../crates/physics/tests/all/stride.rs) now compare each result directly. A matching world hash alone would have missed the error.

1. Prove prediction with an explicit motor and static bounds. Keep a full `World + Physics` clone as a small
   test oracle. Whole-game copies per tick are expensive even before sending anything. The [physics measurements](../crates/physics)
   put one serialized 5,000-body example at 9.4 MB.
2. For `Character` and `Character2`, extract a shared movement query from the existing walking code. Add a
   deterministic checkpoint of the motor, collider shape and walker memory. Map supports by stable scene or
   network ID and collider part, resolving to local handles on restore. Reuse static geometry. Check replay
   against the actual host step on slopes, stairs, ceilings, crouch, ledges and one-way floors.
3. Add moving supports only with a tick-indexed history of their poses and velocities. Include or explicitly
   exclude freeze, animation limits and other modifiers applied by [`Step::physics`](../crates/game/src/game.rs)
   and [the movement wrapper](../crates/game/src/bodies/space.rs). Use the same collision filters on both sides.
   Keep player pushing, stacks, joints and dynamic interactions host-only until a complete interacting group
   can be restored within budget. Fall back to interpolation for unsupported movement. Say why in `describe net`.

Do not run [`Session::step`](../crates/game/src/session.rs) again for a correction. It also samples input,
records, services files and commits what the game requested. Even `State::step` advances more than movement.
[`Play::copy/back`](../crates/game/src/play.rs) is a useful test oracle and is absent from packaged builds.
Use a dedicated replay function with no access to saves, progress, sockets, UI, rumble or audio. Confirm
gameplay events at the host. For an immediate local footstep or jump cue, key it by control epoch, tick,
entity and event ordinal, emit once and suppress the matching confirmation. [Bernier's paper][bernier]
describes why replay otherwise produces duplicate effects.

## What the player sees

- **Owner.** On correction, keep the old displayed pose minus the newly replayed pose as a
  [visual offset][offset]. Decay it to zero over roughly 80–120 ms, initially, with a time-based curve.
  Keep collision, game queries and accepted aim on the corrected state. Snap on a teleport, a new lifetime,
  a large error or an offset that would carry the camera through a wall. Use a threshold in player sizes,
  adjustable by the game. Keep the local [late mouse look](../crates/game/src/view.rs).
- **Others.** Keep a small ordered buffer per visible lifetime. Start `R` behind estimated host time by the
  estimated downstream delay plus two snapshot intervals. At 100 ms RTT and 20 Hz this is about 150 ms
  total. Adapt to observed arrival variation and underruns. Advance monotonically. Interpolate positions
  and shortest-arc rotations at `R`. For a brief gap, extrapolate suitable motion for at most one interval,
  then hold. Clear the buffer on discontinuities. Keep events such as a landing aligned with the shown pose.
- **One drawing path.** Feed the chosen poses to [`Places`](../crates/game/src/places.rs), sprite `Past`,
  the camera, attached parts, animation and [`Frame::place`](../crates/game/src/frame.rs) together.
  Sample remote history at frame time once. Avoid adding another tick of interpolation to a pose that is
  already interpolated. Include presentation time and any correction in the guest trace so a chosen frame
  can be inspected twice. Neither affects the host hash.
- **Hits.** [Lag compensation][lag] is a separate game-policy decision. Later, for opt-in instant hit tests,
  store a short host history of relevant hit shapes and blockers. Validate and clamp the claimed view time
  against measured delay, interpolation and a fairness limit. Query historical shapes without rewinding the
  live game. Apply any result once in the present. Decide explicitly how much cover disadvantage to allow.
  With a five-tick lead and a nine-tick interpolation delay, the target the guest sees is **14 ticks**
  behind the tick for which it submits the shot. Account for both offsets. The same separation makes
  predicted collisions against another player's displayed pose unreliable.

## Release tests

Start in memory with a seeded link. Run the same fixtures in both dimensions, then on real connections.
Report percentiles and outliers alongside the settings and seed. Treat the numbers below as initial targets
to validate on reference hardware.

| Test | Pass condition |
| --- | --- |
| Start, reverse, stop and jump at 0, 50, 100 and 200 ms RTT | The local simulation responds on the next sampled tick. At 60 and 144 Hz display rates, first visible response adds at most one frame versus the identical offline controller. Compare both with prediction disabled. |
| An unobstructed route, then an unexpected obstacle or rejected jump | No corrections on the clean static route. After a forced error, the corrected motor matches a fresh replay from the same checkpoint immediately. Visual error settles within 150 ms or cuts safely. |
| Drop the first one, two or three packets in the worked example. Duplicate and reorder the rest. | The first two losses recover. Three cause the expected correction. No second jump, phantom movement after the hold limit, duplicated cue, repeated save or duplicated request. |
| Add ±15 ms independent jitter, 1% and 5% loss, asymmetric delay, then a 1 s outage | No unbounded queues. The motor converges after input stops and delivery resumes. Missing history triggers a bounded rebase. Measure late inputs, corrections, remote freezes and resync time. |
| Long runs, drift, stall, teleport, owner change and reused entity index | No replay above the work limit, stale motion, interpolation across lifetimes or growth past configured memory caps. Report prediction and replay cost separately. Target p95 below 2 ms for one local motor on the reference machine. |
| Record a failure and rerun it | The host replay matches every checked hash. An independent guest trace reproduces the first divergence, including the received tick and first differing field. |

## What the timing models showed

**Owner.** A one-dimensional model of the tick contract converged after idle in 560
scripted runs. It used seven RTTs (0, 33, 50, 100, 150, 200 and 250 ms), 20 seeds and four profiles from
clean to ±25 ms jitter with 10% independent loss and 10% duplication. Each run lasted 650 ticks with the
last 170 idle. The deepest replay was 19 ticks. A separate sustained interruption crossed the 32-tick limit.
These checks exercise indexing and recovery decisions.

**Other players.** A separate model at 100 ms RTT used 20 Hz snapshots, independent 5% loss and uniform
±15 ms jitter. It assumed exact clock estimates. Over 20 one-minute runs with different display phases,
the requested pose was ahead of the latest available sample on **11.9%** of frames with a 100 ms delay,
**0.6%** with 150 ms and **0.03%** with 200 ms, at both 60 and 144 Hz after rounding. A missing future sample
means extrapolating or holding. An extra 50 ms always makes the remote player that much older. Start in
the middle and measure on real links.

The [engine tests](../crates/game/src/net/tests/prediction.rs) now check the two- and three-packet loss
cases, a static route at four round trips, 60 and 144 Hz frame weights, asymmetric delays, a route change,
a sustained outage, ownership changes, teleports and offline replay. The physics tests compare the query with
ordinary steps on stairs, slopes, ledges, ceilings and one-way floors. To measure prediction speed, the
[optional benchmark](../crates/game/examples/peers.rs) runs with `cargo run --release -p agentengine-game --example peers`.
Hands-on display and public network measurements still depend on the actual machines and route.

[gambetta]: https://www.gabrielgambetta.com/client-side-prediction-server-reconciliation.html
[fiedler]: https://gafferongames.com/post/snapshot_interpolation/
[ggrs]: https://docs.rs/ggrs/latest/ggrs/
[time]: https://docs.unity3d.com/Packages/com.unity.netcode@1.9/manual/time-synchronization.html
[commands]: https://docs.unity3d.com/Packages/com.unity.netcode@1.9/manual/command-stream.html
[edge-cases]: https://docs.unity3d.com/Packages/com.unity.netcode@1.9/manual/prediction-details.html
[bernier]: https://www.gamedevs.org/uploads/latency-compensation-in-client-server-protocols.pdf#page=6
[offset]: https://gafferongames.com/post/state_synchronization/
[lag]: https://www.gabrielgambetta.com/lag-compensation.html
