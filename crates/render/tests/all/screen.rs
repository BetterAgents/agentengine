//! A function of a game over the whole picture.
use agentengine_core::{Basis, Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Unshaded, cuboid, sphere},
    *,
};

const SIZE: [u32; 2] = [64, 48];
/// A picture is 1080 points high.
const POINTS: [f32; 2] = [1440., 1080.];
/// Far from the zero, so that the renderer has an origin of its own.
const EAST: f32 = 3000.;

fn read(name: &str, body: &str) -> Function {
    let text =
        format!("//! numbers first=1 second=2 third=3 fourth=4 fifth=5\nfn screen(at: Pixel) -> vec3f {{ {body} }}");
    Function::read(name, &format!("shaders/{name}.wgsl"), &text, &|_| Ok(())).unwrap()
}
fn screen(name: &str) -> Screen {
    let mut numbers = [0.; SCREEN_NUMBERS];
    numbers[4] = 0.5;
    Screen { shader: name.into(), numbers, size: POINTS, corner: [0.; 2], extent: POINTS }
}
struct Stage {
    gpu: Gpu,
    graph: Graph,
    renderer: Renderer,
    scene: Scene,
    view: View,
}
impl Stage {
    /// A wall without light, 10 metres away, and a box 4 metres before it. Around both is the background.
    fn new(samples: u32, smoothing: Smoothing, functions: &[(&str, &str)]) -> Result<Self> {
        let gpu = Gpu::headless()?;
        let quality = Quality { size: SIZE, samples, smoothing, shadow_size: 64, ..Default::default() };
        let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
        renderer.set_functions(functions.iter().map(|(name, body)| read(name, body)).collect())?;
        let mut scene = Scene::new();
        let paint = |color| Material::new(Unshaded { albedo: color });
        let at = |x, z| Transform3D { origin: Vec3::new(EAST + x, 0., z), ..Transform3D::IDENTITY };
        let wall = cuboid(Vec3::new(8., 6., 0.5))?;
        scene.add(Node::from(wall).material(paint(Color::new(0.2, 0.6, 0.2, 1.))).at(at(0., -10.25)));
        scene.add(Node::from(cuboid(Vec3::splat(2.))?).material(paint(Color::new(0.8, 0.2, 0.2, 1.))).at(at(0., -7.)));
        let mut view = View { camera: at(0., 0.).into(), ..Default::default() };
        view.projection = Projection::Perspective { fov_y: 60. };
        view.environment.background = Color::new(0., 0., 1., 1.);
        Ok(Self { graph: Graph::new(&gpu, 0)?, gpu, renderer, scene, view })
    }
    fn draw(&mut self) -> Result<Vec<[u8; 4]>> {
        self.renderer.draw(&self.gpu, &mut self.graph, &self.scene, &self.view)?.0.wait(&self.gpu)?;
        Ok(self.renderer.read_back(&self.gpu)?.as_chunks().0.to_vec())
    }
}
fn pixel(picture: &[[u8; 4]], x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, _] = picture[(y * SIZE[0] + x) as usize];
    [r, g, b]
}
#[track_caller]
fn close(a: [u8; 3], b: [f32; 3]) {
    assert!(a.iter().zip(b).all(|(a, b)| (f32::from(*a) - b * 255.).abs() < 3.), "{a:?} {b:?}");
}

