//! A polished floor. The eye looks at it, and a box is above and behind the eye.
use agentengine_core::{Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, Unshaded, cuboid},
    *,
};

pub const W: usize = 240;
pub const H: usize = 160;

pub fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}

pub fn cube(size: Vec3, material: Material, place: Transform3D) -> Result<Node> {
    Ok(Node::from(cuboid(size)?).material(material).at(place))
}

/// Straight down from three metres.
pub fn above() -> View {
    let mut view = View {
        camera: at(0., 3., 0.).looking_at(Vec3::ZERO, Vec3::new(0., 0., -1.)).into(),
        projection: Projection::Perspective { fov_y: 60. },
        ..Default::default()
    };
    view.environment.mirrors = Some(Mirrors { screen: true, ..Default::default() });
    view.environment.rays = Some(Rays { mirrors: true, ..Default::default() });
    view
}

pub fn without_rays(view: &View) -> View {
    let mut plain = view.clone();
    plain.environment.rays = None;
    plain
}

pub fn paint(r: f64, g: f64, b: f64) -> Material {
    Material::new(Unshaded { albedo: Color::rgb(r, g, b) })
}

pub fn plate() -> Material {
    let mut plate = Material::new(Standard { metallic: 1., roughness: 0.06, ..Default::default() });
    plate.polish = true;
    plate
}

/// The floor and a red box five metres above it.
pub fn scene() -> Result<(Scene, NodeId, NodeId)> {
    let mut scene = Scene::new();
    let floor = scene.add(cube(Vec3::new(10., 0.2, 12.), plate(), at(0., -0.1, 0.))?);
    let lamp = scene.add(cube(Vec3::new(1.5, 0.4, 1.4), paint(1., 0., 0.), at(0., 5., 0.))?);
    Ok((scene, floor, lamp))
}

/// The floor and a red post that stands on it, seen from the front.
pub fn post() -> Result<(Scene, NodeId, View)> {
    let (mut scene, _, lamp) = scene()?;
    scene.remove(lamp);
    let post = scene.add(cube(Vec3::new(0.84, 1.6, 0.4), paint(1., 0., 0.), at(0., 0.8, 0.))?);
    Ok((scene, post, View { camera: at(0., 1., 4.).into(), ..above() }))
}

pub struct Stage {
    pub gpu: Gpu,
    pub graph: Graph,
    pub r: Renderer,
}

impl Stage {
    pub fn new(gpu: Gpu, samples: u32) -> Result<Self> {
        let quality = Quality { size: [W as u32, H as u32], samples, shadow_size: 64, ..Default::default() };
        let r = Renderer::new(&gpu, "", quality)?;
        Ok(Self { graph: Graph::new(&gpu, 0)?, r, gpu })
    }

    /// None on a card without ray queries.
    pub fn with_rays(samples: u32) -> Result<Option<Self>> {
        let gpu = Gpu::with_rays()?;
        if let Err(reason) = gpu.can_trace() {
            eprintln!("No mirror rays on {}. {reason}", gpu.adapter.get_info().name);
            assert!(!reason.fix.is_empty());
            return Ok(None);
        }
        Ok(Some(Self::new(gpu, samples)?))
    }

    pub fn load(&mut self, scene: &Scene, views: &[&View]) -> Result<usize> {
        for view in views {
            self.r.load(&self.gpu, scene, view)?;
        }
        self.r.finish_loading();
        Ok(self.gpu.pipelines_made())
    }

    pub fn draw(&mut self, scene: &Scene, view: &View) -> Result<Vec<u8>> {
        self.r.draw(&self.gpu, &mut self.graph, scene, view)?.0.wait(&self.gpu)?;
        self.r.read_back(&self.gpu)
    }

    pub fn skipping(&mut self, name: &str, scene: &Scene, view: &View) -> Result<Vec<u8>> {
        self.r.skip = Some(name.into());
        let picture = self.draw(scene, view);
        self.r.skip = None;
        picture
    }

    /// The same scene gives the same bytes. A card that is busy with other work has once shown other ones.
    pub fn steady(&mut self, scene: &Scene, view: &View) -> Result<()> {
        let first = self.draw(scene, view)?;
        for _ in 0..12 {
            same(&first, &self.draw(scene, view)?);
        }
        Ok(())
    }

    /// The report of a picture that has sent rays.
    pub fn sent(&self) -> RayMirrorReport {
        let report = self.r.ray_mirror_report().expect("a polished surface and a ray scene");
        assert!(report.fault.is_none() && report.draws != 0, "{report:?}");
        report
    }
}

pub fn rgb(image: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = 4 * (y * W + x);
    image[i..i + 3].try_into().unwrap()
}

pub fn centre(image: &[u8]) -> [u8; 3] {
    rgb(image, W / 2, H / 2)
}

pub fn is_red([r, g, b]: [u8; 3]) -> bool {
    r > 170 && g < 13 && b < 13
}

pub fn is_green([r, g, b]: [u8; 3]) -> bool {
    r < 13 && g > 170 && b < 13
}

pub fn same(a: &[u8], b: &[u8]) {
    assert_eq!((a.len(), b.len()), (W * H * 4, W * H * 4));
    if let Some(i) = a.chunks_exact(4).zip(b.chunks_exact(4)).position(|(a, b)| a != b) {
        let (x, y) = (i % W, i / W);
        panic!("the first other pixel is {x},{y}: {:?} and {:?}", rgb(a, x, y), rgb(b, x, y));
    }
}
