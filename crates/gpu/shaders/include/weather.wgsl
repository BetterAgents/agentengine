// Stone, wood and metal weather according to the shape of their mesh.
struct WeatherSurface {
    color: vec3f,
    rough: f32,
    metal: f32,
    slope: vec3f,
}

// One integer holds signed bend and exposure. Another holds the direction of the face.
// Resolve uprightness for this instance, independently of the shading normal and texture mapping.
// What reaches a pixel is a preference for this weather and how much of it can stay.
fn weather_masks(packed: vec2f) -> vec2f {
    let shape = unpack4x8unorm(u32(packed.x));
    let local = unpack4x8unorm(u32(packed.y)).xyz * 255.0 - 127.0;
    let direction = unit_or_zero(NORMAL_TO_VIEW * local);
    let up = dot(direction, frame.view[1].xyz);
    let above = smoothstep(-0.13, 0.91, up);
    let bend = (shape.x * 255.0 - 127.0) / 127.0;
    let pocket = saturate(bend);
    let ridge = saturate(-bend);
    let air = shape.y;
    switch u32(materials[MATERIAL].rise.x) {
        case 1u: {
            return vec2f(0.045 + 0.4 * above + 0.36 * pocket - 0.07 * ridge + 0.16 * (1.0 - air),
                         smoothstep(-0.72, -0.16, up));
        }
        case 2u: {
            return vec2f(0.51 * above + 0.27 * pocket - 0.13 * ridge + 0.16 * (1.0 - air), above);
        }
        case 3u: {
            return vec2f(0.27 + 0.18 * above + 0.32 * pocket - 0.14 * ridge + 0.21 * (1.0 - air), 1.0);
        }
        default: {
            return vec2f(0.19 * air + 0.12 * above + 0.39 * ridge - 0.38 * pocket, 1.0);
        }
    }
}

// Distance in metres to the still sheet. A positive reach is a material's own waterline. An
// inferred neighbour can also be a turned rectangle (-1) or an ellipse (-2). It only informs
// the weather. It never switches on the wet shader or follows ripples.
fn weather_distance(at: vec3f) -> f32 {
    let m = materials[MATERIAL];
    if m.waterline.y == 0.0 {
        return 100.0;
    }
    if m.waterline.y > 0.0 {
        return water_distance(at, m.waterline.x, m.water_area);
    }
    let east = m.rise.zw;
    let offset = at.xz - (m.water_area.xy - frame.origin.xz);
    let local = abs(vec2f(dot(offset, east), dot(offset, vec2f(-east.y, east.x))));
    let size = m.water_area.zw;
    let sides = local - size;
    var edge = length(max(sides, vec2f(0.0))) + min(max(sides.x, sides.y), 0.0);
    if m.waterline.y == -2.0 {
        let radius = length(local / max(size, vec2f(0.0001)));
        edge = (radius - 1.0) * select(min(size.x, size.y), length(local) / max(radius, 1e-6), radius > 1e-6);
    }
    let above = at.y - (m.waterline.x - frame.origin.y);
    return length(max(vec2f(edge, above), vec2f(0.0))) + min(max(edge, above), 0.0);
}

// Each corner of the simplex contributes one smooth bump. Return its slope with the value, so
// the tiny leaves on the surface can catch light without more samples or another texture.
fn weather_bump(cell: vec3i, d: vec3f, period: i32) -> vec4f {
    let g = unpack4x8unorm(scatter(cell & vec3i(period - 1))).xyz * 2.0 - 1.0;
    let radius = max(0.5 - dot(d, d), 0.0);
    let h = dot(g, d);
    return vec4f(g * radius - 8.0 * h * d, h * radius) * (radius * radius * radius);
}

fn weather_noise(point: vec3f, period: i32) -> vec4f {
    let skew = point + dot(point, vec3f(1.0 / 3.0));
    let cell = vec3i(floor(skew));
    let part = fract(skew);
    let d = part - dot(part, vec3f(1.0 / 6.0));
    let order = vec3f(step(d.y, d.x), step(d.z, d.y), 1.0 - step(d.z, d.x));
    let first = min(order, 1.0 - order.zxy);
    let last = max(order, 1.0 - order.zxy);
    return (weather_bump(cell, d, period)
          + weather_bump(cell + vec3i(first), d - first + 1.0 / 6.0, period)
          + weather_bump(cell + vec3i(last), d - last + 1.0 / 3.0, period)
          + weather_bump(cell + 1, d - 0.5, period)) * 41.0;
}

struct WeatherGrain {
    noise: vec3f,
    slope: vec3f,
}

