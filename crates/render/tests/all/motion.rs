//! Project the earlier and current positions independently, in picture pixels.
use agentengine_core::{Color, Result, Vec3, Vec4};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Glass, Unshaded, cuboid},
    *,
};
use std::sync::Arc;

const SIZE: [u32; 2] = [160, 100];
const CENTER: [u32; 2] = [80, 50];

struct Stage {
    gpu: Gpu,
    graph: Graph,
    renderer: Renderer,
    scene: Scene,
    view: View,
}
impl Stage {
    fn new(samples: u32) -> Result<Self> {
        let gpu = Gpu::headless()?;
        let graph = Graph::new(&gpu, 0)?;
        let quality = Quality { size: SIZE, samples, shadow_size: 64, ..Default::default() };
        let renderer = Renderer::new(&gpu, "", quality)?;
        let mut view = View { projection: Projection::Orthographic { height: 5. }, ..Default::default() };
        view.environment.vectors = Some(Arc::default());
        Ok(Self { gpu, graph, renderer, scene: Scene::new(), view })
    }

    fn slab(&mut self, x: f32, z: f32, width: f32) -> Result<NodeId> {
        let id = self.scene.add(
            Node::from(cuboid(Vec3::new(width, 2., 0.2))?)
                .material(Material::new(Unshaded { albedo: Color::rgb(0.7, 0.3, 0.1) })),
        );
        self.scene[id].transform.origin = Vec3::new(x, 0., z);
        Ok(id)
    }

    fn vectors(&mut self) -> &mut MotionVectors {
        Arc::make_mut(self.view.environment.vectors.as_mut().unwrap())
    }

    fn submit(&mut self) -> Result<()> {
        self.renderer.draw(&self.gpu, &mut self.graph, &self.scene, &self.view)?.0.wait(&self.gpu)?;
        Ok(())
    }

    fn present(&mut self) -> Result<MotionReport> {
        self.submit()?;
        self.renderer.recorded_motion().unwrap().presented();
        Ok(self.renderer.motion_report().unwrap())
    }

    fn pixel(&self, at: [u32; 2]) -> Result<MotionPixel> {
        self.renderer.motion_pixel(&self.gpu, at)
    }
}

fn check(pixel: MotionPixel, expected: [f32; 2], reactive: f32) {
    for (actual, expected) in pixel.pixels.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 0.1, "{pixel:?}, expected {expected}");
    }
    assert!((pixel.reactive - reactive).abs() < 0.01, "{pixel:?}, expected rejection {reactive}");
}

#[test]
fn a_box_moves_ten_pixels_and_reveals_what_was_behind_it() -> Result<()> {
    for samples in [1, 4] {
        let mut stage = Stage::new(samples)?;
        stage.slab(0., -8., 7.)?;
        let id = stage.slab(-0.5, -3., 1.5)?;
        assert!(stage.present()?.reset);
        check(stage.pixel(CENTER)?, [0.; 2], 1.);
        let made = stage.gpu.pipelines_made();
        stage.renderer.finish_loading();
        stage.scene[id].transform.origin.x += 0.5;
        let report = stage.present()?;
        assert_eq!((report.index, report.reset), (1, false));
        assert_eq!(stage.gpu.pipelines_made(), made);
        let center = stage.pixel(CENTER)?;
        check(center, [10., 0.], 0.);
        assert!(center.depth > 0. && center.color[0] > center.color[1]);
        check(stage.pixel([60, 50])?, [0.; 2], 1.);
        check(stage.pixel([120, 50])?, [0.; 2], 0.);
        assert_eq!(stage.present()?.draws, 0);
        check(stage.pixel(CENTER)?, [0.; 2], 0.);
    }
    Ok(())
}

#[test]
fn a_rail_thinner_than_a_pixel_keeps_the_past_of_what_surrounds_it() -> Result<()> {
    for samples in [1, 4] {
        let mut s = Stage::new(samples)?;
        s.slab(0., -8., 15.)?;
        // Four tenths of a pixel wide, in the middle of the pixel only without a shift.
        let rail = Node::from(cuboid(Vec3::new(0.02, 8., 0.02))?).material(Material::new(Unshaded::default()));
        let id = s.scene.add(rail);
        s.scene[id].transform.origin = Vec3::new(0.025, 0., -3.);
        s.vectors().jitter = [0.45, 0.];
        s.present()?;
        let wall = s.pixel(CENTER)?.depth;
        // The rail appears, although nothing moved.
        s.vectors().jitter = [0.; 2];
        s.present()?;
        assert!(samples > 1 || s.pixel(CENTER)?.depth > wall);
        check(s.pixel(CENTER)?, [0.; 2], 0.);
        // And the wall behind it does again.
        s.vectors().jitter = [-0.45, 0.];
        s.present()?;
        assert!(samples > 1 || s.pixel(CENTER)?.depth == wall);
        check(s.pixel(CENTER)?, [0.; 2], 0.);
    }
    Ok(())
}

