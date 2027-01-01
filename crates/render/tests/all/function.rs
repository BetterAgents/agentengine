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
        let mut stage = Stage::new(
            samples,
            &[("plain", PLAIN), ("green", GREEN), ("half", HALF), ("lift", LIFT), ("clear", CLEAR), ("lens", LENS)],
        )?;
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
        stage.wear(thing, own("lift", Vec4::ZERO));
        assert!(count(&stage.draw()?, green) > 300);
        for clear in ["clear", "lens"] {
            stage.wear(thing, own(clear, Vec4::new(0.9, 0.2, 0., 0.)));
            assert!(count(&stage.draw()?, green) > 300, "{clear}");
        }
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

/// Up by the number, and down where x is below zero.
const LIFT: &str = "//! numbers reach=0 tilt=0
fn vertex(at: Vertex) -> vec3f {
    return vec3f(0.0, at.my.reach + at.own.x * at.my.tilt, 0.0);
}
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, 1.0, 0.0);
    return look;
}";

#[test]
fn a_moved_mesh_is_where_a_node_there_would_be_with_its_shadow() -> Result<()> {
    for (samples, smoothing) in [(1, Smoothing::Samples), (4, Smoothing::Best)] {
        let solid = HALF.replace("look.cut = at.own.x - at.my.edge;", "");
        let holes = LIFT.replace("return look;", "look.cut = at.own.x; return look;");
        let functions = [("lift", LIFT), ("solid", &solid), ("holes", &holes), ("half", HALF)];
        let mut stage = Stage::with(Quality { samples, smoothing, ..Default::default() }, 1024, &functions)?;
        let behind = at(0.5, 3., -2.).looking_at(Vec3::ZERO, Vec3::UP);
        for sun in [&mut stage.view.environment.sun, &mut stage.view.environment.fill].into_iter().flatten() {
            sun.pose = behind.into();
        }
        stage.scene.remove(stage.thing);
        let wall = |y: f32, name: &str, reach: f32| -> Result<Node> {
            let mut material = own(name, Vec4::new(reach, 0., 0., 0.));
            material.reach = reach;
            Ok(Node::from(cuboid(Vec3::new(1.2, 0.5, 0.3))?).material(material).at(at(0., y, 0.)))
        };
        let mut shape = |y: f32, name: &str, reach: f32| {
            let id = stage.scene.add(wall(y, name, reach)?);
            let picture = stage.draw();
            stage.scene.remove(id);
            picture
        };
        for (moved, still) in [("lift", "solid"), ("holes", "half")] {
            let there = shape(0.3, still, 0.)?;
            assert!(count(&there, green) > 100);
            // From where the camera would not see it at all, and neither would the sun.
            for reach in [0.5, 6.] {
                let lifted = shape(0.3 - reach, moved, reach)?;
                let apart = there.iter().zip(&lifted).filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 3)).count();
                assert!(apart < 8, "{samples} {moved} {reach}: {apart}");
            }
        }
        // `reach` is in metres of the world, also for a small copy in a field of them.
        let small = |y: f32, name: &str, reach: f32| -> Result<Node> {
            let transform = Transform3D { basis: Basis::from_scale(Vec3::splat(0.1)), ..at(0., y, 0.) };
            let mesh = cuboid(Vec3::new(12., 5., 3.))?;
            let node = wall(0., name, reach)?;
            let copies = vec![Part { mesh, instance: Instance { transform, ..Default::default() } }];
            Ok(Node::from(Assembly::new(copies)?).material(node.material_override.unwrap()))
        };
        let mut field = |node: Node| {
            let id = stage.scene.add(node);
            let picture = stage.draw();
            stage.scene.remove(id);
            picture
        };
        let there = field(small(0.3, "solid", 0.)?)?;
        let lifted = field(small(0.3 - 6., "lift", 6.)?)?;
        assert!(count(&there, green) > 100);
        assert!(count(&lifted, green).abs_diff(count(&there, green)) < 8);
    }
    Ok(())
}

#[test]
fn a_surface_that_is_tilted_has_the_light_of_a_tilted_one() -> Result<()> {
    let mut stage = Stage::new(
        1,
        &[
            ("lift", &LIFT.replace("1.0, 0.0)", "0.5, 0.0)").replace("at.my.reach +", "")),
            (
                "solid",
                "fn surface(at: Point) -> Look { var look = plain(at); look.color = vec3f(0.0, 0.5, 0.0); return look; }",
            ),
        ],
    )?;
    stage.scene.remove(stage.thing);
    stage.view.camera = at(0., 2., 0.01).looking_at(Vec3::ZERO, Vec3::FORWARD).into();
    stage.view.environment.shadows = None;
    let sheet = || cuboid(Vec3::new(1.5, 0.02, 1.5));
    let mut middle = |material: Material, basis: Basis| -> Result<u8> {
        let id =
            stage.scene.add(Node::from(sheet()?).material(material).at(Transform3D { basis, ..Transform3D::IDENTITY }));
        let picture = stage.draw()?;
        stage.scene.remove(id);
        Ok(picture[24 * 64 + 32][1])
    };
    let mut seen = vec![];
    for tilt in [-0.8f32, -0.3, 0., 0.4, 0.8] {
        let turned = Basis::from_axis_angle(Vec3::new(0., 0., 1.), tilt.atan().into());
        let real = middle(own("solid", Vec4::ZERO), turned)?;
        let mut material = own("lift", Vec4::new(1., tilt, 0., 0.));
        material.reach = 1.;
        let moved = middle(material, Basis::IDENTITY)?;
        assert!(moved.abs_diff(real) < 3, "{tilt}: {moved} and {real}");
        seen.push(real);
    }
    assert!(seen[0].abs_diff(seen[4]) > 20, "{seen:?}");
    Ok(())
}

