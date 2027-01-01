//! A surface function of a game in the picture: what the engine writes around it, and what it leaves alone.
use agentengine_core::{Basis, Color, Result, Transform3D, Vec3, Vec4};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{library::cuboid, *};
use std::sync::Arc;

params! {
    /// The fields of `soft.wgsl`.
    struct Soft("soft") {
        unshaded: bool = false, normal_scale: f32 = 0., alone: bool = true, tint: Color = Color::new(1., 1., 1., 0.),
        surface: Vec4 = Vec4::new(0., 1., 0., 0.), albedo_texture: Texture = white, normal_texture: Texture = white,
        metal_texture: Texture = white,
    }
}
params! {
    /// Those of `include/function.wgsl`.
    struct Own("function") {
        unshaded: bool = false, normal_scale: f32 = 0., alone: bool = true, tint: Color = Color::new(1., 1., 1., 0.),
        surface: Vec4 = Vec4::new(0., 1., 0., 0.), numbers: Vec4 = Vec4::ZERO, albedo_texture: Texture = white,
        normal_texture: Texture = white, metal_texture: Texture = white,
    }
}

const SIZE: [u32; 2] = [64, 48];
const PLAIN: &str = "fn surface(at: Point) -> Look { return plain(at); }";
/// Green where the number says so, whatever the material is.
const GREEN: &str = "//! numbers green=1
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, at.my.green, 0.0);
    return look;
}";

fn read(name: &str, text: &str) -> Function {
    Function::read(name, &format!("shaders/{name}.wgsl"), text, &|_| Ok(())).unwrap()
}
fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}

struct Stage {
    gpu: Gpu,
    graph: Graph,
    renderer: Renderer,
    scene: Scene,
    view: View,
    floor: NodeId,
    thing: NodeId,
}
impl Stage {
    /// A turned box over a floor, both in the sun.
    fn new(samples: u32, functions: &[(&str, &str)]) -> Result<Self> {
        Self::with(Quality { samples, ..Default::default() }, 64, functions)
    }
    fn with(quality: Quality, shadow_size: u32, functions: &[(&str, &str)]) -> Result<Self> {
        let gpu = Gpu::headless()?;
        let quality = Quality { size: SIZE, shadow_size, ..quality };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        renderer.set_functions(functions.iter().map(|(name, text)| read(name, text)).collect())?;
        let mut scene = Scene::new();
        let soft = || Material::new(Soft::default());
        let floor = scene.add(Node::from(cuboid(Vec3::new(8., 0.2, 8.))?).material(soft()).at(at(0., -0.6, 0.)));
        let turned = Transform3D { basis: Basis::from_axis_angle(Vec3::UP, 0.6), ..Transform3D::IDENTITY };
        let thing = scene.add(Node::from(cuboid(Vec3::splat(1.))?).material(soft()).at(turned));
        let mut view = View { camera: at(0., 1.2, 2.6).looking_at(Vec3::ZERO, Vec3::UP).into(), ..Default::default() };
        view.projection = Projection::Perspective { fov_y: 40. };
        let sun = Directional { pose: at(2., 3., 2.).looking_at(Vec3::ZERO, Vec3::UP).into(), ..Default::default() };
        // The soft shaders take the color of the sun from the fill light.
        view.environment.sun = Some(Directional { energy: 0., ..sun });
        view.environment.fill = Some(Directional { layers: 0, ..sun });
        view.environment.shadows = Some(Shadows { distance: 20., ..Default::default() });
        view.environment.ambient = Color::WHITE;
        view.environment.ambient_energy = 0.4;
        Ok(Self { graph: Graph::new(&gpu, 0)?, gpu, renderer, scene, view, floor, thing })
    }
    fn wear(&mut self, id: NodeId, material: Material) {
        self.scene[id].material_override = Some(material);
    }
    fn load(&mut self) -> Result<()> {
        self.renderer.load(&self.gpu, &self.scene, &self.view)
    }
    fn draw(&mut self) -> Result<Vec<[u8; 4]>> {
        self.renderer.draw(&self.gpu, &mut self.graph, &self.scene, &self.view)?.0.wait(&self.gpu)?;
        Ok(self.renderer.read_back(&self.gpu)?.as_chunks::<4>().0.to_vec())
    }
}
fn own(name: &str, numbers: Vec4) -> Material {
    Material::with_function(name, Own { numbers, ..Default::default() })
}
/// How many pixels are of this kind.
fn count(picture: &[[u8; 4]], is: impl Fn([i32; 3]) -> bool) -> usize {
    picture.iter().filter(|p| is([p[0], p[1], p[2]].map(i32::from))).count()
}
fn green([r, g, b]: [i32; 3]) -> bool {
    g > r + 25 && g > b + 25
}