#[test]
fn glass_that_moves_away_takes_its_past_with_it() -> Result<()> {
    let mut s = Stage::new(1)?;
    s.slab(0., -8., 15.)?;
    let glass = Material::new(Glass { albedo: Color::new(0.6, 0.8, 1., 0.4), unshaded: true, ..Default::default() });
    let id = s.scene.add(Node::from(cuboid(Vec3::new(1., 1., 0.2))?).material(glass));
    s.scene[id].transform.origin.z = -3.;
    s.present()?;
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 0.2);
    s.scene[id].transform.origin.x += 2.;
    s.present()?;
    // The wall was never hidden, but the last picture shows it through the pane.
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    check(s.pixel([60, 50])?, [0.; 2], 0.);
    // Where it has come to, the last picture shows the wall without it.
    check(s.pixel([120, 50])?, [0.; 2], 1.);
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 0.);
    Ok(())
}

#[test]
fn alpha_controls_rejection_even_while_the_camera_moves() -> Result<()> {
    for samples in [1, 4] {
        // Clear glass keeps the motion of the wall behind it. What hides half or more brings its own.
        for (panes, opacity, expected, reactive) in
            [(1, 0.25, [-2., 4.], 0.125), (4, 0.25, [-2., 4.], 1.), (1, 0.7, [8., 4.], 0.7), (2, 0.7, [8., 4.], 0.7)]
        {
            let mut stage = Stage::new(samples)?;
            stage.slab(0., -8., 7.)?;
            let albedo = Color::new(0.6, 0.8, 1., opacity);
            let glass = Material::new(Glass { albedo, unshaded: true, ..Default::default() });
            let mut all = vec![];
            for i in 0..panes {
                let id = stage.scene.add(Node::from(cuboid(Vec3::new(2., 2., 0.2))?).material(glass.clone()));
                stage.scene[id].transform.origin.z = -3. + i as f32 * 0.5;
                all.push(id);
            }
            stage.present()?;
            for id in all {
                stage.scene[id].transform.origin.x += 0.5;
            }
            stage.view.camera.origin = [0.1, 0.2, 0.];
            stage.present()?;
            check(stage.pixel(CENTER)?, expected, reactive);
            check(stage.pixel([120, 50])?, [-2., 4.], 0.);
        }
    }
    Ok(())
}

#[test]
fn a_turning_eye_projects_each_surface_with_both_cameras_without_jitter() -> Result<()> {
    let mut stage = Stage::new(4)?;
    stage.view.projection = Projection::Perspective { fov_y: 90. };
    stage.vectors().jitter = [-0.4, 0.3];
    let id = stage.slab(0., -5.1, 20.)?;
    stage.present()?;
    let (sine, cosine) = 0.11_f64.sin_cos();
    stage.view.camera.axes = [[cosine, 0., -sine], [0., 1., 0.], [sine, 0., cosine]];
    stage.view.camera.origin = [0.15, 0.1, 0.];
    stage.vectors().jitter = [0.35, -0.25];
    let report = stage.present()?;
    assert_eq!(report.draws, 0);
    assert_eq!(report.jitter, [0.35, -0.25]);
    let [x, y] = [80.5 - 0.35, 50.5 + 0.25];
    let ray = stage.view.camera.turn([(x - 80.) / 50., (50. - y) / 50., -1.]);
    let t = -5. / ray[2];
    let [px, py] = [80. + 10. * (0.15 + ray[0] * t), 50. - 10. * (0.1 + ray[1] * t)];
    check(stage.pixel(CENTER)?, [(x - px) as f32, (y - py) as f32], 0.);
    // A moving surface must use the old camera too.
    stage.view.camera = Pose::default();
    stage.vectors().jitter = [0.; 2];
    stage.scene[id].transform.origin.x += 0.5;
    stage.present()?;
    let before = Pose { axes: [[cosine, 0., -sine], [0., 1., 0.], [sine, 0., cosine]], origin: [0.15, 0.1, 0.] };
    let [x, y, z] = before.inverse().apply([0.05 - 0.5, -0.05, -5.]);
    check(stage.pixel(CENTER)?, [(0.5 + 50. * x / z) as f32, (0.5 - 50. * y / z) as f32], 0.);
    Ok(())
}

#[test]
fn crossing_the_floating_origin_keeps_world_motion_small() -> Result<()> {
    let mut s = Stage::new(1)?;
    s.view.camera.origin[0] = 16383.875;
    let id = s.slab(16383.5, -3., 3.)?;
    s.present()?;
    s.view.camera.origin[0] += 0.25;
    s.scene[id].transform.origin.x += 0.5;
    assert!(!s.present()?.reset);
    check(s.pixel(CENTER)?, [5., 0.], 0.);
    Ok(())
}

#[test]
fn a_bad_previous_pose_has_an_actionable_fault() -> Result<()> {
    let mut s = Stage::new(1)?;
    let id = s.slab(0., -3., 2.)?;
    s.vectors().previous = Some(MotionSample {
        time: 0.,
        camera: Pose::default(),
        instances: vec![(id, 0, Pose { origin: [f64::NAN, 0., 0.], ..Default::default() })],
    });
    let fault = s.submit().unwrap_err().to_string();
    assert!(fault.contains("finite") && fault.contains("poses"), "{fault}");
    Ok(())
}