#[test]
fn it_gets_the_picture_its_numbers_and_what_is_beside_it() -> Result<()> {
    let functions = [
        ("same", "return at.color;"),
        ("number", "return vec3f(at.my.fifth, at.my.first, at.time / 10.0);"),
        ("slip", "return near(at, vec2f(22.5 * 8.0, 0.0)).color;"),
        ("spot", "return vec3f(at.spot / at.size, at.pixel / 100.0);"),
        ("far", "return near(near(near(at, vec2f(64.0, 0.0)), vec2f(64.0, 0.0)), vec2f(1.0, 0.0)).color;"),
        ("odd", "return vec3f(1.0 / (at.color.r - at.color.r), 0.5, 7.0);"),
    ];
    let mut stage = Stage::new(1, Smoothing::Samples, &functions)?;
    let plain = stage.draw()?;
    let mut with = |name: &str| {
        stage.view.environment.screen = Some(screen(name));
        stage.view.time = 2.;
        stage.draw()
    };
    assert_eq!(with("same")?, plain);
    close(pixel(&with("number")?, 5, 5), [0.5, 0., 0.2]);
    // No further than 64 points, which are 2.84 pixels here.
    let slip = with("slip")?;
    assert_eq!(with("far")?, slip, "however often it is called");
    let edge = (0..SIZE[0]).find(|x| pixel(&plain, *x, 24)[0] > 150).unwrap();
    let moved = (0..SIZE[0]).find(|x| pixel(&slip, *x, 24)[0] > 150).unwrap();
    assert_eq!(edge - moved, 3, "{edge} {moved}");
    close(pixel(&with("spot")?, 32, 12), [32.5 / 64., 12.5 / 48., 0.225]);
    let odd = pixel(&with("odd")?, 9, 9);
    assert!(odd[1].abs_diff(128) < 2 && odd[2] == 255, "{odd:?}");
    stage.view.environment.screen = None;
    assert_eq!(stage.draw()?, plain);
    Ok(())
}

#[test]
fn it_knows_how_far_things_are_where_they_are_and_how_they_are_turned() -> Result<()> {
    let functions = [
        ("depth", "return vec3f(at.depth / 20.0, f32(at.depth == 1e6), at.metres * 50.0);"),
        ("place", "return (at.place - vec3f(3000.0, 0.0, 0.0)) * vec3f(0.1, 0.1, -0.1) + vec3f(0.5, 0.5, 0.0);"),
        ("normal", "return at.normal * 0.5 + 0.5;"),
        ("eye", "return at.eye * 0.5 + 0.5;"),
    ];
    for samples in [1, 4] {
        let mut stage = Stage::new(samples, Smoothing::Samples, &functions)?;
        for parallel in [false, true] {
            if parallel {
                stage.view.projection = Projection::Orthographic { height: 7. };
            }
            let mut with = |name: &str| {
                stage.view.environment.screen = Some(screen(name));
                stage.draw()
            };
            let high = |z: f32| if parallel { 7. } else { 2. * z * 30f32.to_radians().tan() };
            let depth = with("depth")?;
            close(pixel(&depth, 32, 24), [6. / 20., 0., high(6.) / 1080. * 50.]);
            close(pixel(&depth, 20, 24), [0.5, 0., high(10.) / 1080. * 50.]);
            assert_eq!(pixel(&depth, 0, 0)[1], 255);
            // The middle of this pixel.
            let side = |x: f32, z: f32| (x + 0.5 - 32.) / 48. * high(z);
            let up = |y: f32, z: f32| (24. - y - 0.5) / 48. * high(z);
            let place = with("place")?;
            close(pixel(&place, 35, 21), [0.5 + side(35., 6.) * 0.1, 0.5 + up(21., 6.) * 0.1, 0.6]);
            close(pixel(&place, 20, 30), [0.5 + side(20., 10.) * 0.1, 0.5 + up(30., 10.) * 0.1, 1.]);
            let normal = with("normal")?;
            close(pixel(&normal, 32, 24), [0.5, 0.5, 1.]);
            close(pixel(&normal, 0, 0), [0.5, 0.5, 0.5]);
            // It is the only part that it reads, so there is no depth.
            let eye = with("eye")?;
            close(pixel(&eye, 32, 24), [0.5, 0.5, 1.]);
            let (x, y) = if parallel { (0., 0.) } else { (side(0., 1.), up(6., 1.)) };
            let long = (x * x + y * y + 1.).sqrt();
            close(pixel(&eye, 0, 6), [-x, -y, 1.].map(|part| part / long * 0.5 + 0.5));
        }
    }
    Ok(())
}

#[test]
fn an_outline_goes_around_a_thing_and_not_over_its_faces() -> Result<()> {
    for (samples, smoothing) in [(1, Smoothing::Samples), (4, Smoothing::Best)] {
        let mut stage = Stage::new(
            samples,
            smoothing,
            &[("ink", "return vec3f(1.0 - outline(at, 45.0));"), ("none", "return vec3f(1.0 - outline(at, 0.0));")],
        )?;
        stage.view.environment.screen = Some(screen("ink"));
        let ink = stage.draw()?;
        // Across the box: paper, a line of two pixels, paper, a line, paper.
        let row: Vec<_> = (0..SIZE[0]).map(|x| pixel(&ink, x, 24)[0] < 128).collect();
        let lines = row.windows(2).filter(|pair| !pair[0] && pair[1]).count();
        // Two of them are those of the wall against the background.
        assert_eq!(lines, 4, "{row:?}");
        assert!(row.iter().filter(|dark| **dark).count() <= 12, "{row:?}");
        assert_eq!(pixel(&ink, 32, 24), [255; 3]);
        stage.view.environment.screen = Some(screen("none"));
        assert!(stage.draw()?.iter().all(|pixel| pixel[..3] == [255; 3]), "a line without width");
    }
    Ok(())
}

