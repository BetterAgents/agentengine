# People that share their clips, walk everywhere and fight

What a graph and a few components do for a figure with arms and legs. A game with `agentengine-game` needs the scene
lines alone; `describe graphs` has a whole graph with every key.

## One file of clips for all

```toml
# assets/animations/fighter.toml
clips_from = "animations/person.glb"          # Or several. Each is read once, whoever plays its clips.
```

- The bones belong together by their names (`upperarm.l` is `UpperArm_L`), and proportions may differ. Figures with the
  same bones share one copy of the keys. A clip of the model itself wins over one of a file with the same name.
- Who lies, sits or kneels in a clip does so on the floor, whatever the length of the legs. For that each figure keeps
  its own height of the hips, worked out from its skin when it is loaded. In the air, on a wall and on a chair the hips
  keep the height of the clip. A fast roll can still sink in or hover, and tails, cloaks and held things may sink in.
  So does an arm that is longer than that of the file and goes through the floor for a moment.
- A clip with a word in its name that starts with `swim`, `float` or `dive` has no floor and is played as it is.
  `[clips.drown]` with `floor = false` says so of another one, and `[clips.dive_roll]` with `floor = true` gives a floor to
  one that lands. `agentengine check --model hero.glb --graph fighter` names those without a floor, and why.
- A model that is only a part of a body, such as the arms of a first person view, is not brought to the floor.
- If fewer than the most important bones fit, a fault names the file, the line and the bones that are missing.
- [tidy](Tidy.md) makes such files. A changed file counts while the game runs.

Eight characters with 76 clips, from their files to the first step: 30 ms and 8.4 MB of keys with a copy for each,
19 ms and 1.05 MB with one for all (`agentengine-render`, example `figures -- library`).

## In every direction

```toml
[parameters]
side = "told"                                 # Metres per second to the right, and to the front: the step of the game
ahead = "told"                                # writes them. Alone, `animator.set("side", 1.2)` does it.
[states.ground]
blend = "side"
blend_y = "ahead"
clips = { idle = [0, 0], walk = [0, 0.8], run = [0, 2], back = [0, -0.8], left = [-1.4, 0], right = [1.4, 0] }
pace = ["side", "ahead"]
```

`pace` with two names lets the steps be as long, as quick and in the direction in which the figure goes: the hips turn
for a way between two clips, and the feet are placed between those of the clips. Put the clips at lower speeds than
those that `tidy` prints for them. A slow walk is then a slower clip, and not one that is mixed with standing.

```toml
# In the scene
feet = { stay = true }                        # A foot that stands stays there, and catches up with a step.
turns = { at = "camera", ease = 0.2 }         # Looks where the camera looks. Or at = { entity = "wolf" } or a point.
```

How far low feet slide, in millimetres for each metre of the way, in 12 directions, for a character of KayKit
(`cargo run --release -p agentengine-animation --example slide -- GRAPH.toml MODEL.glb CLIPS.glb` measures yours):

| | clips alone | with `feet.stay` |
|---|---|---|
| 1.5 m/s and more | 6 to 82 | 0 to 19 |
| 0.5 m/s | 75 to 630 | 0 to 19 |
| half a turn on the spot in a second, in all | 1170 mm | 151 mm |
| start, 1.5 m/s for a second, stop, in all | 295 mm | 45 mm |

These numbers count toes that are less than 12 mm above their place at rest. **A figure that is dragged along in its idle
gets 0 there**, because its feet hang in the air. So the example now counts the feet that stand and have their sole on the
ground, and says beside it how much of the time a sole is there, how far one goes into the ground, and the old number.
Both counts for the graph `adventurer` of the [kit](../../kits), which has a clip for each direction, 0.5 to 4.5 m/s:

| | clips alone | with `feet.stay` |
|---|---|---|
| feet that stand with their sole on the ground | 12 to 1086 | 0 to 6 |
| low toes, as above, the worst direction of each speed | 23 to 806 | 6 to 21 |

### On four legs

An animal has two more feet if their bones are called like the others with `fore` or `front`: `foot.l`, `foot.r`,
`forefoot.l`, `forefoot.r`, each with a shin and a thigh above and perhaps toes below. With `feet = {}` its body tilts
with the ground between the front feet and the hind feet, comes down as far as the straight legs need, and each foot
stands on its own piece of ground. `agentengine motion` looks at all four. Do not mix a walk with a trot or a gallop,
because the legs move in another order: give each a state of its own and let transitions change them.

