# How do I make a mesh in code, such as a building from a few numbers?

<!-- world: space -->
<!-- words: procedural mesh, generate mesh, custom mesh, vertices, triangles, vertex buffer, normals, UV, ArrayMesh, SurfaceTool, ImmediateMesh, MeshFilter, Mesh.SetVertices, ProceduralMeshComponent, extrude, CSG, tower, house, rope, pipe, fence, road, parametric -->

Write a component with the numbers, and a function that turns them into triangles. The entity then needs no `mesh`: it is
drawn, `solid = {}` gives it a collider of the same shape, and whoever changes a number, in code or in the scene file,
has the new shape in the same tick. Only the numbers are saved.

```rust
// At the end of `src/state.rs`:
/// A building of so many storeys.
#[derive(Clone, Debug, Default, Reflect, Component)]
#[reflect(default)]
pub struct Tower {
    pub floors: u32,
    /// In metres.
    pub width: f32,
}

impl MeshSource for Tower {
    /// In metres from the entity, which stands on the ground.
    fn mesh(&self, mesh: &mut MeshBuilder) {
        let (half, top) = (self.width / 2., self.floors as f32 * 3.);
        mesh.cuboid(Vec3::new(0., top / 2., 0.), Vec3::new(self.width, top, self.width)); // middle and size
        for floor in 1..self.floors {
            mesh.cuboid(Vec3::new(0., floor as f32 * 3., 0.), Vec3::new(self.width + 0.3, 0.2, self.width + 0.3));
        }
        // All that follows has the material of this file.
        mesh.material("roof");
        let corner = [(-half, half), (half, half), (half, -half), (-half, -half)].map(|(x, z)| Vec3::new(x, top, z));
        for i in 0..4 {
            // The corners of a triangle go against the clock, seen from outside.
            mesh.triangle(corner[i], corner[(i + 1) % 4], Vec3::new(0., top + 2., 0.));
        }
    }
}
// In `types`:
types.add_mesh::<Tower>();
```

```toml
[entities.tower]
at = [16, 0, -14]
tower = { floors = 4, width = 5 }
material = { color = "#c98a5e", roughness = 0.9 }   # for all before the first `mesh.material`
solid = {}
```

```toml
# In `assets/materials/roof.toml`:
color = "#6b2f2a"
roughness = 0.7
```

`cylinder`, `tube` along points, `extrude` of a ground plan, `quad` and `points` make more, and `at`, `color` and
`smooth` hold for what follows. The same fields have to give the same mesh at all times: chance comes from a seed that is a
field, and what depends on another entity, such as the end of a rope, is written into a field in `step`. Equal ones are
drawn at once, so many towers of a few sizes cost little. For stones, trees and hills there are `terrain` and `scatter`.

```sh
agentengine run "step 5; expect world/tower/collider there; set world/tower/tower/floors 6; step 5; shot --eye 0,14,10 --target 16,9,-14"
```
