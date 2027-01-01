// What the screen function of a game gets, see `Function` in the render crate. It gives back the color of the pixel.
// `Numbers` is made from the first line of its file, and `near()` is in `screen.wgsl`.
//
// A point is a length on the screen: every picture is 1080 of them high, however many pixels it has. So a line of two
// points is as strong in a small picture as on a large display.
struct Pixel {
    // Points from the upper left corner of the picture, and how large all of it is.
    spot: vec2f,
    size: vec2f,
    // As the display gets it, from 0 to 1.
    color: vec3f,
    // Metres to the camera, along its view. The sky has a million.
    depth: f32,
    // Length 1, in the world: how the face is turned that is seen here. The sky has zeros.
    normal: vec3f,
    // Metres in the world. Far out this rounds to millimetres.
    place: vec3f,
    // Length 1, in the world: from here to the camera.
    eye: vec3f,
    // Metres that a point covers there, on a face that looks at the camera.
    metres: f32,
    // Points that a pixel covers. What is finer than that has to fade to its mean.
    pixel: f32,
    my: Numbers,
    // Seconds of the game.
    time: f32,
}

// How much of a line lies here, from 0 to 1. Lines go around what stands before something else, and along each edge where
// two faces meet at a clear angle. `width` is in points, half of it on each side, and 0 is no line.
fn outline(at: Pixel, width: f32) -> f32 {
    if width <= 0.0 {
        return 0.0;
    }
    // A line thinner than a pixel would come and go.
    let r = 0.5 * max(width, 1.5 * at.pixel);
    let s = 0.7071 * r;
    let votes = ae_apart(at, near(at, vec2f(r, 0.0)), r) + ae_apart(at, near(at, vec2f(-r, 0.0)), r)
        + ae_apart(at, near(at, vec2f(0.0, r)), r) + ae_apart(at, near(at, vec2f(0.0, -r)), r)
        + ae_apart(at, near(at, vec2f(s, s)), r) + ae_apart(at, near(at, vec2f(-s, s)), r)
        + ae_apart(at, near(at, vec2f(s, -s)), r) + ae_apart(at, near(at, vec2f(-s, -s)), r);
    return saturate(0.5 * votes);
}
// Whether another pixel, so many points from here, shows something else than the face that is seen here goes on with.
fn ae_apart(at: Pixel, other: Pixel, points: f32) -> f32 {
    if at.depth >= 1e6 || other.depth >= 1e6 {
        return select(0.0, 1.0, at.depth != other.depth);
    }
    let way = other.place - at.place;
    let off = abs(dot(way, at.normal));
    // It can be further away than asked, because there are only whole pixels.
    let beside = length(way - at.eye * dot(way, at.eye));
    // By the angle between both faces, so it is the same however slanted they are seen. A weak fold, as between the faces
    // of a round thing, has no line instead of one that breaks into dots: nothing up to 45 degrees, all from 66.
    let fold = smoothstep(0.3, 0.6, 1.0 - dot(at.normal, other.normal));
    // Something else behind it or before it: further out of the face than such a fold can be on a face that is seen at a
    // slant of up to 75 degrees.
    let side = max(points * at.metres, beside);
    let bent = min(length(way), 4.0 * side) * length(cross(at.normal, other.normal));
    return max(fold, smoothstep(0.55, 0.85, (off - bent) / side));
}