#[test]
fn only_a_presented_recording_can_advance_the_sequence() -> Result<()> {
    let mut s = Stage::new(1)?;
    s.slab(0., -3., 15.)?;
    assert!(s.present()?.reset);
    assert_eq!(s.present()?.index, 1);
    s.submit()?; // submitted, never presented
    assert!(s.present()?.reset);
    s.renderer.record(&s.gpu, &mut s.graph, &s.scene, &s.view)?;
    let stale = s.renderer.recorded_motion().unwrap();
    s.graph.begin(&s.gpu); // abandoned
    stale.presented();
    assert!(s.present()?.reset);
    assert_eq!(s.present()?.index, 1);
    s.vectors().camera = 5;
    assert!(s.present()?.reset);
    s.vectors().subject = Some(1);
    assert!(s.present()?.reset);
    s.vectors().cut = true;
    assert!(s.present()?.reset);
    s.vectors().cut = false;
    s.view.camera.origin[0] = 5.;
    assert!(s.present()?.reset);
    assert_eq!(s.present()?.index, 1);
    s.renderer.reload(&s.gpu, &s.scene, &s.view)?;
    assert!(s.present()?.reset);
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    Ok(())
}

#[test]
fn a_shot_can_supply_the_previous_tick_without_a_shutter_or_a_preceding_picture() -> Result<()> {
    let mut s = Stage::new(1)?;
    let id = s.slab(0., -3., 2.)?;
    s.vectors().previous = Some(MotionSample {
        time: -0.01,
        camera: Pose { origin: [-0.1, 0., 0.], ..Pose::default() },
        instances: vec![(id, 0, Pose { origin: [-0.5, 0.2, -3.], ..Pose::default() })],
    });
    s.vectors().overlay = true;
    s.submit()?;
    assert!(s.renderer.recorded_motion().is_none());
    check(s.pixel(CENTER)?, [8., 4.], 0.);
    let pixels = s.renderer.read_back(&s.gpu)?;
    let i = (50 * 160 + 80) * 4;
    assert!(pixels[i] > pixels[i + 1] && pixels[i + 1] > pixels[i + 2]);
    assert!(s.pixel(SIZE).is_err());
    s.vectors().previous = None;
    assert!(s.present()?.reset);
    Ok(())
}

fn part(mesh: &Mesh, x: f32) -> Part {
    let mut part = Part { mesh: mesh.clone(), instance: Instance::default() };
    part.instance.transform.origin = Vec3::new(x, 0., -3.);
    part
}

#[test]
fn compacted_slots_keep_their_id_when_the_first_copy_goes_out_of_view() -> Result<()> {
    let mut s = Stage::new(4)?;
    let mut face = cuboid(Vec3::new(0.9, 1., 0.2))?.surfaces()[0].clone();
    face.material = Some(Material::new(Unshaded::default()));
    let mesh = Mesh::single(face)?;
    let a = s.scene.add(Assembly::new(vec![part(&mesh, -2.), part(&mesh, -0.4)])?);
    s.present()?;
    let Content::Assembly(copies) = &mut s.scene[a].content else { unreachable!() };
    copies.set(0, Some(part(&mesh, -8.)))?;
    copies.set(1, Some(part(&mesh, 0.1)))?;
    s.present()?;
    check(s.pixel(CENTER)?, [10., 0.], 0.);
    // A vacancy changes the reservation. A newly occupied slot cannot
    // borrow the previous place of the other copy.
    let Content::Assembly(copies) = &mut s.scene[a].content else { unreachable!() };
    copies.set(1, None)?;
    copies.set(0, Some(part(&mesh, 0.)))?;
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 0.);
    s.scene[a].content = Content::Assembly(Assembly::new(vec![part(&mesh, 0.1)])?);
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    Ok(())
}

#[test]
fn a_revision_relocates_surviving_rows_and_rejects_recycled_ones() -> Result<()> {
    let mut s = Stage::new(1)?;
    let removed = s.slab(-2., -3., 1.)?;
    let survivor = s.slab(-0.5, -3., 1.)?;
    s.present()?;
    s.scene.remove(removed);
    s.scene[survivor].transform.origin.x = 0.;
    s.present()?;
    check(s.pixel(CENTER)?, [10., 0.], 0.);
    s.scene.remove(survivor);
    let replacement = s.slab(0.1, -3., 1.)?;
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    s.scene[replacement].transform.origin.x = 6.;
    s.present()?;
    s.scene[replacement].transform.origin.x = 0.;
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    Ok(())
}

#[test]
fn a_reassigned_or_cut_copy_has_no_history_even_in_the_same_row() -> Result<()> {
    let mut s = Stage::new(1)?;
    let id = s.slab(0., -3., 2.)?;
    s.vectors().owners.insert((id, 0), 42);
    s.present()?;
    s.vectors().owners.insert((id, 0), 43);
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 0.);
    s.vectors().cuts.push((id, 0));
    s.scene[id].transform.origin.x += 0.05;
    s.present()?;
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    Ok(())
}

