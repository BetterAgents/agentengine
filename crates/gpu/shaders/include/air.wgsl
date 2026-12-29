// Air that one can see. It takes away a part of the light behind it, and throws that of the sun and the lamps to the eye.
//
// `air.wgsl` has worked out both for a grid in front of the camera, from the eye up to each place. Every surface, the sky
// and the particles look up their own place there, so nothing needs a second pass. The grid ends somewhere. From there on
// a formula goes on without local shadow maps, so what is far away and the sky behind it fade into the same color.
#include "frame.wgsl"
#include "cover.wgsl"

// 1 in a picture with air. 2 is for something that only adds its light: the air before it is in the picture already.
override AIR: u32 = 0u;

// For the way from the eye to each place: the mean color of the air on it, and how thick it is. The part of the light
// that is left is exp(-thickness). Both are smooth along the way, where a sum of light would bend at every slice.
@group(2) @binding(5) var air_seen: texture_3d<f32>;

// Between 0 at the eye and 1 at the end of the grid. The slices get thicker with the distance.
fn air_slice(depth: f32) -> f32 {
    return log2(1.0 + depth * frame.air.depth.x) * frame.air.depth.y;
}
fn air_depth(slice: f32) -> f32 {
    return (exp2(slice / frame.air.depth.y) - 1.0) / frame.air.depth.x;
}

// How much of the light goes on in a direction, `turned` being the cosine between that and its own (Henyey and
// Greenstein, 1941). The sum over all directions is 1.
fn air_phase(turned: f32) -> f32 {
    let g = frame.air.scatter;
    let part = 1.0 + g * g - 2.0 * g * turned;
    return (1.0 - g * g) / (4.0 * PI * part * sqrt(part));
}

// Compared to the air at the ground. `height` is above that.
fn air_thinner(height: f32) -> f32 {
    return exp(-max(height, 0.0) * frame.air.thinner);
}
// The sum of `air_thinner` from the ground up to a height.
fn air_column(height: f32) -> f32 {
    return select((1.0 - air_thinner(height)) / max(frame.air.thinner, 1e-9), height, height < 0.0);
}
// The mean of `air_thinner` between two heights.
fn air_between(a: f32, b: f32) -> f32 {
    if abs(b - a) * frame.air.thinner < 0.02 {
        return air_thinner(0.5 * (a + b));
    }
    return (air_column(b) - air_column(a)) / (b - a);
}
// Above the ground of the air, of a point in view space.
fn air_height(point: vec3f) -> f32 {
    return dot(vec3f(frame.inv_view[0].y, frame.inv_view[1].y, frame.inv_view[2].y), point) + frame.air.height;
}

// The same soft sides seen by a light and by the eye. `own` is in a box from -1 to 1.
fn cloud_inside(own: vec3f, edge: f32, ball: bool) -> f32 {
    let soft = 1.0 - smoothstep(vec4f(1.0 - edge), vec4f(1.0), vec4f(abs(own), length(own)));
    return select(soft.x * soft.y * soft.z, soft.w, ball);
}

// Sunlight reaches the top of the mist before it reaches the point. Unlike a shadow map, this column never fades.
fn mist_through(point: vec3f) -> f32 {
    if frame.mist_sun == 0.0 {
        return 1.0;
    }
    if frame.air.thinner == 0.0 {
        // Constant density all the way to the sky.
        return 0.0;
    }
    let above = max(1.0 / frame.air.thinner - air_column(air_height(point)), 0.0);
    return exp(-above * frame.mist_sun);
}

// The light that thick air has at the end if nothing casts a shadow. `way` leads from the eye into the picture.
fn air_open(way: vec3f) -> vec3f {
    return frame.air.color * (frame.air.ambient + frame.air.sun * air_phase(dot(way, frame.air.sun_way)));
}

// In the air, two parallel lights share a direction. Keep an independent fill at full strength.
fn covered_air_sun(through: f32) -> vec3f {
    if !fill_is_sun() && dot(frame.sun, frame.fill) > 0.999 {
        return max(vec3f(0.0), frame.air.sun - frame.sun_color * (1.0 - through));
    }
    return frame.air.sun * through;
}

// Past the last slice there are no local shadow maps, but the clouds still reach the air.
// Sample the middle of each half of the scattered light. In thick fog this puts both samples
// close to the grid even when the far end is a kilometre away.
fn air_cover(start: vec3f, way: vec3f, more: f32, rate: f32) -> f32 {
    let a = air_height(start);
    let b = air_height(start + way);
    let plane = frame.air.height + (frame.cover_height - frame.camera.y);
    if min(a, b) >= plane || more >= 1.0 || frame.cover.w == 0.0 {
        return 1.0;
    }
    let depth = frame.air.density * length(way);
    let thickness = depth * air_between(a, b);
    // In mist, light arriving from the sun can grow faster than light towards the eye falls.
    // Count from the brighter end so the exponential always decays, even with a grazing sun.
    let reverse = rate < -0.0001;
    let slope = select(0.0, abs(rate), abs(rate) > 0.0001);
    let fall = slope * thickness;
    var scattered = 1.0 - more;
    if rate != 1.0 {
        scattered = 1.0 - exp(-fall);
    }
    // Only air below the cloud can lie in its shadow. Split in scattered light, so that
    // crossing the plane cannot switch the shadow of half the column in a single pixel.
    var below = vec2f(0.0, 1.0);
    if max(a, b) > plane {
        let first = select(a, b, reverse);
        let last = select(b, a, reverse);
        let part = depth * ((plane - first) / (last - first)) * air_between(first, plane);
        var split = part / max(thickness, 1e-12);
        if fall > 0.001 {
            split = (1.0 - exp(-slope * part)) / scattered;
        }
        split = saturate(split);
        below = select(vec2f(split, 1.0), vec2f(0.0, split), first < plane);
    }
    let weight = below.y - below.x;
    var t = vec2f(below.x) + weight * vec2f(0.25, 0.75);
    if fall > 0.001 {
        t = -log(max(vec2f(1e-7), vec2f(1.0) - t * scattered)) / fall;
    }
    if reverse {
        t = vec2f(1.0) - t;
    }
    if abs(b - a) * frame.air.thinner >= 0.02 {
        let column = mix(vec2f(air_column(a)), vec2f(air_column(b)), t);
        let height = -log(max(vec2f(1e-7), vec2f(1.0) - column * frame.air.thinner)) / frame.air.thinner;
        t = saturate((select(column, height, column > vec2f(0.0)) - vec2f(a)) / (b - a));
    }
    // Each stands for all the air around it. Far away that is many clouds, whose edges no eye could tell apart.
    let around = length(way) * abs(t.y - t.x);
    let through = 0.5 * (cover_around(start + way * t.x, around) + cover_around(start + way * t.y, around));
    return mix(1.0, through, weight);
}

