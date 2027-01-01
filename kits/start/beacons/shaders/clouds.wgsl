//! numbers size=17 speed=0.9 white=0.55
// The mist far below the station, which drifts.
fn surface(at: Point) -> Look {
    var look = plain(at);
    let way = vec2f(at.time * at.my.speed, at.time * at.my.speed * 0.35);
    let high = hills2((at.place.xz + way) / at.my.size, 256);
    let fine = hills2((at.place.xz + way * 1.6) / (at.my.size * 0.37), 256);
    let cloud = smoothstep(0.38, 0.8, high * 0.72 + fine * 0.28);
    look.color = mix(at.color, vec3f(0.86, 0.91, 1.0), cloud * at.my.white);
    return look;
}