#[test]
fn a_wave_is_as_smooth_after_an_hour() -> Result<()> {
    let wave = "//! numbers reach=0.1
fn vertex(at: Vertex) -> vec3f { return vec3f(0.0, sin(at.own.x * 4.0 - at.time * 5.0) * at.my.reach, 0.0); }
fn surface(at: Point) -> Look { var look = plain(at); look.color = vec3f(0.0, 0.5, 0.0); return look; }";
    let mut stage = Stage::new(1, &[("wave", wave)])?;
    stage.scene.remove(stage.thing);
    stage.view.camera = at(0., 0.25, 0.01).looking_at(Vec3::ZERO, Vec3::FORWARD).into();
    stage.view.environment.shadows = None;
    // A pixel is half a millimetre, as in a large picture.
    stage.view.projection = Projection::Perspective { fov_y: 5. };
    // It shines flat over the slopes, so that a wrong one is seen.
    if let Some(sun) = &mut stage.view.environment.fill {
        sun.pose = at(2., 1., 0.).looking_at(Vec3::ZERO, Vec3::UP).into();
        sun.energy = 2.;
    }
    let mut material = own("wave", Vec4::new(0.1, 0., 0., 0.));
    material.reach = 0.1;
    stage.scene.add(Node::from(cuboid(Vec3::new(1.5, 0.02, 1.5))?).material(material));
    // The same place of the wave, early and late.
    let late = 3600.;
    let early = (late * 5. % std::f64::consts::TAU) / 5.;
    let mut pictures = vec![];
    for time in [early, late] {
        stage.view.time = time as _;
        pictures.push(stage.draw()?);
    }
    let apart = pictures[0].iter().zip(&pictures[1]).map(|(a, b)| a[1].abs_diff(b[1])).max();
    assert!(apart < Some(4), "{apart:?}");
    Ok(())
}

/// Green, as solid as the first number says.
const CLEAR: &str = "//! numbers alpha=1 bend=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, 0.5, 0.0);
    look.alpha = at.my.alpha;
    return look;
}";
/// The same, and it leads the eye to the right.
const LENS: &str = "//! numbers alpha=1 bend=0
fn surface(at: Point) -> Look {
    var look = plain(at);
    look.color = vec3f(0.0, 0.5, 0.0);
    look.alpha = at.my.alpha;
    look.bend = at.my.bend;
    look.normal = vec3f(0.6, 0.0, 0.8);
    return look;
}";

