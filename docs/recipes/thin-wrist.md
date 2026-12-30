# Why does a wrist or a forearm get thin when it twists, and an elbow when it bends?

<!-- world: space -->
<!-- words: twist, wrist, forearm, candy wrapper, skinning, linear blend skinning, LBS, dual quaternion, DQS, volume loss, thin arm, thin elbow, thin knee, collapsing joint, corrective shape, corrective blend shape, twist bone, roll bone, skin weights, deformation -->

A linear skin loses width where a bone twists against the next one. `twist = true` in the graph of the figure spreads
the twist along the arms and legs, with a skin that stays linear. The graphs of `animation/person` have it. A graph that
a game has changed or written itself does not get it from `agentengine add`: write `twist = true` under `[figure]`
there.

First `agentengine add character/knight`. Here two knights aim, which turns the left hand far around, and the right one
has it.

```toml
# In `assets/animations/aiming.toml`:
clips_from = "animations/person.glb"
start = "aim"
[states.aim]
clip = "rifle_aim"

# In `assets/animations/twisting.toml`:
clips_from = "animations/person.glb"
start = "aim"
[states.aim]
clip = "rifle_aim"
[figure]
twist = true
```

```toml
[entities.left]
at = [-0.6, 0, 7]
transform.rotation = [0, 180, 0]
animator = { model = "models/knight.glb", graph = "aiming" }

[entities.right]
at = [0.6, 0, 7]
transform.rotation = [0, 180, 0]
animator = { model = "models/knight.glb", graph = "twisting" }

# In place of the old one, all of it:
[entities.camera]
at = [0, 0.9, 9.2]
camera.fov = 36
```

The first line tells in words which limbs get thin, in which clip, and what `twist` helps. Ask it for your own model
before you change anything. The second one shows both.

```sh
agentengine check --model models/knight.glb --graph twisting
agentengine run "step 30; expect world/left/animator/state == aim; expect world/right/animator/state == aim; shot"
```

```text
lowerarm.l twists by 138° in `rifle_shoot` at 0.07 s: 42 % of the width is left, 93 % with `twist = true`
```

- An elbow or a knee that gets thin when it bends needs a shape. In the folder of the engine
  `cargo run -p agentengine-animation --example correct -- hero.glb --bone forearm.l --bend 120` writes a new model
  with it and prints the table `[correct]` for the graph. It goes together with `twist`.
- `skin = "mixed"`, dual quaternions along the bones, is for a neck, a spine or a tail. An elbow stands out more with
  it. It does not go together with `twist` or `[correct]`, and `agentengine check` says so.
- `twist` needs bones with the usual names, such as `forearm.l` and `hand.l`, and clips that twist by less than 180
  degrees. `check` names those that go further, for there the arm jumps in one picture.