#[test]
fn a_figure_uses_its_rigid_motion_and_rejects_half_the_history() -> Result<()> {
    let mut s = Stage::new(4)?;
    let mut face = cuboid(Vec3::new(2., 2., 0.2))?.surfaces()[0].clone();
    face.material = Some(Material::new(Unshaded::default()));
    let n = face.positions.len();
    let weights = Bends { joints: vec![[0; 4]; n], weights: vec![[1., 0., 0., 0.]; n], ..Default::default() };
    let figure = Skin::new(Mesh::single(face)?, vec![weights], 1)?.figure();
    let id = s.scene.add(figure.mesh());
    s.scene[id].transform.origin = Vec3::new(-0.4, 0., -3.);
    figure.pose(&[agentengine_core::Transform3D::IDENTITY], &[])?;
    s.present()?;
    s.scene[id].transform.origin.x = 0.;
    s.view.camera.origin[1] = 0.15;
    s.present()?;
    check(s.pixel(CENTER)?, [8., 3.], 0.5);
    Ok(())
}

#[test]
fn a_bent_figure_moves_with_its_joint_and_its_node() -> Result<()> {
    use agentengine_core::Transform3D;
    for samples in [1, 4] {
        let mut s = Stage::new(samples)?;
        let mut face = cuboid(Vec3::new(2., 2., 0.2))?.surfaces()[0].clone();
        face.material = Some(Material::new(Unshaded::default()));
        let n = face.positions.len();
        let weights = Bends { joints: vec![[0; 4]; n], weights: vec![[1., 0., 0., 0.]; n], ..Default::default() };
        let skin = Skin::new(Mesh::single(face)?, vec![weights], 1)?;
        // The second one has its vertices further on in the same buffer.
        let figures = [skin.figure(), skin.figure()];
        let nodes = figures.each_ref().map(|figure| s.scene.add(figure.mesh()));
        for (x, id) in [-2., 1.6].into_iter().zip(nodes) {
            s.scene[id].transform.origin = Vec3::new(x, 0., -3.);
        }
        let at = |x, y| [Transform3D { origin: Vec3::new(x, y, 0.), ..Transform3D::IDENTITY }];
        for figure in &figures {
            figure.pose(&at(0., 0.), &[])?;
            figure.previous_pose(None)?;
        }
        s.present()?;
        let made = s.gpu.pipelines_made();
        figures[0].pose(&at(0.25, 0.), &[])?;
        figures[0].previous_pose(Some((&at(0., 0.), &[])))?;
        figures[1].pose(&at(0., 0.2), &[])?;
        figures[1].previous_pose(Some((&at(0., 0.), &[])))?;
        s.scene[nodes[1]].transform.origin.x += 0.1;
        s.present()?;
        check(s.pixel([40, 50])?, [5., 0.], 0.5);
        check(s.pixel([114, 50])?, [2., -4.], 0.5);
        // It stands still again, and later no pose is asked for.
        figures[0].pose(&at(0.25, 0.), &[])?;
        figures[0].previous_pose(None)?;
        figures[1].pose(&at(0., 0.2), &[])?;
        s.scene[nodes[1]].transform.origin.x += 0.1;
        s.present()?;
        check(s.pixel([40, 50])?, [0., 0.], 0.5);
        check(s.pixel([114, 50])?, [2., 0.], 0.5);
        assert_eq!(s.gpu.pipelines_made(), made);
    }
    Ok(())
}