/// Rows and columns of bumps, so that the normal map has something to turn.
fn bumps() -> Texture {
    let texel =
        |i: usize| [[90, 128, 255, 255], [166, 128, 255, 255], [128, 90, 255, 255], [128, 166, 255, 255]][i % 4];
    let bytes = (0..64).flat_map(|i| texel(i / 8 + i)).collect();
    Texture::Image(Arc::new(Pixels { kind: TextureKind::D2, size: [8, 8, 1], format: Format::Rgba8, bytes }))
}

#[test]
fn a_function_that_changes_nothing_keeps_every_byte() -> Result<()> {
    let tint = Color::new(0.8, 0.45, 0.2, 0.3);
    let surface = Vec4::new(0.4, 0.35, 0.2, 0.1);
    let mut made = 0;
    for samples in [1, 4] {
        let mut stage = Stage::new(samples, &[("plain", PLAIN)])?;
        for (alone, unshaded, normal_scale) in
            [(true, false, 0.), (true, false, 1.), (false, false, 1.), (true, true, 0.)]
        {
            for range in [Range::Display, Range::Scene { tone: Tone::Neutral, exposure: 0. }] {
                stage.view.environment.range = range;
                let normal_texture = bumps();
                let soft = Soft { alone, unshaded, normal_scale, tint, surface, normal_texture, ..Default::default() };
                let Soft { normal_texture, .. } = soft.clone();
                let ours = Own { alone, unshaded, normal_scale, tint, surface, normal_texture, ..Default::default() };
                let thing = stage.thing;
                stage.wear(thing, Material::new(soft));
                let before = stage.draw()?;
                stage.wear(thing, Material::with_function("plain", ours));
                assert!(before == stage.draw()?, "{samples} {alone} {unshaded} {normal_scale} {range:?}");
                assert!(!alone || count(&before, |[r, _, b]| r > b + 30) > 100);
                made += 1;
            }
        }
    }
    assert_eq!(made, 16);
    Ok(())
}

#[test]
fn a_point_holds_what_its_name_says() -> Result<()> {
    const CHECK: &str = "//! numbers x=0 y=0 z=0 pixel=1
fn surface(at: Point) -> Look {
    var look = plain(at);
    let camera = vec3f(at.my.x, at.my.y, at.my.z);
    let far = distance(camera, at.place);
    let edge = max(abs(at.own.x), max(abs(at.own.y), abs(at.own.z)));
    // The box is a metre wide, turned by 0.6 about the middle of the world and seen on its corner.
    let middle = camera - vec3f(0.0, 1.2, 2.6);
    let turned = mat3x3f(cos(0.6), 0.0, -sin(0.6), 0.0, 1.0, 0.0, sin(0.6), 0.0, cos(0.6)) * at.own;
    let is_place = distance(turned, at.place - middle) < 0.01;
    let is_eye = distance(at.eye, normalize(camera - at.place)) < 0.01 && dot(at.eye, at.normal) > 0.0;
    let is_normal = abs(dot(at.normal, at.place - middle) - 0.5) < 0.01;
    let size = at.pixel / (far * at.my.pixel);
    let is_pixel = size > 0.9 && size < 12.0;
    let is_material = distance(at.color, vec3f(0.2, 0.4, 0.6)) < 0.01 && abs(at.metallic - 0.25) < 0.01
        && abs(at.roughness - 0.75) < 0.01 && distance(at.light, vec3f(0.1, 0.2, 0.3)) < 0.01;
    let is_uv = all(at.uv >= vec2f(-0.01)) && all(at.uv <= vec2f(1.01));
    let right = abs(edge - 0.5) < 0.01 && is_place && is_eye && is_normal && is_pixel && is_material && is_uv && at.time == 7.0;
    look.color = select(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), right);
    return look;
}";
    let mut stage = Stage::new(1, &[("check", CHECK)])?;
    stage.view.time = 7.;
    let pixel = 2. * (20f32).to_radians().tan() / SIZE[1] as f32;
    // From a million metres out the shaders count from another zero.
    for shift in [[0.; 3], [2048., 0., -1024.]] {
        stage.view.shift = shift;
        let ours = Own {
            unshaded: true,
            tint: Color::new(0.2, 0.4, 0.6, 0.3),
            surface: Vec4::new(0.25, 0.75, 0.1, 0.2),
            numbers: Vec4::new(0., 1.2, 2.6, pixel),
            ..Default::default()
        };
        let thing = stage.thing;
        stage.wear(thing, Material::with_function("check", ours));
        let picture = stage.draw()?;
        let wrong = count(&picture, |[r, g, b]| r > 200 && g < 100 && b < 100);
        assert!(count(&picture, green) > 300 && wrong < 8, "{wrong} of {}", count(&picture, green));
    }
    Ok(())
}