// The light of the air between the eye and a point in view space, and the part of the light behind that gets through.
fn air_before(place: vec3f) -> vec4f {
    let c = frame.clip;
    // The old fog hides all that is behind its end, and so the air there too. Without this the sky, which has no fog, would
    // have more air before it than the land that vanishes in front of it.
    var point = place;
    let reach = frame.air.depth.w;
    if c[2].w == 0.0 {
        point.z = max(point.z, -reach);
    } else {
        point *= min(1.0, reach / max(length(point), 1e-6));
    }
    let depth = -point.z;
    let end = frame.air.depth.z;
    let at = vec2f(c[0].x, c[1].y) * point.xy + c[2].xy * point.z + c[3].xy;
    let picture = at * vec2f(1.0, -1.0) / (c[2].w * point.z + c[3].w) * 0.5 + 0.5;
    // The outermost texels lie on the sides of the grid.
    let size = vec3f(textureDimensions(air_seen));
    let texel = (vec3f(picture, air_slice(clamp(depth, 0.0, end))) * (size - 1.0) + 0.5) / size;
    let held = textureSampleLevel(air_seen, linear_clamp, texel, 0.0);
    var left = exp(-held.a);
    var light = held.rgb * (1.0 - left);
    if depth > end && frame.air.density > 0.0 {
        // A parallel projection has an eye for each pixel.
        let eye = select(vec3f(0.0), vec3f(point.xy, 0.0), c[2].w == 0.0);
        let start = mix(eye, point, end / depth);
        let way = point - start;
        let long = length(way);
        let more = exp(-frame.air.density * long * air_between(air_height(start), air_height(point)));
        if frame.mist_sun > 0.0 {
            // Beyond the grid, measure along the ray in optical depth. The light from the sun grows exponentially
            // as we climb out of the mist, while the light on the way back to the eye falls exponentially.
            let rise = (air_height(point) - air_height(start)) / long;
            let rate = 1.0 - rise * frame.mist_sun / frame.air.density;
            let first = mist_through(start);
            var sun = first * (frame.air.density * long * air_between(air_height(start), air_height(point)));
            if abs(rate) > 0.0001 {
                sun = (first - more * mist_through(point)) / rate;
            }
            var from_sun = frame.air.sun * air_phase(dot(way / long, frame.air.sun_way));
            if COVER {
                from_sun = covered_air_sun(air_cover(start, way, more, rate)) * air_phase(dot(way / long, frame.air.sun_way));
            }
            light += left * frame.air.color * (frame.air.ambient * (1.0 - more) + from_sun * clamp(sun, 0.0, 1.0 - more));
        } else if COVER {
            let sun = covered_air_sun(air_cover(start, way, more, 1.0));
            let open = frame.air.color * (frame.air.ambient + sun * air_phase(dot(way / long, frame.air.sun_way)));
            light += open * (left * (1.0 - more));
        } else {
            light += air_open(way / long) * (left * (1.0 - more));
        }
        left *= more;
    }
    if !SCENE_LIGHT {
        // In the range of the display nothing is brighter than white. So a strong beam ends there, in its own color.
        let most = max(max(light.r, light.g), max(light.b, 1e-6));
        light *= soft_end(vec3f(most)).x / most;
    }
    return vec4f(light, left);
}

// Air makes wide and dark gradients, where one can see the steps from one of the 256 values to the next. A pattern as
// strong as half a step hides them. It stands still ("interleaved gradient noise", Jimenez, 2014).
fn air_grain(held: vec3f, at: vec2f) -> vec3f {
    let grain = fract(52.9829189 * fract(dot(floor(at), vec2f(0.06711056, 0.00583715)))) - 0.5;
    if SCENE_LIGHT {
        // About as wide as a step in sRGB is there.
        return max(held + sqrt(max(held, vec3f(0.0))) * (grain * 2.0 / 255.0), vec3f(0.0));
    }
    return held + grain / 255.0;
}

// Fog with the air before it, again as a color and how much it covers.
fn air_and_fog(fog: vec4f, point: vec3f) -> vec4f {
    let air = air_before(point);
    let left = (1.0 - fog.a) * air.a;
    var light = fog.rgb * (fog.a * air.a);
    if AIR == 1u {
        light += air.rgb;
    }
    return vec4f(light / max(1.0 - left, 1e-6), 1.0 - left);
}
