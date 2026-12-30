# Letting a figure fall

A blow, a death or a step into the void: the limbs of a figure become bodies of the physics, joined at its joints, and
the clip lets go. The engine fits the limbs to the model and learns from its clips how far each joint turns.

## What to write

```toml
# in the graph of the figure
[doll]                                        # Alone it is enough. These are the defaults.
mass = 70                                     # Kilograms for the whole figure, shared out by the size of the limbs.
tone = 20                                     # How firmly the limbs hold their pose at first. 0 lets them hang.
limit = 8                                     # No new fall while so many figures are falling.
leave_out = ["tail"]                          # Bones that get no limb of their own and move with the one above.
[doll.limits]                                 # Degrees, where the clips show too little or too much.
head = { swing = 40, twist = [-50, 50] }
[states.die]
clip = "fall"
limp = 0.35                                   # Seconds into the clip at which the limbs take over.
```

Or from code, in a step before `step.physics`: `step.limp(&mut self.world, figure, Blow { at, way })`. `at` is a place
in the world and `way` an impulse in newton seconds. 40 to 130 at the chest knock over a figure of 70 kg. The animator
fires `limp` when the limbs take over and `lies` when they rest. `doll/phase` of the figure is `falling` and then
`lying`. A save in the middle of a fall goes on in the same way.

A figure that a blow only pushes, and that stays on its feet, needs no fall: `self.physics.hit(figure, way)` with the
entity of its `Character` and the same newton seconds. A character brakes at its `acceleration`, which is 60, so 200
newton seconds move it only 3 cm. With 6 for that second they move it half a metre.

## Getting up again

`step.rise(&mut self.world, figure)` once is enough, also while the figure still falls. It needs a clip whose name
begins with `rise`. Give it two, such as `rise` from the front and `rise_back` from the back: `agentengine check`
names the side that is missing. When the figure lies still, the engine compares its limbs with the first pose of each
clip and takes the clip that is closest. The figure turns to where its limbs are, comes to that pose along the ground
in 0.4 to 2.2 seconds and then plays the clip.

The animator fires `rose` once when that clip has ended, and never if the figure dies on the way, in a state named
`die` or one with `stays = true`. If it has to stay down, `doll/problem` says why. Without room or ground it tries
again every half second, and meanwhile the engine looks at every figure that rests in each tick. Another `step.limp`
before it begins takes the request back, so whoever dies lying there stays down. That also takes back a `stand_up`, and
so does a `stand_up` into `die` or a state that stays.

`stand_up` of the animator on a figure that lies there removes the limbs too, and the figure stands where they were.
With the name of a `rise` clip it is the same as `step.rise`, but without a choice. With any other state, such as
`idle`, the figure takes exactly the seconds that you give, so give 0.6 or more.

## How to check a fall without looking

`agentengine check --model hero.glb --graph fighter` lists the limbs before anything falls: bone, parent, length, mass
and the two limits. A limit that is too narrow or too wide for the joint belongs in `[doll.limits]`.

`agentengine motion "press g; step 360" --check` measures the fall and fails when something is bad:

| Finding | It means | Bad from |
|---|---|---|
| `gap` | The two ends of a joint are apart | 80 mm in the fall, 5 mm at rest |
| `angle` | The fall turns a joint past its limit | 25° in the fall, 5° at rest |
| `sank` | A limb is deep in something solid | 80 mm |
| `flew` | A limb is faster than a fall can make it | 50 m/s |
| `awake` | It does not come to rest | 6 s |
| `broken` | A limb is gone, pinned or no longer joined | at once |
| `start` | The clip itself held a joint 25° or more past its limit | a note, never a failure |

Without a finding the report still gives the worst gap and angle with bone and tick, the seconds to rest, the fastest
limb and the depth. `agentengine shot --overlay dolls` draws the capsules and cones, a limb past its limit in another
colour with its degrees, also on a figure that has not fallen yet. The example `dolls` of `agentengine-game` drops 30
figures on one heap: `cargo run -p agentengine-game --example dolls -- --check` tells whether all of them rest.

## Limits

- **`start`: a pose of the clip can lie past the limits.** The limb is not snapped back. It eases back within a few
  ticks: the worst of our models begins 39° past and is below 25° after 4 ticks. If it shows, widen that bone in
  `[doll.limits]` or start from another pose.
- **A hard hit opens the joints for a moment**, by up to about 100 mm at 10 m/s, 180 mm at 20 m/s and 230 mm at 30 m/s.
  At the speed of an ordinary fall it is below 30 mm. They close again within a few ticks.
- **Above 20 m/s a limb can come through a wall 20 mm thin.** Make such walls thicker where figures are thrown.
- **Something very heavy can push a limb through a thin shelf.** 500 kg from 5 m do not, 3 tonnes from 5 m can.
- A one-way platform lets each limb through by itself. A figure that turns back halfway can stay hanging in it.
- The numbers of `motion --check` fit a figure about as large as a person. For a giant of 6 m, 80 mm are little.
- **The way to the first pose takes up to 2.2 s**, and more than 1.6 s in 28 of 48 trial falls. If that is too long for
  your game, call `stand_up("crouch", 0.8)` instead, and go on with another state when the animator fires `rose`. The
  limbs are faster then: a joint moves up to 122 mm a tick on the mannequin and 139 mm on the knight, but at most 42 mm
  with `step.rise` on a level floor. These numbers grow with the figure: at a scale of 3 it is 105 mm with `step.rise`.
- **Let the clip begin flat on the floor.** One that begins sitting, or 20 cm above the floor, is played like that: the
  way there sits the figure up or lifts it. `agentengine check` names a model whose clips all begin upright.
- **A limb can still sink in for a moment** where the way around would be too fast. In 2 of 48 trial falls a joint went
  more than 100 mm below the floor, at worst 442 mm, for a clip that begins sitting.
- **On a slope the figure lies level when its clip begins**, with the feet in the hill and the head over it or the other
  way round, because the clip knows no slope. The limbs of a person sink in by up to 50 mm at 5 degrees, 130 mm at 10,
  190 mm at 15 and 260 mm at 20, so it shows from about 10 degrees. With `Feet` the legs then go onto the slope as it
  stands, by up to 75 mm in one tick.
- **On stairs of 30 degrees it lies stretched out level across the steps for about half a second.** Where people often
  fall on stairs or slopes, leave them lying, or use `stand_up("crouch", 0.8)` as above: it begins on its feet.
- **A `Walker` waits while its own figure is down.** One on a parent without a `Character` walks on and pulls the
  figure along as it gets up: put both on one entity, or give the parent a `Character`.
- 10 falling figures cost about 1.4 ms a step, 30 about 5 ms, and 30 that lie still 0.05 ms, on an Apple M5 Pro.