#[test]
fn what_is_behind_a_clear_function_is_seen_in_every_order_and_has_no_shadow_of_it() -> Result<()> {
    let solid = CLEAR.replace("    look.alpha = at.my.alpha;\n", "");
    let moved = CLEAR
        .replace("bend=0", "bend=0 reach=0")
        .replace("fn surface", "fn vertex(at: Vertex) -> vec3f { return vec3f(0.0, at.my.reach, 0.0); }\nfn surface");
    let holes = CLEAR.replace("return look;", "look.cut = at.own.x; return look;");
    let functions = [("clear", CLEAR), ("solid", &solid), ("moved", &moved), ("lens", LENS), ("holes", &holes)];
    for range in [Range::Display, Range::Scene { tone: Tone::Neutral, exposure: 0. }] {
        for samples in [1, 4] {
            let mut stage = Stage::new(samples, &functions)?;
            stage.view.environment.range = range;
            let thing = stage.thing;
            stage.scene[thing].visible = false;
            let empty = stage.draw()?;
            stage.scene[thing].visible = true;
            let wear = |name: &str, [alpha, bend]: [f32; 2], stage: &mut Stage| {
                stage.wear(thing, own(name, Vec4::new(alpha, bend, 0., 0.)));
                stage.draw()
            };
            // At 0 nothing is left of it, not even its highlight and its shadow.
            for name in ["clear", "moved", "lens", "holes"] {
                assert!(wear(name, [0., 0.], &mut stage)? == empty, "{name}");
            }
            let whole = count(&wear("solid", [1., 0.], &mut stage)?, green);
            let middle = 20 * 64 + 32;
            let at = |picture: Vec<[u8; 4]>| i32::from(picture[middle][1]) - i32::from(picture[middle][0]);
            let solid = wear("solid", [1., 0.], &mut stage)?;
            let one = wear("clear", [1., 0.], &mut stage)?;
            assert!((0..3).all(|c| one[middle][c].abs_diff(solid[middle][c]) < 2), "{range:?}");
            assert_eq!(count(&one, green), whole);
            let holes = count(&wear("holes", [1., 0.], &mut stage)?, green);
            assert!((whole / 4..whole * 4 / 5).contains(&holes), "{holes} of {whole}");
            let [none, half, all] = [0., 0.5, 1.].map(|alpha| at(wear("clear", [alpha, 0.], &mut stage).unwrap()));
            assert!(none + 10 < half && half + 10 < all, "{none} {half} {all}");
            // Without a bend the other shader mixes in the same way. All of a bend is a part of its own picture.
            let lens = wear("lens", [0.5, 0.], &mut stage)?;
            let bent = wear("lens", [0.5, 0.01], &mut stage)?;
            let apart = lens.iter().zip(&bent).map(|(a, b)| (0..3).map(|c| a[c].abs_diff(b[c])).max()).max().flatten();
            assert!(apart < Some(4), "{apart:?}");
            // Two of them, each of them added first.
            let pane = |z: f32, alpha: f32, color: [f32; 3]| -> Result<Node> {
                let tint = Color::new(color[0], color[1], color[2], 0.);
                let material = Own { tint, numbers: Vec4::new(alpha, 0., 0., 0.), ..Default::default() };
                let name = "pane";
                Ok(Node::from(cuboid(Vec3::new(1., 1., 0.05))?)
                    .material(Material::with_function(name, material))
                    .at(at_z(z)))
            };
            let text = CLEAR.replace("    look.color = vec3f(0.0, 0.5, 0.0);\n", "");
            stage.renderer.set_functions(vec![read("pane", &text)])?;
            stage.scene.remove(thing);
            let mut both = vec![];
            for near_first in [false, true] {
                let panes = [(0.5, 0.5, [1., 0., 0.]), (-0.5, 1., [0., 0., 1.])];
                let order = if near_first { [0, 1] } else { [1, 0] };
                let ids: Vec<_> = order
                    .iter()
                    .map(|i| Ok(stage.scene.add(pane(panes[*i].0, panes[*i].1, panes[*i].2)?)))
                    .collect::<Result<_>>()?;
                both.push(stage.draw()?);
                ids.into_iter().for_each(|id| _ = stage.scene.remove(id));
            }
            assert!(both[0] == both[1]);
            let [r, g, b, _] = both[0][middle].map(i32::from);
            assert!(r > g + 40 && b > g + 40, "{r} {g} {b}");
        }
    }
    Ok(())
}
fn at_z(z: f32) -> Transform3D {
    at(0., 0.2, z)
}

#[test]
fn a_bend_leads_the_eye_aside_and_takes_nothing_from_before_the_glass() -> Result<()> {
    let red = "fn surface(at: Point) -> Look { var look = plain(at); look.color = vec3f(1.0, 0.0, 0.0); return look; }";
    let mut stage = Stage::new(1, &[("lens", LENS), ("red", red)])?;
    stage.scene.remove(stage.thing);
    stage.scene.remove(stage.floor);
    stage.view.camera = at(0., 0., 3.).looking_at(Vec3::ZERO, Vec3::UP).into();
    let is_red = |[r, g, b]: [i32; 3]| r > g + 40 && r > b + 40;
    let middle = |picture: &[[u8; 4]]| {
        let columns = picture.iter().enumerate().filter(|(_, p)| is_red([p[0], p[1], p[2]].map(i32::from)));
        let all: Vec<_> = columns.map(|(i, _)| i % 64).collect();
        (all.len(), all.iter().sum::<usize>() as f32 / all.len().max(1) as f32)
    };
    // A post behind the pane, then one before it.
    for (z, is_behind) in [(-0.5, true), (0.5, false)] {
        let post = Node::from(cuboid(Vec3::new(0.2, 3., 0.1))?).material(own("red", Vec4::ZERO)).at(at(0., 0., z));
        let post = stage.scene.add(post);
        let pane = stage.scene.add(Node::from(cuboid(Vec3::new(3., 3., 0.05))?).material(own("lens", Vec4::ZERO)));
        let mut look = |bend: f32| -> Result<(usize, f32)> {
            stage.wear(pane, own("lens", Vec4::new(0.1, bend, 0., 0.)));
            Ok(middle(&stage.draw()?))
        };
        let (straight, bent) = (look(0.)?, look(1.)?);
        assert!(straight.0 > 100, "{straight:?}");
        let aside = (bent.1 - straight.1).abs();
        if is_behind {
            assert!(aside > 3. && bent.0.abs_diff(straight.0) < straight.0 / 2, "{straight:?} {bent:?}");
            assert!((look(-1.)?.1 - straight.1) * (bent.1 - straight.1) < 0.);
        } else {
            assert_eq!(straight, bent, "no second picture of it in the pane");
        }
        stage.scene.remove(post);
        stage.scene.remove(pane);
    }
    Ok(())
}