#[test]
fn a_field_that_is_no_number_leaves_a_whole_picture() -> Result<()> {
    // The numbers of the material are finite. What the function makes of them is not.
    const BROKEN: &str = "//! numbers field=0 zero=0 way=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    // The bits of what is no number, because a compiler makes 1 of zero / zero.
    var bad = bitcast<f32>(0x7fc00000u + u32(at.my.zero));
    if at.my.way == 1.0 { bad = 1.0 / at.my.zero; }
    if at.my.way == 2.0 { bad = -1.0 / at.my.zero; }
    if at.my.way == 3.0 { bad = 1e30 * (at.my.way - 2.0); }
    if at.my.way == 4.0 { bad = sqrt(at.my.zero - 1.0); }
    if at.my.way == 5.0 { bad = 1.0; }
    switch i32(at.my.field) {
        case 0: { look.color = vec3f(bad); }
        case 1: { look.metallic = bad; }
        case 2: { look.roughness = bad; }
        case 3: { look.light = vec3f(bad); }
        case 4: { look.normal = vec3f(bad); }
        case 5: { look.normal = vec3f(at.my.zero); }
        default: { look.normal = at.normal * bad; }
    }
    return look;
}";
    let mut stage = Stage::new(1, &[("broken", BROKEN)])?;
    // With mirrors and bloom one bad pixel would spread.
    stage.view.environment.range = Range::Scene { tone: Tone::Neutral, exposure: 0. };
    stage.view.environment.bloom = Some(Bloom::default());
    let thing = stage.thing;
    stage.scene[thing].visible = false;
    let empty = stage.draw()?;
    stage.scene[thing].visible = true;
    let material = own("broken", Vec4::new(9., 0., 5., 0.));
    stage.wear(thing, material.clone());
    let whole = stage.draw()?;
    for field in 0..7 {
        for way in 0..5 {
            material.edit(|own: &mut Own| own.numbers = Vec4::new(field as f32, 0., way as f32, 0.))?;
            let picture = stage.draw()?;
            let what = format!("field {field}, way {way}");
            // Nothing is black that was not, but for a color of 0, and the floor far from the box stays.
            let far = |i: &usize| i % 64 < 8 && i / 64 > 24;
            let apart =
                (0..picture.len()).filter(far).map(|i| (0..3).map(|c| picture[i][c].abs_diff(whole[i][c])).max());
            assert!(apart.max().flatten() < Some(if field == 3 { 90 } else { 6 }), "{what}");
            if field != 3 {
                assert!(count(&picture, |c| c == [255; 3]) <= count(&whole, |c| c == [255; 3]) + 20, "{what}");
            }
            if field > 3 && way != 3 {
                let same = picture.iter().zip(&whole).filter(|(a, b)| (0..3).all(|c| a[c].abs_diff(b[c]) < 3)).count();
                assert!(same > 3000, "{what}: {same}");
            }
            assert!(picture != empty, "{what}");
        }
    }
    Ok(())
}

