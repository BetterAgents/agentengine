use super::*;

fn camera() -> View {
    View {
        pose: Pose::default(),
        near: 0.1,
        far: 100.,
        width: 1.,
        height: 9. / 16.,
        shift: [0.; 2],
        parallel: false,
        shadow_anchor: [0.; 3],
        mirror: None,
    }
}

fn at(origin: V3) -> Pose {
    Pose { origin, ..Pose::default() }
}

fn around(p: V3, half: V3) -> Bounds {
    Bounds { min: sub(p, half), max: add(p, half) }
}

#[test]
fn ground_requires_a_complete_crossing_between_both_extreme_heights() {
    let land = Bounds { min: [-4., 0., -12.], max: [4., 1., -4.] };
    let mut view = camera();
    view.pose.origin = [0., 2., 0.];
    let mut depth = Depth::new(&view, 1920).unwrap();
    depth.ground(&land);
    assert!(depth.hides(&around([2., -2., -20.], [0.03; 3])));
    // This ray touches the lower rectangle but may entirely miss a ridge on its front edge.
    assert!(!depth.hides(&around([2., -2., -12.], [0.03; 3])));
    assert!(!depth.hides(&around([2., 1., -20.], [0.03; 3])));
    view.pose.origin[1] = 0.9;
    let mut below = Depth::new(&view, 1920).unwrap();
    below.ground(&land);
    assert!(below.values().iter().all(|z| z.is_infinite()));
    view.pose.origin[1] = 2.;
    view.near = 7.;
    let mut cut = Depth::new(&view, 1920).unwrap();
    cut.ground(&land);
    assert!(cut.values().iter().all(|z| z.is_infinite()));
}

#[test]
fn a_face_has_no_diagonal_gap_and_never_hides_its_own_depth() {
    let mut depth = Depth::new(&camera(), 1280).unwrap();
    assert_eq!(depth.values().len(), WIDTH * HEIGHT);
    assert!(depth.values().iter().all(|&z| z == f32::INFINITY));
    depth.block(&at([0., 0., -5.5]), [4., 3., 1.]);
    depth.block(&at([0., 0., -9.]), [3.; 3]);
    for y in 34..110 {
        for x in 78..178 {
            assert!((5.0..5.001).contains(&depth.values()[y * WIDTH + x]));
        }
    }
    assert!(depth.hides(&around([0., 0., -6.], [0.9; 3])));
    for z in [4., 5., 5.000001] {
        assert!(!depth.hides(&around([0., 0., -z], [0.; 3])));
    }
    assert!(!depth.hides(&around([0., 0., -6.], [1.1; 3])));
    assert!(!depth.hides(&around([4., 0., -10.], [0.2; 3])));
}

#[test]
fn a_slit_narrower_than_one_cell_keeps_the_whole_subject() {
    let mut depth = Depth::new(&camera(), 1280).unwrap();
    for (a, b) in [(-3., 0.59), (0.60, 3.)] {
        depth.block(&at([(a + b) * 0.5, 0., -5.01]), [b - a, 4., 0.02]);
    }
    for x in [-2.5, 0., 2.5] {
        assert!(depth.hides(&around([x, 0., -10.], [0.1; 3])));
    }
    assert_eq!(depth.values()[72 * WIDTH + 143], f32::INFINITY);
    assert!(!depth.hides(&around([0., 0., -10.], [2.5, 1., 0.1])));
}

#[test]
fn a_pixel_of_clearance_uses_the_full_picture_width() {
    // The edge lies a tenth of a cell beyond column 143.
    let edge = 16.1 * 5. / 128.;
    for (pixels, covered) in [(640, false), (4096, true)] {
        let mut depth = Depth::new(&camera(), pixels).unwrap();
        depth.block(&at([0., 0., -5.5]), [2. * edge, 2., 1.]);
        assert_eq!(depth.values()[72 * WIDTH + 143].is_finite(), covered);
    }
}

#[test]
fn neither_an_inside_eye_nor_a_clipped_front_exposes_the_back_as_a_blocker() {
    let mut depth = Depth::new(&View { near: 1., ..camera() }, 1280).unwrap();
    for z in [0., -2., -2.5, -3.] {
        depth.block(&at([0., 0., z]), [4.; 3]);
    }
    assert!(depth.values().iter().all(|&v| v == f32::INFINITY));
}

#[test]
fn triangle_across_the_eye_clips_whole_cells_at_both_ends() {
    let view = View { near: 1., far: 2., ..camera() };
    // On this plane -z = 1 + x. The visible strip is between columns 128 and 192.
    let mut depth = Depth::new(&view, 1280).unwrap();
    depth.triangle([[-4., -4., 3.], [4., -4., -5.], [0., 4., -1.]]);
    let row = &depth.values()[72 * WIDTH..];
    for x in [100, 127, 128, 191, 192, 200] {
        assert_eq!(row[x], f32::INFINITY);
    }
    assert!((1. / (1. - 33. / 128.)..1.36).contains(&row[160]));
    assert!(depth.hides(&around([0.4, 0., -1.6], [0.01; 3])));
    assert!(!depth.hides(&around([0.4, 0., -1.6], [0.01, 0.01, 0.61])));
}

