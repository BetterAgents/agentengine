# How does a group of soldiers walk together and keep its formation?

<!-- world: space -->
<!-- words: squad, army, RTS, units, rows, formation, flocking, boids, crowd, march, move order, group order, many units, regiment, NavMeshAgent -->

Send them as a `Group`: one order for all, and one search for the way. They walk in rows beside each other, as fast as
the slowest. In a gate the rows become narrow and behind it wide again, and of two groups one goes first. At the goal
everybody has a place of their own that fits the ground. `has_arrived` tells when all are there.

```toml
[entities.ground]
at = [0, -0.1, 0]
mesh.box.size = [40, 0.2, 24]
material.color = "#7a8a5c"
solid = {}

[entities.north]
at = [0, 1, -6.75]
mesh.box.size = [1, 2, 10.5]
solid = {}

[entities.south]
at = [0, 1, 6.75]
mesh.box.size = [1, 2, 10.5]
solid = {}
```

```toml
# In `assets/prefabs/soldier.toml`:
mesh.capsule = { radius = 0.35, height = 1.6 }
walker = { speed = 4, lift = 0.8 }
```

```rust
// At the top of `src/state.rs`:
use agentengine_game::nav::GroupState;

// In `struct State`:
navigation: Navigation,
squad: Option<Entity>,
there: bool,

// In `Ok(Self { .. })` of `new`:
navigation: Navigation::default(),
squad: None,
there: false,

// In `step`, before the physics:
if step.tick.0 == 10 {
    let mut soldiers = Vec::new();
    for i in 0..24 {
        let at = Vec3::new(-17. + (i % 4) as f32 * 1.5, 0.8, -4. + (i / 4) as f32 * 1.5);
        soldiers.extend(step.spawn(&mut self.world, "soldier", "", at));
    }
    // `facing` and `wide` are for the front at the end. Without them they look the way they came.
    let order = Group::to(Vec3::new(13., 0., 2.)).facing(Vec3::RIGHT).wide(10.);
    self.squad = Some(order.send(&mut self.world, &soldiers));
}
step.navigate(&mut self.world, &mut self.navigation, &mut self.physics);
let squad = self.squad.and_then(|squad| self.world.get::<Group>(squad));
self.there = squad.is_some_and(|squad| squad.state == GroupState::Arrived);
```

The next `send` takes them out of this group. For one of them `walker.go(place)` does, and `walker.go(squad)` brings it
back. Archers with `walker.rank = 1` stand behind those with 0. `Group::to(house)` stops before the wall of a house.
`order.places(&self.navigation.mesh, 24, 0.35)` gives the places before the order, to draw them while the player drags.
In a flat game it is `step.navigate2`, `Vec2` and `&self.navigation.grid`.

```sh
agentengine run "step 60; shot; until there == true --max 900; expect there == true"
```