#[test]
fn every_function_is_ready_and_a_number_compiles_nothing() -> Result<()> {
    for samples in [1, 4] {
        // Nothing wears one of them while the view loads.
        let mut stage = Stage::new(samples, &[("plain", PLAIN), ("green", GREEN), ("half", HALF)])?;
        // The second time each surface says how it moves too.
        stage.view.environment.vectors = (samples == 4).then(Arc::default);
        stage.load()?;
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        assert_eq!(count(&stage.draw()?, green), 0);
        let material = own("green", Vec4::new(1., 0., 0., 0.));
        let thing = stage.thing;
        stage.wear(thing, material.clone());
        let first = stage.draw()?;
        assert!(count(&first, green) > 300);
        assert!(first == stage.draw()?, "two pictures of the same moment");
        material.edit(|own: &mut Own| own.numbers.x = 0.)?;
        assert_eq!(count(&stage.draw()?, green), 0);
        stage.wear(thing, own("half", Vec4::ZERO));
        assert!((100..count(&first, green)).contains(&count(&stage.draw()?, green)));
        assert_eq!(stage.gpu.pipelines_made(), made);
        // A name that nobody has given to the renderer.
        stage.wear(thing, own("gren", Vec4::ZERO));
        assert!(stage.draw().unwrap_err().cause.contains("surface/gren"));
    }
    Ok(())
}

#[test]
fn functions_cost_nothing_where_there_are_none() -> Result<()> {
    let pipelines = |functions: &[(&str, &str)]| -> Result<usize> {
        let mut stage = Stage::new(1, functions)?;
        stage.load()?;
        Ok(stage.gpu.pipelines_made())
    };
    let without = pipelines(&[])?;
    // One with all lamps and one with the sun alone.
    assert_eq!([pipelines(&[("a", PLAIN)])? - without, pipelines(&[("a", PLAIN), ("b", GREEN)])? - without], [2, 4]);
    // Who cuts has a shadow of its own too.
    assert_eq!(pipelines(&[("a", HALF), ("b", GREEN)])? - without, 5);
    Ok(())
}

#[test]
fn an_edit_shows_after_a_reload_and_a_function_can_go() -> Result<()> {
    let mut stage = Stage::new(1, &[("own", GREEN)])?;
    let thing = stage.thing;
    stage.wear(thing, own("own", Vec4::new(1., 0., 0., 0.)));
    stage.load()?;
    stage.renderer.finish_loading();
    let before = stage.draw()?;
    assert!(count(&before, green) > 300);
    let red = GREEN.replace("vec3f(0.0, at.my.green, 0.0)", "vec3f(at.my.green, 0.0, 0.0)");
    stage.renderer.set_functions(vec![read("own", &red), read("more", GREEN)])?;
    stage.renderer.reload(&stage.gpu, &stage.scene, &stage.view)?;
    let made = stage.gpu.pipelines_made();
    let after = stage.draw()?;
    assert!(count(&after, green) == 0 && count(&after, |[r, g, _]| r > g + 25) > 300);
    // The new one is ready too.
    stage.wear(thing, own("more", Vec4::new(1., 0., 0., 0.)));
    assert!(stage.draw()? == before);
    assert_eq!(stage.gpu.pipelines_made(), made);
    // The scene still needs the one that goes: the old picture stays.
    stage.renderer.set_functions(vec![read("own", &red)])?;
    let fault = stage.renderer.reload(&stage.gpu, &stage.scene, &stage.view).unwrap_err();
    assert!(fault.cause.contains("surface/more"), "{fault}");
    assert!(stage.draw()? == before);
    Ok(())
}