## In water, on ladders and at ledges

Who swims, climbs, hangs, pulls itself up or vaults needs no clip for it. `animator.traversal` says what it holds and how
far it has got, and arms and legs are bent to where its hands and feet are: on the rungs, at the edge, in the stroke. A game
with [`agile`](../physics/README.md) characters gets that by itself, every other one writes
`Traversal::next(animator.traversal.as_deref(), now, seconds).map(Box::new)` into it. It needs a figure with the bones of a person, of any size and `build`, and lies above all states of the
graph, below looks, `reach` and grips. Rungs are 0.3 m apart, the first one 0.3 m above the foot of the ladder.

A state or a clip with the name `swim`, `dive`, `ladder`, `climb`, `hang`, `pull_up` or `vault` takes its place. `ladder` and
`climb` go on with the way, 1.2 m in each second of the clip, and stop with it, the others by the clock.

## A fight

```toml
[states.strike]
clip = "strike"
once = true
then = "ground"
walk = 0                                      # What is left of the speed of its character. No jumps either.
[states.death]
clip = "death"
once = true
stays = true                                  # Nothing leads out but a transition `from = "death"` or `stand_up`.
[clips.strike]
windows = { hit = [0.3, 0.45], cancel = [0.6, 1.0] }
[[transitions]]
from = "strike"
to = "ground"
when = "cancel and ahead > 0.5"               # Cut short, but only late.
```

```rust
# use agentengine_animation::Animator;
# use agentengine_core::Vec3;
# let (mut own, mut other, push) = (Animator::default(), Animator::default(), Vec3::FORWARD);
if own.is_in("hit") {
    // Whoever is near and was not hit by this blow. The event `hit.end` ends it, also if something cuts it short.
    own.pause(5); // Both stand frozen for five steps, with their characters,
    other.pause(5).flinch(push, 1.0); // and then the chest gives way to where the blow pushes.
}
other.play_once_on("arms", "block", 0.1); // A layer of the graph, or the name of a bone.
```

- `step.freeze(&mut world, 4)` of `agentengine-game` stops the whole world, `Flash::new(Color::WHITE, 8)` as a
  component lets somebody shine for a moment.
- `pitch = "aim"` in a state bends spine, chest and head by that many degrees up. With `aim = "told"` they point at
  what `turns.at` names. A layer of the arms can have it too.
- `steady = true` in a layer: arms that strike or aim go where their clip goes, while the legs run to the side.
  `during = ["ground", "jump"]`: hands that hold a rifle let it go where another state of the whole body needs them.
- `attached = { bone = "hand.r", second = "hand.l", second_at = [0, -0.25, 0] }` holds a long axe with both hands.
- `spans = { bone = "hand.r", to = [0, 0.8, 0], rest = [0, 0, 0.1], during = "aim", stretches = true }` on a part of a bow is
  one half of its string: from the hand to the end of the bow. Without `rest` it is only there while the figure aims.
- `animator.pause`, `flinch` and `play` do nothing to somebody who is `down`.
- `step.movement(&world, hero, "hurt_hard")` of `agentengine-game` is `None` if a figure has no such state or clip, and
  else tells its layer, length and windows. `step.bone(&world, hero, "hand.r")` is where a bone is.

## Arms that twist and models with many joints

```toml
# assets/animations/fighter.toml
[figure]
twist = true                                  # Extra joints for arms and legs that twist.
```

`agentengine check --model hero.glb --graph fighter` says what a model needs. It names the limbs that get thin in a clip,
how much of the width is left with and without `twist`, and how far a vertex moves because it keeps only four joints.
With `--graph` it also looks at the clips of `clips_from`. After a `reload`, or when a file has changed, all figures
start still: one picture has no motion blur for them.