#[test]
fn either_winding_leaves_cells_cut_by_a_triangle_edge_open() {
    let [a, b, c] = [[-2., -2., -4.], [2., -2., -4.], [-2., 2., -4.]];
    for triangle in [[a, b, c], [c, b, a]] {
        let mut depth = Depth::new(&camera(), 1280).unwrap();
        depth.triangle(triangle);
        assert!(depth.hides(&around([-1., -1., -6.], [0.1; 3])));
        assert!(!depth.hides(&around([1., 1., -6.], [0.1; 3])));
        assert_eq!(depth.values()[72 * WIDTH + 128], f32::INFINITY);
    }
}

#[test]
fn shifted_turned_camera_keeps_up_at_the_top_and_allows_for_float_positions() {
    let pose = Pose { axes: [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]], origin: [15000., -10000., 5000.] };
    let view = View { pose, shift: [0.375, 0.125], ..camera() };
    let mut depth = Depth::new(&view, 1023).unwrap();
    depth.block(&pose.mul(&at([1.5, 1., -4.5])), [0.8, 0.6, 1.]);
    assert!((4.0..4.1).contains(&depth.values()[56 * WIDTH + 128]));
    assert_eq!(depth.values()[88 * WIDTH + 128], f32::INFINITY);
    assert!(depth.hides(&around(pose.apply([3., 2., -8.]), [0.05; 3])));
    assert!(!depth.hides(&around(pose.apply([1.5, 1., -4.0001]), [0.; 3])));
}

#[test]
fn unreliable_inputs_leave_the_picture_open() {
    assert!(Depth::new(&camera(), 0).is_none());
    for view in [
        View { parallel: true, ..camera() },
        View { mirror: Some(0.), ..camera() },
        View { width: 0., ..camera() },
        View { height: f64::NAN, ..camera() },
        View { near: -1., ..camera() },
        View { pose: Pose { axes: [[0.; 3]; 3], ..Pose::default() }, ..camera() },
    ] {
        assert!(Depth::new(&view, 1280).is_none());
    }
    let mut depth = Depth::new(&camera(), 1280).unwrap();
    let mut wall = at([0., 0., -5.]);
    depth.block(&wall, [5., 5., 0.]);
    wall.axes[2][2] = -1.;
    depth.block(&wall, [5.; 3]);
    wall.axes[2] = wall.axes[1];
    depth.block(&wall, [5.; 3]);
    depth.triangle([[-2., -2., -5.], [0., 0., -5.], [2., 2., -5.]]);
    depth.triangle([[f64::NAN; 3]; 3]);
    assert!(depth.values().iter().all(|&v| v == f32::INFINITY));
}

#[test]
fn rays_through_slanted_box_cells_enter_no_later_than_the_stored_distance() {
    let eye = Pose { axes: [[1., 0., 0.], [0., 0.8, 0.6], [0., -0.6, 0.8]], origin: [12., 9., -3.] };
    let view = View { pose: eye, shift: [0.17, -0.08], near: 0.8, ..camera() };
    let half = [1.7, 0.9, 0.6];
    for center in [[0.5, -0.3, -5.], [-2., 0.8, -3.], [1.6, -0.1, -1.8]] {
        let wall = Pose { axes: [[0.8, 0., -0.6], [0., 1., 0.], [0.6, 0., 0.8]], origin: eye.apply(center) };
        let mut depth = Depth::new(&view, 1920).unwrap();
        depth.block(&wall, scale(half, 2.));
        let local = wall.inverse();
        let origin = local.apply(eye.origin);
        let mut covered = 0;
        for (i, &z) in depth.values().iter().enumerate().filter(|(_, z)| z.is_finite()) {
            covered += 1;
            for (u, v) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.), (0.5, 0.5)] {
                let x = ((i % WIDTH) as f64 + u) / WIDTH as f64;
                let y = ((i / WIDTH) as f64 + v) / HEIGHT as f64;
                let ray = local.turn(eye.turn([
                    view.shift[0] + view.width * (2. * x - 1.),
                    view.shift[1] + view.height * (1. - 2. * y),
                    -1.,
                ]));
                // Intersect the three slabs in the box's own coordinates.
                let (mut enter, mut leave) = (f64::NEG_INFINITY, f64::INFINITY);
                for j in 0..3 {
                    let a = (-half[j] - origin[j]) / ray[j];
                    let b = (half[j] - origin[j]) / ray[j];
                    enter = enter.max(a.min(b));
                    leave = leave.min(a.max(b));
                }
                assert!(enter <= leave && enter >= view.near && enter <= f64::from(z) && f64::from(z) <= view.far);
            }
        }
        assert!(covered > 100, "{center:?} covered {covered} cells");
    }
}