#[test]
fn a_function_shows_in_mirrors_and_under_clouds() -> Result<()> {
    let holes = "fn surface(at: Point) -> Look { var look = plain(at); look.cut = at.own.z; return look; }";
    let functions = [("green", GREEN), ("mirror", PLAIN), ("half", HALF), ("half mirror", holes)];
    let mut stage = Stage::new(1, &functions)?;
    let (floor, thing) = (stage.floor, stage.thing);
    let steel = Vec4::new(1., 0.05, 0., 0.);
    let mut metal = Material::with_function("mirror", Own { surface: steel, ..Default::default() });
    metal.polish = true;
    stage.wear(floor, metal);
    stage.wear(thing, own("green", Vec4::new(1., 0., 0., 0.)));
    stage.scene[thing].transform.origin.y = 0.1;
    stage.view.environment.mirrors = Some(Mirrors { screen: true, ..Default::default() });
    stage.load()?;
    stage.renderer.skip = Some("polish".into());
    let without = stage.draw()?;
    stage.renderer.skip = None;
    let with = stage.draw()?;
    assert_eq!(stage.renderer.polish().map(|report| report.draws), Some(1));
    let (before, after) = (count(&without, green), count(&with, green));
    assert!(after > before + 60, "{before} and {after}");
    // So does one with holes, and the floor itself can have some.
    for (holed, polish, from, to) in [(thing, false, 20, after - 20), (floor, true, before, before + 20)] {
        let material = stage.scene[holed].material_override.clone();
        let mut half = own(if polish { "half mirror" } else { "half" }, Vec4::ZERO);
        half.polish = polish;
        half.edit(|own: &mut Own| own.surface = if polish { steel } else { own.surface })?;
        stage.wear(holed, half);
        let holes = count(&stage.draw()?, green);
        assert!((from..to).contains(&holes), "{polish}: {holes} of {before} to {after}");
        stage.scene[holed].material_override = material;
    }

    let mut stage = Stage::new(1, &[("green", GREEN)])?;
    let thing = stage.thing;
    stage.wear(thing, own("green", Vec4::new(1., 0., 0., 0.)));
    let clear = stage.draw()?;
    stage.view.environment.cover = Some(Cover { amount: 1., height: 40., size: 60., shade: 1., ..Default::default() });
    let cloudy = stage.draw()?;
    let bright = |picture: &[[u8; 4]]| picture.iter().map(|p| usize::from(p[1])).sum::<usize>();
    assert!(
        count(&cloudy, green) > 200 && bright(&cloudy) < bright(&clear),
        "{} and {}",
        bright(&cloudy),
        bright(&clear)
    );
    Ok(())
}

/// Two walls that face each other. Only the probes carry the color of one to the other.
#[test]
fn a_baked_probe_sees_the_function_and_not_the_plain_color() -> Result<()> {
    let floor = |material: Material| -> Result<[f32; 3]> {
        let mut stage = Stage::new(1, &[("green", GREEN)])?;
        let (floor, thing) = (stage.floor, stage.thing);
        stage.wear(thing, material);
        stage.scene[thing].transform.basis = Basis::from_scale(Vec3::new(4., 4., 1.));
        stage.scene[thing].transform.origin = Vec3::new(0., 1.4, -1.2);
        stage.wear(floor, Material::new(Soft::default()));
        let grid = ProbeGrid { center: Vec3::new(0., 0.6, 0.6), size: Vec3::new(3., 2., 2.), spacing: 1. };
        stage.view.environment.probes = Some(Arc::new(Probes { grids: vec![grid], ..Default::default() }));
        stage.view.camera = at(0., 2., 0.4).looking_at(Vec3::new(0., -0.5, 0.3), Vec3::UP).into();
        let picture = stage.draw()?;
        let mean = |c: usize| picture.iter().map(|p| f32::from(p[c])).sum::<f32>() / picture.len() as f32;
        Ok([mean(0), mean(1), mean(2)])
    };
    // The plain color of both is white.
    let [r, g, _] = floor(own("green", Vec4::new(1., 0., 0., 0.)))?;
    let [red, white, _] = floor(Material::new(Soft::default()))?;
    assert!((red - white).abs() < 3. && g > r + 4., "{r} {g}, and {red} {white} without");
    Ok(())
}

/// Nothing where x is above the number, along the axes of the thing.
const HALF: &str = "//! numbers edge=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, 1.0, 0.0);
    look.cut = at.own.x - at.my.edge;
    return look;
}";

