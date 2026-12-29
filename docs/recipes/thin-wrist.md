# Why does a wrist or a forearm get thin when it twists, and an elbow when it bends?

<!-- world: space -->
<!-- words: twist, wrist, forearm, candy wrapper, skinning, linear blend skinning, LBS, dual quaternion, DQS, volume loss, thin arm, thin elbow, thin knee, collapsing joint, corrective shape, corrective blend shape, twist bone, roll bone, skin weights, deformation -->

A linear skin loses width where a bone twists against the next one. `twist = true` in the graph of the figure spreads
the twist along the arms and legs, with a skin that stays linear. Here two mannequins wave, the right one with it.

```toml
# In `assets/animations/twisting.toml`:
start = "wave"
[states.wave]
clip = "wave"
[figure]
twist = true
```

```toml
[entities.left]
at = [-0.75, 0, 2]
transform.rotation = [0, 180, 0]
animator = { model = "mannequin", state = "wave" }

[entities.right]
at = [0.75, 0, 2]
transform.rotation = [0, 180, 0]
animator = { model = "mannequin", graph = "twisting" }

# In place of the old one, all of it:
[entities.camera]
at = [0, 1.3, 5]
camera.fov = 36
```

The first line tells in words which limbs get thin, in which clip, and what `twist` helps. Ask it for your own model
before you change anything. The second one shows the worst moment.

```sh
agentengine check --model mannequin --graph twisting
agentengine run "step 92; expect world/left/animator/state == wave; expect world/right/animator/state == wave; shot"
```

```text
forearm.r twists by 116° in `wave` at 1.53 s: 53 % of the width is left, 97 % with `twist = true`
```

- An elbow or a knee that gets thin when it bends needs a shape. In the folder of the engine
  `cargo run -p agentengine-animation --example correct -- hero.glb --bone forearm.l --bend 120` writes a new model
  with it and prints the table `[correct]` for the graph. It goes together with `twist`.
- `skin = "mixed"`, dual quaternions along the bones, is for a neck, a spine or a tail. An elbow stands out more with
  it. It does not go together with `twist` or `[correct]`, and `agentengine check` says so.
- `twist` needs bones with the usual names, such as `forearm.l` and `hand.l`, and clips that twist by less than 180
  degrees.
