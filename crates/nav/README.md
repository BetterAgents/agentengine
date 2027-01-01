# agentengine-nav

Paths on grids and meshes, and walkers that follow them. The same calls give the same steps on every computer.

```rust
use agentengine_core::{Aabb, Vec3};
use agentengine_nav::*;
use agentengine_world::{Transform, World};

# fn main() -> agentengine_core::Result<()> {
let v = Vec3::new;
let mut mesh = NavMesh::build(NavSettings::default(), [
    ("floor", Piece::block(Aabb::new(v(0., -1., 0.), v(20., 1., 10.)))), // Or `Piece::triangles` of a level.
    ("wall", Piece::block(Aabb::new(v(9., 0., 0.), v(1., 3., 10.)))),
])?;
mesh.put_link("gate", Link::new(v(8., 0., 5.), v(11., 0., 5.)).wait())?;

let mut world = World::default();
let guard = world.spawn("guard");
world.with(guard, Transform::at(v(2., 0., 2.))).with(guard, Walker::default().with_goal(v(18., 0., 2.)));

for _tick in 0..600 {
    for event in navigate(&mut world, &mesh, 1. / 60.) { // Once in each step of the game.
        if let Happened::WaitsAtLink(_name) = event.happened {
            world.get_mut::<Walker>(event.entity).unwrap().cross(); // The gate is open now.
        }
    }
}
assert!(world.get::<Walker>(guard).unwrap().has_arrived());
assert!(mesh.path(v(2., 0., 2.), v(18., 0., 2.))?.length() > 16.);
mesh.open_link("gate", false);
println!("{}", mesh.explain(v(2., 0., 2.), v(18., 0., 2.)).unwrap()); // Why not, and what to do about it.

let mut grid = Grid::parse("
    ...#.
    .5.#.
    .....")?; // `#` is blocked, `5` costs as much as five.
let cell = agentengine_core::Vec2i::new;
assert_eq!(grid.path(cell(0, 0), cell(4, 2))?.last(), Some(&cell(4, 2)));
assert!(grid.distances(cell(0, 0), 3.).cells().count() < 13); // Where can it go with 3 moves?
grid.block(cell(3, 0));
assert_eq!(grid.path(cell(0, 0), cell(4, 2)), Err(NoPath::Islands));
# Ok(())
# }
```

- For grids see also `open`, `set_costs`, `line_of_sight`, `smooth` and `flow` for many with one goal.
- On a mesh `put` and `remove` pieces, also `Piece::zone` for mud. See also `path_near`, `path_for`, `shortest`
  (by length alone), `reachable`, `nearest`, `ray`, `random_point` and `problems` for links without ground.
- `Walker` is somebody who walks to a point or up to an entity, `Obstacle` something else to go around. With `moves:
  false` the game moves it with the velocity `wanted`, such as with a physics engine. With `approach: true` it goes as
  near as it can before it is `Stuck`. It goes on when a way opens.
- `Group::to(place).send(&mut world, &walkers)` is one order for many: one search, rows that fold where it is narrow, a
  place for each at the end, `has_arrived`. Groups take turns at a gate.
- `navigate_with` takes the `work` for each tick, bodies `passing` by, `only` to choose who walks on each mesh, and the
  `edge` of a house that somebody goes to. `explain` tells why some are stuck, one line for each cause.
- `overlay()` of a mesh or a grid and `Overlay::walkers(&world)` give lines and labels to draw.
- Call `types` at the start, so that scenes and saves know the components.

## Ground in cells

- `NavMap::new(settings, width, cells)` takes metres and known `[X, Z]` coordinates. `map.tile_count(cell)` gives
  the work to schedule. On workers call `map.prepare(cell, pieces, links)` with all geometry in `map.bounds(cell)`,
  including the margin from neighbours. Give each link to one cell. Clones share prepared work by input hash.
- On `map.mesh()` call `install` or `install_prefix` at planned ticks. `uninstall` removes a cell and its links.
  For a changing world use `prepare_scenery` and `mesh.stream(key, &map, prefixes)` with all current counts together.
  `edit_stream` changes ground across cell edges, links and costs while keeping the prepared inputs intact.
- `coarse_path` follows sides of known cells. Until the ground arrives walkers go to the edge and wait in
  `Approaching(NoPath::Unloaded)` even without `approach`. The next install makes them look again.
- Saves keep cell hashes, counts and edits. With `load_with` give the reader an `Arc<NavMap>` holding weak references
  to live batches or an `Arc<TileResolver>` to rebuild missing ones by key, map, coordinate and expected hash.

## Rules

- Points are on the ground, in metres, with Y up. Cells of a grid go to the right and forward: `(x, y)` is at
  `(x, 0, -y)` in space, see `flat` and `ground`. Walkers with a `Transform2` use `(x, y)` as it is.
- A position is at the feet. Set `lift` if the transform is somewhere else. A walker has no parent, or one at the
  origin without a turn, such as a level that holds it.
- The mesh is made for one radius and height. A walker may be slimmer, not wider.
- Without a map, a mesh saves its settings, pieces, links and `version` and rebuilds on load. The hash counts changes.
  What walkers and groups remember is in their components, so a save in the middle of a crowd goes on the same.
- `work` limits the searches of a tick. One goal for many costs less. Who waits keeps an old path until tiles change.
- Who is in a door goes first, and so does who comes out of it. Where nobody can get past anybody, such as in an
  alley, walkers squeeze past each other after their `patience`, and only there they overlap much.
- Where all ground costs the same, a path is the shortest one on the map. With costs it can be longer.

## How fast

`cargo run --release -p agentengine-nav --example nav_times` on an Apple M5 Pro:

| | |
|---|---|
| a path on a grid of 512x512 cells, one fifth blocked | 0.5 ms, in rooms with costs 3.1 ms |
| a flow field for that grid; where one gets in 20 moves | 8 ms; 0.1 ms |
| a mesh of 200x200 m from 100,000 triangles; one crate more | 21 ms; 1.9 ms |
| 1,000 paths of 105 m across it | 21 ms |
| a tick with 1,000 walkers on one thread. In a window several can [share](../core/src/jobs/team.rs) it | 2.7 ms |

The examples `pictures`, `crowds` and `groups` draw to a folder. The last two also print times.
