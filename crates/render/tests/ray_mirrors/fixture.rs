//! A horizontal mirror, seen from above. The box is completely behind the eye.
use agentengine_core::{Color, Result, Transform3D, Vec3};
use agentengine_render::{
    library::{Standard, Unshaded, cuboid},
    *,
};

pub fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}

pub fn view(screen: bool, parallel: bool) -> View {
    let mut view = View {
        camera: at(0., 3., 0.).looking_at(Vec3::ZERO, Vec3::new(0., 0., -1.)).into(),
        projection: if parallel {
            Projection::Orthographic { height: 4. }
        } else {
            Projection::Perspective { fov_y: 60. }
        },
        ..Default::default()
    };
    view.environment.mirrors = screen.then(|| Mirrors { screen: true, ..Default::default() });
    view.environment.rays = Some(Rays { mirrors: true, ..Default::default() });
    view
}

pub fn paint(r: f32, g: f32, b: f32) -> Material {
    Material::new(Unshaded { albedo: Color::rgb(r, g, b) })
}

pub fn plate() -> Material {
    let mut plate = Material::new(Standard { metallic: 1., roughness: 0.06, ..Default::default() });
    plate.polish = true;
    plate
}

pub fn scene() -> Result<(Scene, NodeId, NodeId)> {
    let mut scene = Scene::new();
    let floor = scene.add(Node::from(cuboid(Vec3::new(10., 0.2, 12.))?).material(plate()).at(at(0., -0.1, 0.)));
    let lamp = scene.add(Node::from(cuboid(Vec3::new(1.5, 0.4, 1.4))?).material(paint(1., 0., 0.)).at(at(0., 5., 0.)));
    Ok((scene, floor, lamp))
}

pub fn post() -> Result<(Scene, NodeId, View)> {
    let (mut scene, _, lamp) = scene()?;
    scene.remove(lamp);
    let post =
        scene.add(Node::from(cuboid(Vec3::new(0.84, 1.6, 0.4))?).material(paint(1., 0., 0.)).at(at(0., 0.8, 0.)));
    let mut camera = view(true, false);
    camera.camera = at(0., 1., 4.).into();
    Ok((scene, post, camera))
}
