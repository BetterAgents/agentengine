# Numbers: `math`, in the prelude

`f64::sin` and its like can give another last digit on another computer. Then a replay, a save or a room goes
apart. These give the same everywhere:

```rust,no_run
use agentengine_game::prelude::*;
# fn lines(t: f64, target: Vec3, place: &mut Transform) {
let up = 0.3 * math::real::sin(t * 2.); // Radians, and `f64` in and out.
let turn = math::real::atan2(target.x(), target.z());
let near = math::scalar::lerp(up, turn, 0.1);
place.position = vec3(0., up, 0.); // From `f64`. `target.x()` reads one, `target.x` is the `f32` in it.
place.position.y += near as f32;
# }
```

- `math::real`: `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2(y, x)`, `tanh`, `exp`, `log` (natural), `pow(x, y)`,
  `sqrt`, `hypot(x, y)`. With an `f` at the end for `f32`: `sinf`, `cosf`, `sincosf`, `atan2f(y, x)`, `expf`, `powf`.
- `math::scalar`: `lerp(from, to, weight)`, `inverse_lerp`, `remap(value, from, to, new_from, new_to)`,
  `smoothstep(from, to, value)`, `move_toward(from, to, step)`, `clampf(value, min, max)`, `fposmod(x, y)`,
  `wrapf(value, min, max)`, `snapped(value, step)`, `deg_to_rad`, `rad_to_deg`. For angles in radians: `lerp_angle`,
  `angle_difference(from, to)`, `rotate_toward(from, to, step)`. For numbers of a `f32` the same in `math::scalar::single`.
- `+ - * / %`, `sqrt`, `abs`, `floor`, `round`, `min` and `max` of Rust are the same everywhere too.

`describe Vec3`, `Vec2`, `Quat`, `Color` and `Random` tell what those can do. Chance is `Random`, kept in the state.