#[test]
fn what_is_cut_away_is_gone_from_the_picture_and_the_shadow() -> Result<()> {
    let solid = HALF.replace("look.cut = at.own.x - at.my.edge;", "");
    for (samples, smoothing) in [(1, Smoothing::Samples), (4, Smoothing::Samples), (4, Smoothing::Best)] {
        let mut stage = Stage::with(
            Quality { samples, smoothing, ..Default::default() },
            1024,
            &[("half", HALF), ("solid", &solid)],
        )?;
        // A wall across the picture, with the sun behind it.
        let behind = at(0.5, 3., -2.).looking_at(Vec3::ZERO, Vec3::UP);
        for sun in [&mut stage.view.environment.sun, &mut stage.view.environment.fill].into_iter().flatten() {
            sun.pose = behind.into();
        }
        stage.scene.remove(stage.thing);
        let wall = Node::from(cuboid(Vec3::new(1.6, 0.9, 0.3))?).material(own("half", Vec4::ZERO));
        let thing = stage.scene.add(wall.at(at(0., 0.2, 0.)));
        let shape = |stage: &mut Stage, name: &str, from: f32| {
            stage.wear(thing, own(name, Vec4::new(from, 0., 0., 0.)));
            stage.draw()
        };
        stage.load()?;
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        let whole = shape(&mut stage, "half", 9.)?;
        let half = shape(&mut stage, "half", 0.)?;
        let none = shape(&mut stage, "half", -9.)?;
        let solid = shape(&mut stage, "solid", 0.)?;
        stage.scene[thing].visible = false;
        let empty = stage.draw()?;
        assert!(none == empty, "{samples} {smoothing:?}: with its shadow");
        // Where nothing is cut, it is the picture of a function that never cuts.
        assert!(half != whole && whole == solid);
        let [a, b] = [count(&whole, green), count(&half, green)];
        assert!(a > 500 && b.abs_diff(a / 2) < a / 20, "{samples} {smoothing:?}: {a} and {b}");
        // What lay in the shadow of the half that is gone is lit as if nothing stood there.
        let dark = |picture: &[[u8; 4]]| -> u32 {
            let floor = picture.iter().zip(&empty).filter(|(p, _)| !green([p[0], p[1], p[2]].map(i32::from)));
            floor.map(|(p, q)| u32::from(q[0].saturating_sub(p[0]))).sum()
        };
        let [a, b] = [dark(&whole), dark(&half)];
        assert!(a > 5000 && b > a / 4 && b < a * 2 / 3, "{samples} {smoothing:?}: {a} and {b}");
        assert_eq!(stage.gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_lamp_shines_through_a_hole_and_keeps_its_shadow_until_that_changes() -> Result<()> {
    let mut stage = Stage::with(Quality { samples: 1, ..Default::default() }, 64, &[("half", HALF)])?;
    // A dark room with one lamp above a roof. The camera is below that and sees the floor.
    (stage.view.environment.sun, stage.view.environment.fill, stage.view.environment.ambient_energy) = (None, None, 0.);
    stage.scene.remove(stage.thing);
    let spot = Some(Spot { shadow: true, angle: 60., attenuation: 1. });
    let down = at(0., 3., 0.).looking_at(Vec3::ZERO, Vec3::FORWARD);
    stage.scene.add(Node::from(Light { energy: 4., range: 9., spot, ..Default::default() }).at(down));
    let material = own("half", Vec4::new(9., 0., 0., 0.));
    let roof = Node::from(cuboid(Vec3::new(8., 0.1, 8.))?).material(material.clone());
    stage.scene.add(roof.at(at(0., 2., 0.)));
    // On the left and on the right of the floor.
    let lit = |picture: &[[u8; 4]]| {
        let mut sides = [0; 2];
        picture.iter().enumerate().for_each(|(i, p)| sides[i % 64 / 32] += usize::from(p[0] > 30));
        sides
    };
    assert_eq!(lit(&stage.draw()?), [0, 0]);
    material.edit(|own: &mut Own| own.numbers.x = 0.)?;
    let [left, right] = lit(&stage.draw()?);
    assert!(right > 200 && left < right / 8, "{left} and {right}");
    stage.draw()?;
    assert_eq!(stage.renderer.lamps().unwrap().redrawn, 0);
    material.edit(|own: &mut Own| own.numbers.x = 9.)?;
    assert_eq!(lit(&stage.draw()?), [0, 0]);
    Ok(())
}