/// A tint over the whole picture, and a mark on whatever lies in a box, are no surfaces.
#[test]
fn what_is_painted_over_the_picture_keeps_the_motion_below_it() -> Result<()> {
    let folder = std::env::temp_dir().join(format!("agentengine-paint-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let shader = |state: &str, at: &str| {
        format!(
            r#"//! pass=transparent {state} reads=scene
#include "include/spatial.wgsl"
const FOG = false;
@vertex fn vs(vertex: VertexIn) -> @builtin(position) vec4f {{
    load_vertex(vertex);
    place_vertex();
    return {at};
}}
@fragment fn fs() -> @location(0) vec4f {{ return vec4f(0.0, 0.0, 0.0, 0.25); }}
"#
        )
    };
    let whole = shader("blend=mix cull=none depth=none", "vec4f(vertex.position.xy, 0.5, 1.0)");
    std::fs::write(folder.join("whole.wgsl"), whole)?;
    let within = shader("blend=mix cull=front depth=read", "clip_position()");
    std::fs::write(folder.join("within.wgsl"), within)?;
    for samples in [1, 4] {
        for name in ["whole", "within"] {
            let mut s = Stage::new(samples)?;
            let quality = Quality { size: SIZE, samples, shadow_size: 64, ..Default::default() };
            s.renderer = Renderer::new(&s.gpu, &folder, quality)?;
            s.slab(0., -8., 12.)?;
            let id = s.slab(-1., -3., 1.5)?;
            // The box of a mark is inside out, so that its near sides are drawn with `cull=front`.
            let mut sides = cuboid(Vec3::new(9., 9., 9.))?.surfaces()[0].clone();
            sides.indices.reverse();
            let mut paint = Node::from(Mesh::single(sides)?).material(Material::imported(name, vec![]));
            paint.transform.origin.z = -5.;
            s.scene.add(paint);
            s.present()?;
            s.scene[id].transform.origin.x += 0.5;
            s.view.camera.origin[0] += 0.1;
            s.present()?;
            // The moving slab, the still wall behind it, and what the slab has laid open.
            check(s.pixel([68, 50])?, [8., 0.], 0.25);
            check(s.pixel([120, 50])?, [-2., 0.], 0.25);
            check(s.pixel([46, 50])?, [-2., 0.], 1.);
        }
    }
    std::fs::remove_dir_all(folder)?;
    Ok(())
}

#[test]
fn the_actual_leaf_shader_sways_between_pictures() -> Result<()> {
    use std::f32::consts::PI;
    let mut s = Stage::new(4)?;
    let fields = [
        ("eye", Uniform::Vec3([0.; 3])),
        ("distance", Uniform::Float(0.)),
        ("wind", Uniform::Vec4([1., 0., 0., 0.])),
        ("tint", Uniform::Vec4([1.; 4])),
        ("cover", Uniform::Vec4([0.; 4])),
        ("roughness", Uniform::Float(1.)),
        ("metallic", Uniform::Float(0.)),
        ("bend", Uniform::Float(-1.)),
        ("through", Uniform::Float(0.)),
        ("faceted", Uniform::Unsigned(0)),
    ];
    let paint = Material::imported("foliage", fields.into_iter().map(|(n, v)| (n.into(), v)).collect());
    // At all four corners the phase offset 3.1x + 2.3y is a whole turn.
    let corner = |x: f32, y: f32| Vec3::new(x * PI / 3.1, y * PI / 2.3, 0.);
    let id = s.scene.add(Mesh::single(Surface {
        positions: vec![corner(-1., -1.), corner(-1., 1.), corner(1., 1.), corner(1., -1.)],
        normals: vec![Vec3::BACK; 4],
        colors: vec![Color::WHITE; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        material: Some(paint),
        ..Default::default()
    })?);
    s.scene[id].transform.origin.z = -4.;
    let plant = |t: f32| {
        let sway = (2.7 * t - 4. * 0.47).sin();
        let shake = (5.3 * t - 4. * 2.3).sin();
        let x = 0.35 * (0.65 + 0.22 * 1.05 * sway + 0.05 * shake);
        let z = 0.35 * 0.14 * (1.3 * t - 1.6).sin();
        let y = 0.35 * 0.05 * (4.1 * t).sin() - 0.12 * (x * x + z * z);
        [20. * x, -20. * y]
    };
    s.present()?;
    s.view.time = 0.7;
    s.present()?;
    let a = plant(0.);
    let b = plant(0.7);
    check(s.pixel(CENTER)?, [b[0] - a[0], b[1] - a[1]], 0.);
    Ok(())
}

#[test]
fn a_wave_moves_the_water_surface_and_reacts_to_refraction() -> Result<()> {
    let mut s = Stage::new(4)?;
    let fields = [
        ("waves", Uniform::Numbers(vec![0., 0., 1., 0.], 4)),
        ("heights", Uniform::Numbers(vec![0.6, 0., 0., 0.], 4)),
        ("color", Uniform::Vec4([0.1, 0.4, 0.5, 1.])),
        ("shallow", Uniform::Vec4([0.5; 4])),
        ("extent", Uniform::Vec2([15., 15.])),
        ("flow", Uniform::Vec2([0.1, 0.])),
        ("clear", Uniform::Float(2.)),
        ("foam", Uniform::Float(0.)),
        ("bend", Uniform::Float(0.05)),
        ("ripples", Uniform::Float(0.)),
        ("cell", Uniform::Float(1.)),
        ("crest", Uniform::Float(0.6)),
        ("white", Uniform::Float(0.)),
        ("round", Uniform::Unsigned(0)),
        ("mirror", Uniform::Unsigned(1)),
    ];
    let paint = Material::imported("water", fields.into_iter().map(|(n, v)| (n.into(), v)).collect());
    s.scene.add(Node::from(library::plane(agentengine_core::Vec2::new(20., 20.))?).material(paint));
    s.view.camera = Pose { axes: [[1., 0., 0.], [0., 0.8, -0.6], [0., 0.6, 0.8]], origin: [0., 3., 4.] };
    s.present()?;
    s.view.time = 0.75;
    s.present()?;
    let lift = |t: f32| 0.6 * ((0.5 - 0.5 * t.sin()).powi(2) - 0.375);
    check(s.pixel(CENTER)?, [0., -20. * 0.8 * (lift(0.75) - lift(0.))], 0.5);
    Ok(())
}

#[test]
fn a_custom_vertex_helper_gets_both_times_and_both_poses() -> Result<()> {
    let mut s = Stage::new(1)?;
    let folder = std::env::temp_dir().join(format!("agentengine-motion-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let shader = r#"//! pass=opaque blend=none cull=none depth=write shadow=shared
#include "include/spatial.wgsl"
const FOG = false;
fn displacement() -> f32 {
    if frame.time > 0.0 { return 0.25 * frame.time; }
    return 0.0;
}
@vertex fn vs(vertex: VertexIn) -> @builtin(position) vec4f {
    load_vertex(vertex);
    place_vertex();
    VERTEX.y += displacement();
    return clip_position();
}
@fragment fn fs() -> @location(0) vec4f { return vec4f(1.0); }
"#;
    std::fs::write(folder.join("sway.wgsl"), shader)?;
    s.renderer =
        Renderer::new(&s.gpu, &folder, Quality { size: SIZE, samples: 1, shadow_size: 64, ..Default::default() })?;
    let id = s.scene.add(Node::from(cuboid(Vec3::new(2., 2., 0.1))?).material(Material::imported("sway", vec![])));
    s.scene[id].transform.origin.z = -3.;
    s.present()?;
    std::fs::remove_dir_all(folder)?;
    s.view.time = 0.5;
    s.scene[id].transform.origin.x = 0.25;
    s.present()?;
    check(s.pixel(CENTER)?, [5., -2.5], 0.);
    Ok(())
}

#[test]
fn a_surface_function_that_moves_points_moves_their_pixels() -> Result<()> {
    params! {
        struct Own("function") {
            unshaded: bool = true, normal_scale: f32 = 0., alone: bool = true, tint: Color = Color::WHITE,
            surface: Vec4 = Vec4::ZERO, numbers: Vec4 = Vec4::new(1., 0., 0., 0.), albedo_texture: Texture = white,
            normal_texture: Texture = white, metal_texture: Texture = white,
        }
    }
    let text = "//! numbers reach=1
        fn vertex(at: Vertex) -> vec3f { return vec3f(at.time * 0.5, 0.0, 0.0); }
        fn surface(at: Point) -> Look { var look = plain(at); look.cut = at.own.y - 0.8; return look; }";
    for cuts in [false, true] {
        let text = if cuts { text.into() } else { text.replace("look.cut = at.own.y - 0.8;", "") };
        let mut stage = Stage::new(4)?;
        stage.renderer.set_functions(vec![Function::read("slide", "slide.wgsl", &text, &|_| Ok(()))?])?;
        stage.slab(0., -8., 7.)?;
        let id = stage.slab(-0.5, -3., 1.5)?;
        let mut own = Material::with_function("slide", Own::default());
        own.reach = 1.;
        stage.scene[id].material_override = Some(own);
        stage.present()?;
        check(stage.pixel(CENTER)?, [0.; 2], 1.);
        stage.view.time = 1.;
        stage.present()?;
        check(stage.pixel(CENTER)?, [10., 0.], 0.);
        check(stage.pixel([120, 50])?, [0.; 2], 0.);
    }
    Ok(())
}

#[test]
fn one_cell_replacing_another_cannot_inherit_its_rows() -> Result<()> {
    let mut s = Stage::new(1)?;
    let id = s.slab(0., -3., 2.)?;
    let cell = |name: &str| Some(DrawCell { name: name.into(), door: false });
    s.scene.set_cell(id, cell("a"));
    s.renderer.load_cells(&s.gpu, StreamBudget::default())?;
    s.renderer.stream_cells(&s.gpu, &s.scene, &[&s.view], true)?;
    s.present()?;
    s.scene.remove(id);
    let next = s.slab(0.15, -3., 2.)?;
    s.scene.set_cell(next, cell("b"));
    s.renderer.stream_cells(&s.gpu, &s.scene, &[&s.view], true)?;
    assert!(!s.present()?.reset);
    check(s.pixel(CENTER)?, [0.; 2], 1.);
    Ok(())
}

#[test]
fn two_targets_need_one_complete_cell_list_each_then_share_the_live_budget() -> Result<()> {
    let mut s = Stage::new(1)?;
    let mesh = cuboid(Vec3::new(1., 1., 0.2))?;
    let material = Material::new(Unshaded::default());
    let first = s.scene.add(Node::from(mesh.clone()).material(material.clone()));
    s.scene[first].transform.origin.z = -3.;
    s.scene.set_cell(first, Some(DrawCell { name: "field".into(), door: false }));
    let capture = View { target: Target::Texture(Texture::target(160, 100)?), ..s.view.clone() };
    let views = [&capture, &s.view];
    let budget = StreamBudget { per_picture: 16, ..Default::default() };
    let r = &mut s.renderer;
    r.load_cells(&s.gpu, budget)?;
    assert!(r.stream_cells(&s.gpu, &s.scene, &[&capture], true)?);
    r.load(&s.gpu, &s.scene, &capture)?;
    assert!(r.can_keep_cells(&s.scene, &[&capture]));
    assert!(!r.can_keep_cells(&s.scene, &views));
    assert!(r.stream_cells(&s.gpu, &s.scene, &views, true)?);
    r.load(&s.gpu, &s.scene, &s.view)?;
    r.finish_loading();
    let pipelines = s.gpu.pipelines_made();

    let copies = MultiMesh::new(mesh, vec![Instance::default(); 1000]);
    let arriving = s.scene.add(Node::from(copies).material(material));
    s.scene.set_cell(arriving, Some(DrawCell { name: "hill".into(), door: false }));
    for _ in 0..2 {
        let exact = !r.can_keep_cells(&s.scene, &views);
        assert!(!exact);
        assert!(!r.stream_cells(&s.gpu, &s.scene, &views, exact)?);
        assert!(r.streamed().unwrap().all.uploaded <= budget.per_picture);
        for view in views {
            r.record(&s.gpu, &mut s.graph, &s.scene, view)?;
            assert!(!r.can_keep_cells(&s.scene, &[view]));
        }
        s.graph.submit(&s.gpu)?.wait(&s.gpu)?;
    }
    assert_eq!(pipelines, s.gpu.pipelines_made());
    r.resize(320, 200);
    assert!(!r.can_keep_cells(&s.scene, &views));
    assert!(r.can_keep_cells(&s.scene, &[&capture]));
    Ok(())
}

#[test]
fn a_pending_material_follows_the_motion_target_but_keeps_the_visible_texture() -> Result<()> {
    let mut s = Stage::new(4)?;
    let paint = Material::new(library::Standard::default());
    let id = s.scene.add(Node::from(cuboid(Vec3::new(2., 2., 0.2))?).material(paint.clone()));
    s.scene[id].transform.origin.z = -3.;
    s.scene.set_cell(id, Some(DrawCell { name: "field".into(), door: false }));
    s.renderer.load_cells(&s.gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    assert!(s.renderer.stream_cells(&s.gpu, &s.scene, &[&s.view], true)?);
    s.renderer.load(&s.gpu, &s.scene, &s.view)?;
    s.renderer.load_cell_targets(&s.gpu, &s.view, false)?;
    s.renderer.finish_loading();
    let pipelines = s.gpu.pipelines_made();
    s.present()?;
    let visible = s.renderer.read_back(&s.gpu)?;

    let red = Texture::rgba8(16, 16, [255, 0, 0, 255].repeat(256))?;
    paint.edit(|p: &mut library::Standard| p.albedo_texture = red)?;
    for motion in [false, true] {
        s.view.environment.vectors = motion.then(Default::default);
        assert!(s.renderer.can_keep_cells(&s.scene, &[&s.view]));
        assert!(!s.renderer.stream_cells(&s.gpu, &s.scene, &[&s.view], false)?);
        if motion {
            assert!(s.present()?.reset);
            assert!(!s.present()?.reset);
            check(s.pixel(CENTER)?, [0.; 2], 0.);
        } else {
            s.submit()?;
            assert!(s.renderer.motion_report().is_none());
        }
        assert!(s.renderer.read_back(&s.gpu)? == visible);
        assert!(s.renderer.streamed().unwrap().all.uploaded <= 16);
    }
    assert!(s.renderer.stream_cells(&s.gpu, &s.scene, &[&s.view], true)?);
    s.present()?;
    assert!(s.renderer.read_back(&s.gpu)? != visible);
    assert_eq!(s.gpu.pipelines_made(), pipelines);
    Ok(())
}

#[test]
fn motion_can_be_left_out_and_restored_without_changing_the_color_picture() -> Result<()> {
    for samples in [1, 4] {
        let mut s = Stage::new(samples)?;
        s.slab(0., -3., 2.)?;
        s.view.environment.vectors = None;
        s.submit()?;
        let before = s.renderer.read_back(&s.gpu)?;
        assert!(s.renderer.motion_report().is_none() && s.renderer.recorded_motion().is_none());
        s.view.environment.vectors = Some(Default::default());
        s.present()?;
        s.present()?;
        assert_eq!(s.renderer.read_back(&s.gpu)?, before);
        s.view.environment.vectors = None;
        s.submit()?;
        assert!(s.renderer.motion_report().is_none() && s.pixel(CENTER).is_err());
        assert_eq!(s.renderer.read_back(&s.gpu)?, before);
    }
    Ok(())
}

#[test]
fn clipping_and_a_particle_sized_edge_choose_the_nearest_covered_sample() -> Result<()> {
    let mut s = Stage::new(4)?;
    let id = s.slab(-4.5, -3., 1.)?;
    s.present()?;
    s.scene[id].transform.origin.x = -2.;
    s.present()?;
    check(s.pixel([40, 50])?, [50., 0.], 1.);
    // Place the right edge three-quarters of the way across a pixel. Its
    // covered samples are closer than the sky and have the same motion.
    s.scene[id].transform.origin.x += 0.5375;
    s.present()?;
    let edge = s.pixel([60, 50])?;
    assert!(edge.depth > 0. && edge.color[0] > 0. && edge.color[0] < s.pixel([50, 50])?.color[0]);
    check(edge, [10.75, 0.], 0.);
    Ok(())
}

#[test]
fn one_recording_keeps_views_of_different_layers_independent() -> Result<()> {
    let mut s = Stage::new(1)?;
    let a = s.slab(0., -3., 2.)?;
    let b = s.slab(0., -3., 2.)?;
    s.scene[a].layers = 1;
    s.scene[b].layers = 2;
    let mut other = s.view.clone();
    s.view.layers = 1;
    other.layers = 2;
    s.renderer.record(&s.gpu, &mut s.graph, &s.scene, &s.view)?;
    let left = s.renderer.recorded_motion().unwrap();
    s.renderer.record(&s.gpu, &mut s.graph, &s.scene, &other)?;
    let right = s.renderer.recorded_motion().unwrap();
    s.graph.submit(&s.gpu)?.wait(&s.gpu)?;
    right.presented();
    left.presented();
    s.scene[a].transform.origin.x += 0.25;
    s.scene[b].transform.origin.x -= 0.25;
    assert!(!s.present()?.reset);
    check(s.pixel(CENTER)?, [5., 0.], 0.);
    s.view = other;
    assert!(!s.present()?.reset);
    check(s.pixel(CENTER)?, [-5., 0.], 0.);
    Ok(())
}

#[test]
fn a_loaded_empty_view_needs_no_new_pipeline_and_a_missing_variant_has_a_fix() -> Result<()> {
    let mut s = Stage::new(1)?;
    let shaders = Shaders::default();
    let quality = Quality { size: SIZE, samples: 1, shadow_size: 64, ..Default::default() };
    s.renderer.preload_with(&s.gpu, &[Preload { shaders: &shaders, quality, scenes: vec![(&s.scene, &s.view)] }])?;
    s.renderer.finish_loading();
    let count = s.gpu.pipelines_made();
    s.present()?;
    assert_eq!(s.gpu.pipelines_made(), count);
    s.renderer = Renderer::new(&s.gpu, "", quality)?;
    s.renderer.load(&s.gpu, &s.scene, &View::default())?;
    s.renderer.finish_loading();
    let error = s.submit().unwrap_err().to_string();
    assert!(error.contains("pixel motion") && error.contains("preload_with"), "{error}");
    Ok(())
}

#[test]
fn mist_without_a_surface_keeps_its_shadow_and_motion_after_a_shader_reload() -> Result<()> {
    for samples in [1, 4] {
        let mut s = Stage::new(samples)?;
        s.view.camera.origin[2] = 10.;
        let env = &mut s.view.environment;
        let sun = agentengine_core::Transform3D::IDENTITY.looking_at(-Vec3::RIGHT, Vec3::UP);
        env.sun = Some(Directional { pose: sun.into(), energy: 4., ..Default::default() });
        env.shadows = Some(Shadows { split: 1., distance: 18., ..Default::default() });
        env.cloud_shadows = true;
        let cloud = Cloud { size: Vec3::splat(4.), shadow: 1., ..Default::default() };
        env.air = Some(Air { density: 0., scatter: 0., clouds: vec![cloud], ..Default::default() });
        let mut ordinary = s.view.clone();
        ordinary.environment.vectors = None;
        let set = Preload {
            shaders: &Shaders::default(),
            quality: Quality { size: SIZE, samples, shadow_size: 64, ..Default::default() },
            scenes: vec![(&s.scene, &ordinary), (&s.scene, &s.view)],
        };
        s.renderer.preload_with(&s.gpu, &[set])?;
        s.renderer.finish_loading();
        for reload in [false, true] {
            if reload {
                // Reload a different view so that loading it cannot warm either of these targets.
                s.renderer.reload(&s.gpu, &s.scene, &View::default())?;
            }
            let made = s.gpu.pipelines_made();
            s.renderer.draw(&s.gpu, &mut s.graph, &s.scene, &ordinary)?.0.wait(&s.gpu)?;
            assert!(s.renderer.motion_report().is_none());
            let shaded = s.renderer.read_back(&s.gpu)?;
            assert!(s.present()?.reset);
            let report = s.renderer.cloud_shadows().unwrap();
            assert_eq!((report.clouds, report.sun, report.draws), (1, 1, 1));
            assert!(shaded == s.renderer.read_back(&s.gpu)?);
            s.view.environment.air.as_mut().unwrap().clouds[0].shadow = 0.;
            assert_eq!(s.present()?.index, 1);
            assert_eq!(s.renderer.cloud_shadows().unwrap().draws, 0);
            assert!(shaded != s.renderer.read_back(&s.gpu)?);
            s.view.environment.air.as_mut().unwrap().clouds[0].shadow = 1.;
            assert_eq!(s.gpu.pipelines_made(), made);
        }
    }
    Ok(())
}

#[test]
fn a_different_copy_count_rejects_only_that_groups_history() -> Result<()> {
    let mut s = Stage::new(1)?;
    let mut copy = Instance::default();
    copy.transform.origin = Vec3::new(-2., 0., -3.);
    let mesh = cuboid(Vec3::ONE)?;
    let group =
        s.scene.add(Node::from(MultiMesh::new(mesh, vec![copy; 3])).material(Material::new(Unshaded::default())));
    let other = s.slab(0., -3., 1.5)?;
    s.present()?;
    let lists = s.renderer.rebuilds();
    for (n, dx) in [(1, 0.25), (3, -0.25)] {
        let Content::MultiMesh(m) = &mut s.scene[group].content else { unreachable!() };
        m.visible = Some(n);
        s.scene[other].transform.origin.x += dx;
        assert!(!s.present()?.reset);
        check(s.pixel([40, 50])?, [0.; 2], 1.);
        check(s.pixel(CENTER)?, [dx * 20., 0.], 0.);
        assert_eq!(s.renderer.rebuilds(), lists);
    }
    Ok(())
}