/// Its faces meet at 30 degrees. Near its rim they are seen from the side, and there such a fold broke into dots.
#[test]
fn a_round_thing_has_a_line_around_it_and_a_box_one_along_its_corner() -> Result<()> {
    let [width, height] = [320, 240];
    for (mesh, turn, corner) in [(sphere(2., 6)?, 0.2, false), (cuboid(Vec3::new(2., 9., 2.))?, 0.785, true)] {
        let mut stage = Stage::new(1, Smoothing::Samples, &[("ink", "return vec3f(1.0 - outline(at, 12.0));")])?;
        stage.renderer.resize(width, height);
        stage.scene = Scene::new();
        let place = Transform3D { basis: Basis::from_axis_angle(Vec3::UP, turn), origin: Vec3::new(EAST, 0., -8.) };
        stage.scene.add(Node::from(mesh).material(Material::new(Unshaded { albedo: Color::WHITE })).at(place));
        stage.view.environment.screen = Some(screen("ink"));
        let ink = stage.draw()?;
        for y in (height / 2 - 30)..(height / 2 + 30) {
            let dark: Vec<u32> = (0..width).filter(|x| ink[(y * width + x) as usize][0] < 200).collect();
            let (first, last) = (dark[0], dark[dark.len() - 1]);
            // Without the lines at the border and the narrow faces beside them.
            let inside: Vec<u32> = dark.iter().copied().filter(|x| *x > first + 8 && x + 8 < last).collect();
            assert!(last - first > 60, "{y}: {dark:?}");
            assert_eq!(!inside.is_empty(), corner, "{y}: {dark:?}");
            assert!(inside.iter().all(|x| x.abs_diff(width / 2) < 4), "{y}: {dark:?}");
        }
    }
    Ok(())
}

/// A wall that is seen at a slant, with a thin door that stands four centimetres out of it.
#[test]
fn a_line_stays_whole_however_slanted_its_faces_are() -> Result<()> {
    let [width, height] = [640, 480];
    let mut stage = Stage::new(1, Smoothing::Samples, &[("ink", "return vec3f(1.0 - outline(at, 6.0));")])?;
    stage.renderer.resize(width, height);
    stage.scene = Scene::new();
    let mut add = |size: [f32; 3], [x, y, z]: [f32; 3]| -> Result<()> {
        let place = Transform3D { origin: Vec3::new(EAST + x, y, z), ..Transform3D::IDENTITY };
        let mesh = cuboid(Vec3::new(size[0], size[1], size[2]))?;
        stage.scene.add(Node::from(mesh).material(Material::new(Unshaded { albedo: Color::WHITE })).at(place));
        Ok(())
    };
    add([4., 1., 40.], [0., -2., -20.])?;
    add([1., 8., 40.], [-2.5, 0., -20.])?;
    add([0.04, 1., 1.], [-1.98, 0., -9.5])?;
    stage.view.environment.screen = Some(screen("ink"));
    let ink = stage.draw()?;
    // Pixels from the middle for a metre beside the view and a metre before the eye.
    let much = height as f32 / 2. / 30f32.to_radians().tan();
    let dark = |x: f32, y: f32| {
        let (x, y) = (width as f32 / 2. + x, height as f32 / 2. + y);
        (-2..=2).any(|i| ink[(y as u32 * width) as usize + (x as i32 + i) as usize][0] < 100)
    };
    // The floor lies 1.5 metres below the eye, and the wall 2 metres to the left.
    let missing = |ahead: f32| !dark(-2. * much / ahead, 1.5 * much / ahead);
    let gaps: Vec<_> = (30..200).map(|i| i as f32 * 0.1).filter(|z| missing(*z)).collect();
    assert!(gaps.is_empty(), "between wall and floor, in metres: {gaps:?}");
    // The far side of the door, which hides a strip of the wall.
    let gaps: Vec<_> = (-4..=4).map(|i| i as f32 * 0.1).filter(|y| !dark(-1.96 * much / 10., y * much / 10.)).collect();
    assert!(gaps.is_empty(), "along the door, in metres: {gaps:?}");
    Ok(())
}

