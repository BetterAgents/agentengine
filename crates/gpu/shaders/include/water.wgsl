#include "water_grid.wgsl"

@vertex
fn vs(in: VertexIn) -> Varyings {
    return water_vertex(in);
}