| In `[figure]` | Take it for |
|---|---|
| nothing | Nearly every model. Artists see a linear blend while they paint the weights, so it stays the best for those |
| `twist = true` | First for a wrist, a forearm, an upper arm or a thigh that gets thin. An elbow stays as it is |
| `skin = "mixed"` | A neck, a spine or a tail that gets thin. Dual quaternions along a bone, linear where bones branch |
| `skin = "dual"` | The same everywhere. It bulges and stretches more where bones branch |
| `joints = 8` | A model with more than four joints for a vertex, if `check --model` says that the others move it far |

`twist` puts three joints along each upper arm, forearm, thigh and shin when it draws. They take a quarter, half and
three quarters of the twist of the next bone. If a wrist has a hand below it, or a roll bone stands between, they take
their parts of the twist of the last one, and the bone between turns with it. At 170 degrees an arm whose hand is painted
near the wrist keeps 93 % of its width, and 9 % without. If the weight of the hand fades along the whole forearm it is
less: 78 % at 150 degrees, and 26 % without. In the clips of `kits` the left forearm of the knight keeps 93 % in
`rifle_shoot`, and 42 % without. The bones need their usual names, such as `forearm.l` and `hand.l`. It has a price:

- A pose does not say how often a hand went around. So past 180 degrees the extra joints jump to the other side in one
  picture. `check --model` names each clip that goes there or almost, such as `wave` of the mannequin and
  `skeleton_wake` in `kits`, whose left foot turns that far.
- A foot whose weight goes far up the shin keeps less: the shin of the knight has 47 % in `skeleton_wake`, and 1 %
  without.
- Where a wrist and its hand share no vertex, as in `skeleton` and `skeleton-mage`, a turn of the hand alone costs no
  width without `twist`, and with it 79 % is left at 150 degrees. In their clips the forearms still gain.
- A stiff plate that belongs to the skin, such as a bracer on a forearm, twists with it. As a mesh of its own that hangs
  on the bone it stays stiff.
- It goes only with a linear skin and four joints. A graph with both is a fault that says what to remove.

`mixed` has a price too: a bend gets rounder and larger than with linear, so an elbow or a knee can stand out like a
ball. The engine chooses the share for each vertex itself, and it cannot be set for one joint. A model painted for
linear gets worse with it: in 1,639 poses of the knight in `kits`, 0.007 % of its edges are stretched to more than twice
their length with linear, 0.035 % with mixed and 0.077 % with dual.

A map prepares what all graphs in `assets/animations` ask for, so a figure of a later cell compiles nothing. To bend
200 knights on the card of an Apple M5 Pro takes 0.22 ms linear, 0.28 ms mixed or dual, and with eight joints 0.25 ms
linear and 0.56 ms dual. `twist` draws with eight joints, linear. `dual` also takes time of the processor for its bounds,
more than `mixed`, in models with many joints.

## Elbows and knees that get thin

A linear bend of 120 degrees leaves half of the width at the joint. Give the model a shape for it:

```sh
cargo run -p agentengine-animation --example correct -- knight.glb --bone forearm.l --bend 120
```

This writes `knight-corrected.glb` and prints the table for the graph:

```toml
[correct.forearm_l_120]
bone = "forearm.l"
shape = "forearm_l_120"
bend = [69, 120]                              # Degrees at which it begins and is full.
```

- `--bend` is the largest bend in the clips. `--axis X,Y,Z` in the space of the model is for a bone that bends another
  way than an elbow or a knee. Give the new file to the next call for another joint.
- A shape from an artist works the same: any morph target of the model, and the bend at which it is right.
- It is for a joint that bends one way, such as an elbow or a knee. Only the angle counts, so at a hip or a shoulder a
  shape for a bend to the front would also come with one to the side.
- A turn around the bone does not count as a bend. The shape adds to what a clip or a face does with it.
- The shapes are made for a linear skin and go together with `twist`. With `mixed` or `dual` they are a fault.
- The overlay `correctives` shows the angle and the strength at each joint.

## Other proportions

`build = { height = 1.1, width = 0.9, head = 0.8, arms = 1.1, legs = 1.2 }` beside the `animator`, compared to the
model. Clips, held things and goals go on working, the feet stay on the ground, and steps get longer with the legs. A
sword keeps its size. A hat, a beard or eyes say `attached = { bone = "head", grows = true }`, and fit the new head.

100 characters in all directions: `animate` 0.06 ms and the poses 0.24 ms on one thread of an Apple M5 Pro.
