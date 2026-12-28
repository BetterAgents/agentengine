// Farthest linear depth of a completely covered cell, top row first.
struct DepthCamera {
    x: vec4f, y: vec4f, z: vec4f,
    projection: vec4f, // inverse half extents, shift times inverse half extents
    near: f32,
}
@group(1) @binding(0) var<uniform> depth_camera: DepthCamera;
@group(1) @binding(1) var depth_cells: texture_2d<u32>;

fn behind_blockers(center: vec3f, extent: vec3f) -> bool {
    let c = depth_camera;
    let p = vec4f(center, 1.);
    let at = vec3f(dot(c.x, p), dot(c.y, p), -dot(c.z, p));
    // Bound the box in camera space. Allow for rounding before cancellation
    // between world coordinates and the translation of a distant camera.
    let span = vec4f(extent, 0.);
    let e = span + (span + abs(p)) * 2e-6;
    let reach = vec3f(dot(abs(c.x), e), dot(abs(c.y), e), dot(abs(c.z), e)) + vec3f(1e-4);
    let front = at.z - reach.z;
    let back = at.z + reach.z;
    if !(front > c.near && all(reach >= vec3f(0.)) && all(abs(at) + reach < vec3f(1e30))) { return false; }

    // Either face can give the outermost slope, depending on which side
    // of the eye the box lies. Expand both edges before rounding to cells.
    let edges = vec4f(at.xy - reach.xy, at.xy + reach.xy);
    let a = edges / front;
    let b = edges / back;
    let lo = min(a.xy, b.xy) * c.projection.xy - c.projection.zw;
    let hi = max(a.zw, b.zw) * c.projection.xy - c.projection.zw;
    if !all(abs(vec4f(lo, hi)) < vec4f(1e30)) { return false; }
    let pad = (vec2f(1.) + abs(c.projection.zw) + max(abs(lo), abs(hi))) * 2e-6;
    let first = vec2f(lo.x, -hi.y) - pad;
    let last = vec2f(hi.x, -lo.y) + pad;
    if !(all(first <= last) && all(first <= vec2f(1.)) && all(last >= vec2f(-1.))) { return false; }
    let size = vec2f(256., 144.);
    var begin = vec2u(max((first + vec2f(1.)) * (size * 0.5), vec2f(0.)));
    var end = vec2u(min((last + vec2f(1.)) * (size * 0.5), size - vec2f(1.)));
    if any(begin > end) { return false; }
    // Large boxes use conservative groups from the same CPU image. Each
    // group includes the entire covered region and can only keep more draws.
    var offset = vec2u(0u);
    if any(end - begin >= vec2u(4u)) {
        offset = vec2u(0u, 144u);
        begin /= 4u;
        end /= 4u;
        if any(end - begin >= vec2u(4u)) {
            offset.x = 64u;
            begin /= 4u;
            end /= 4u;
            if any(end - begin >= vec2u(4u)) {
                offset.x = 80u;
                begin /= 4u;
                end /= 4u;
            }
        }
    }
    for (var y = begin.y; y <= end.y; y++) {
        for (var x = begin.x; x <= end.x; x++) {
            let bits = textureLoad(depth_cells, offset + vec2u(x, y), 0).x;
            // A hole (+infinity), a tie or an invalid depth keeps the draw.
            if bits < bitcast<u32>(c.near) || bits >= bitcast<u32>(front) { return false; }
        }
    }
    return true;
}