// Patches, tufts and grain. Fade a scale as it gets smaller than a pixel. With the turn and
// skew below a 1024 m step along any world axis is a whole number of periods at all three scales.
fn weather_grain(view: vec3f, pixel: f32) -> WeatherGrain {
    let at = mat3_from4(frame.inv_view) * view + eye_in_box(vec3f(1024.0));
    let turn = mat3x3f(vec3f(2.0, -1.0, 2.0), vec3f(2.0, 2.0, -1.0), vec3f(-1.0, 2.0, 2.0)) * 0.375;
    let p = turn * at;
    let broad = hills3(p + vec3f(5.37, 1.67, -9.4), 128) - 0.5;
    let tuft = weather_noise(p * 5.0 + broad * vec3f(-2.7, 0.4, 1.9), 128)
        * (1.0 - smoothstep(0.036, 0.13, pixel));
    let fine = weather_noise(p * 56.0 + tuft.w * vec3f(0.2, -0.5, 0.7), 1024)
        * (1.0 - smoothstep(0.004, 0.014, pixel));
    let slope = mat3_from4(frame.view) * (transpose(turn) * (tuft.xyz * 0.047 + fine.xyz * 0.12));
    return WeatherGrain(vec3f(broad, tuft.w, fine.w), slope);
}

// The height map adds relief within each pocket. Work before the second layer so a painted
// motif, a decal or a snow cap can still cover the weather, then let rain wet the whole surface.
fn worn_surface(view: vec3f, shape: vec2f, height: f32, pixel: f32, base: WeatherSurface) -> WeatherSurface {
    let m = materials[MATERIAL];
    let at = mat3_from4(frame.inv_view) * view + frame.camera;
    let flecks = weather_grain(view, pixel);
    let grain = flecks.noise;
    let pattern = dot(grain, vec3f(0.65, 0.56, 0.33));
    let low = 0.5 - height;
    let distance = weather_distance(at);
    let reach = select(1.35, max(0.4, 3.0 * m.waterline.y), m.waterline.y > 0.0);
    let near = 1.0 - smoothstep(0.0, reach, distance);
    let dry = smoothstep(-0.07, 0.17, distance);
    let amount = m.rise.y * shape.y;
    var out = base;
    switch u32(m.rise.x) {
        case 1u: {
            // Moss favours a damp shelf or a sheltered seam. Only flecks take on a dry, bare face.
            let seed = shape.x + 0.195 * near + 0.55 * low + pattern;
            let cover = amount * dry * smoothstep(0.415, 0.605, seed);
            let tips = saturate(0.48 + grain.y * 0.8 + grain.z * 1.1 - 0.75 * low - near * 0.13);
            let leaf = mix(vec3f(0.112, 0.162, 0.054), vec3f(0.455, 0.505, 0.215), tips);
            out.color = mix(base.color, leaf * (0.72 + base.color * 0.54), 0.89 * cover);
            out.rough = mix(base.rough, 0.88, cover);
            out.metal *= 1.0 - cover;
            out.slope = mix(base.slope, base.slope * 0.63 - flecks.slope, cover);
        }
        case 2u: {
            // Dust settles on ledges. Water washes it away, and exposed rims collect less.
            let seed = shape.x + 0.38 * low + pattern;
            let dust = amount * smoothstep(0.16, 0.72, seed) * (1.0 - near);
            let powder = vec3f(0.76, 0.681, 0.558) * (1.0 + grain.z * 0.25);
            out.color = mix(base.color, powder, dust * 0.59);
            out.rough = mix(base.rough, 0.94, dust);
            out.metal *= 1.0 - dust;
            out.slope *= 1.0 - dust * 0.52;
        }
        case 3u: {
            // Even without standing water, shaded hollows stay damp while proud parts dry.
            let seed = shape.x + 0.61 * near + 0.38 * low + pattern;
            let damp = amount * smoothstep(0.19, 0.72, seed);
            out.color *= 1.0 - 0.285 * damp * (1.0 - base.metal);
            out.rough *= 1.0 - 0.51 * damp;
        }
        default: {
            // Scratches catch the light on exposed corners and on the high parts of the map.
            let seed = shape.x - 0.2 * near - 0.77 * low + pattern;
            let rubbed = amount * smoothstep(0.39, 0.73, seed);
            out.color = mix(base.color, vec3f(0.85, 0.79, 0.68), 0.47 * rubbed);
            out.rough = mix(base.rough, max(0.14, base.rough * 0.51), rubbed);
            out.slope *= 1.0 - 0.35 * rubbed;
        }
    }
    return out;
}