#[test]
fn a_part_of_a_picture_is_the_same_as_in_the_whole() -> Result<()> {
    let body = "let dots = sin(at.spot * 0.05); return mix(at.normal, near(at, vec2f(40.0, 0.0)).color, 0.5) * dots.x * dots.y + outline(at, 30.0);";
    let mut stage = Stage::new(1, Smoothing::Samples, &[("own", body)])?;
    let whole = [SIZE[0] * 2, SIZE[1] * 2];
    let points = [1440., 1080.];
    stage.renderer.resize(whole[0], whole[1]);
    stage.view.environment.screen = Some(Screen { size: points, extent: points, ..screen("own") });
    let all = stage.draw()?;
    stage.renderer.resize(SIZE[0], SIZE[1]);
    let corner = [32., 24.];
    let pixels = |size: [u32; 2]| size.map(f64::from);
    stage.view.projection = stage.view.projection.part(pixels(whole), corner, pixels(SIZE));
    let corner = corner.map(|n| n as f32 * 1080. / whole[1] as f32);
    stage.view.environment.screen = Some(Screen { size: points, corner, extent: [720., 540.], ..screen("own") });
    let part = stage.draw()?;
    // What lies beside the part is not drawn here, so its border is left out.
    for (x, y) in (6..SIZE[0] - 6).flat_map(|x| (6..SIZE[1] - 6).map(move |y| (x, y))) {
        let [r, g, b, _] = all[((y + 24) * whole[0] + x + 32) as usize];
        let own = pixel(&part, x, y);
        assert!(own.iter().zip([r, g, b]).all(|(a, b)| a.abs_diff(b) < 4), "{x} {y}: {own:?} {:?}", [r, g, b]);
    }
    Ok(())
}

#[test]
fn nothing_compiles_after_loading_and_a_wrong_name_is_told() -> Result<()> {
    let mut stage = Stage::new(4, Smoothing::Best, &[("one", "return at.color;"), ("two", "return at.normal;")])?;
    stage.renderer.load(&stage.gpu, &stage.scene, &stage.view)?;
    stage.renderer.finish_loading();
    let made = stage.gpu.pipelines_made();
    for name in ["one", "two"] {
        stage.view.environment.screen = Some(screen(name));
        stage.draw()?;
    }
    assert_eq!(stage.gpu.pipelines_made(), made);
    stage.view.environment.screen = Some(screen("twoo"));
    let fault = stage.draw().unwrap_err();
    assert!(fault.cause.contains("`twoo`") && fault.fix.contains("`two`"), "{fault}");
    Ok(())
}

#[test]
fn a_flat_picture_can_have_one_too() -> Result<()> {
    use agentengine_gpu::wgpu;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let functions = [read("turn", "return at.color.gbr + vec3f(f32(at.depth == 1e6) * 0.2, length(at.normal), 0.0);")];
    let screens = Screens::new(&gpu, "no folder".as_ref(), &functions)?.unwrap();
    assert!(Screens::new(&gpu, "no folder".as_ref(), &[])?.is_none());
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;
    let size = wgpu::Extent3d { width: 2, height: 1, depth_or_array_layers: 1 };
    let make = || agentengine_gpu::texture(&gpu.device, "flat", size, wgpu::TextureFormat::Rgba8Unorm, 1, usage);
    let (from, to) = (make(), make());
    let row = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: None };
    gpu.queue.write_texture(from.as_image_copy(), &[255, 0, 0, 255, 0, 51, 102, 255], row, size);
    let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
    screens.draw(&gpu, &mut graph, (&screen("turn"), 0.), &view(&from), &view(&to))?;
    graph.submit(&gpu)?.wait(&gpu)?;
    assert_eq!(gpu.arrived(gpu.bring(&to)?)?, [51, 0, 255, 255, 102, 102, 0, 255]);
    Ok(())
}
