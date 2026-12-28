use super::*;
use crate::pose::Pose;

fn camera() -> View {
    View {
        pose: Pose::default(),
        near: 0.1,
        far: 100.,
        width: 1.,
        height: 1.,
        shift: [0.; 2],
        parallel: false,
        shadow_anchor: [0.; 3],
        mirror: None,
    }
}

fn room(front: f64, back: f64) -> RoomBox {
    RoomBox { min: [-6., -5., -back], max: [6., 5., -front] }
}

fn door(rooms: [Option<usize>; 2], x: f64, depth: f64) -> Opening {
    let corners = [[-0.5, -1.], [0.5, -1.], [0.5, 1.], [-0.5, 1.]].map(|[dx, y]| [x + dx, y, -depth]);
    Opening { rooms, corners, open: true }
}

fn at(p: V3) -> Bounds {
    Bounds { min: sub(p, [0.05; 3]), max: add(p, [0.05; 3]) }
}

#[test]
fn an_incomplete_room_opens_its_neighbours_to_the_outside_but_leaves_other_walls_intact() {
    let rooms = [room(2., 4.), room(4., 6.), room(6., 9.)];
    let openings = [door([Some(0), Some(1)], 0., 4.)];
    let camera = camera();
    let sight = Sight::with_missing(&camera, &rooms, &openings, &[true, false, false]);
    assert!(sight.allows(0, &at([1., 0., -3.])));
    assert!(sight.allows(1, &at([0., 0., -5.])));
    assert!(!sight.allows(1, &at([2., 0., -5.])));
    assert!(!sight.allows(2, &at([0., 0., -7.])));
    assert!(!Sight::new(&camera, &rooms, &openings).allows(1, &at([0., 0., -5.])));
}

#[test]
fn only_hide_bounds_safely_inside_their_room() {
    let sight = Sight::new(&camera(), &[room(2., 8.)], &[]);
    let inside = at([0., 0., -4.]);
    assert!(!sight.allows(0, &inside));
    assert!(sight.allows(1, &inside));
    assert!(sight.allows(0, &at([0., 0., -2.])));
    assert!(sight.allows(0, &at([0., 0., -1.])));
    assert!(sight.allows(0, &at([0., 0., -2.0501])));
    assert!(sight.allows(0, &at([f64::NAN, 0., -4.])));
    assert!(sight.allows(0, &Bounds { min: inside.max, max: inside.min }));
}

#[test]
fn a_shared_door_works_from_either_side_and_closes_immediately() {
    let rooms = [room(-2., 2.), room(2., 6.)];
    let mut doors = [door([Some(0), Some(1)], 0., 2.)];
    let mut view = camera();
    for (here, there, z) in [(0, 1, -4.), (1, 0, 0.)] {
        let sight = Sight::new(&view, &rooms, &doors);
        assert!(sight.allows(here, &at(view.pose.origin)));
        assert!(sight.allows(there, &at([0., 0., z])));
        assert!(!sight.allows(there, &at([2., 0., z])));
        doors[0].open = false;
        assert!(!Sight::new(&view, &rooms, &doors).allows(there, &at([0., 0., z])));
        doors[0].open = true;
        view.pose.origin[2] = -4.;
        view.pose.axes[0][0] = -1.;
        view.pose.axes[2][2] = -1.;
    }
}

#[test]
fn two_entrances_leave_the_wall_between_them_hidden() {
    let mut doors = [door([None, Some(0)], -1., 2.), door([Some(0), None], 1., 2.)];
    doors[1].corners.reverse();
    let sight = Sight::new(&camera(), &[room(2., 8.)], &doors);
    for x in [-2., 2.] {
        assert!(sight.allows(0, &at([x, 0., -4.])));
    }
    assert!(!sight.allows(0, &at([0., 0., -4.])));
    assert!(!sight.allows(0, &at([2., 3., -4.])));
}

#[test]
fn keep_a_corner_in_view_and_allow_more_on_approach() {
    let rooms = [room(2., 8.)];
    let doors = [door([None, Some(0)], 0., 2.)];
    let sight = Sight::new(&camera(), &rooms, &doors);
    assert!(sight.allows(0, &at([1.04, 2.04, -4.])));
    let side = at([2., 0., -4.]);
    assert!(!sight.allows(0, &side));
    let mut view = camera();
    view.pose.origin[2] = -1.5;
    assert!(Sight::new(&view, &rooms, &doors).allows(0, &side));
    let back = door([None, Some(0)], 0., 8.);
    assert!(!Sight::new(&view, &rooms, &[back]).allows(0, &at([0., 0., -4.])));
}

#[test]
fn a_nested_room_needs_a_ray_through_both_openings() {
    let rooms = [room(2., 8.), room(4., 7.)];
    let mut doors = [door([None, Some(0)], 0., 2.), door([Some(0), Some(1)], 0.75, 4.)];
    let sight = Sight::new(&camera(), &rooms, &doors);
    assert!(sight.allows(1, &at([0.5, 0., -6.])));
    assert!(!sight.allows(1, &at([-0.5, 0., -6.])));
    assert!(!sight.allows(1, &at([1.7, 0., -6.])));
    doors[1] = door([Some(0), Some(1)], 2., 4.);
    assert!(!Sight::new(&camera(), &rooms, &doors).allows(1, &at([3., 0., -6.])));
    let mut view = camera();
    view.pose.origin[2] = -5.;
    let inside = Sight::new(&view, &rooms, &[]);
    assert!(inside.allows(0, &at([0., 0., -7.5])));
    assert!(inside.allows(1, &at([0., 0., -6.])));
}

#[test]
fn a_cycle_can_lead_outside_and_into_another_room() {
    let rooms = [room(-2., 2.), room(2., 4.), room(6., 10.)];
    let mut doors = [
        door([Some(0), Some(1)], 0., 2.),
        door([Some(1), None], 0., 4.),
        door([Some(0), None], 0., -2.),
        door([None, Some(2)], 0., 6.),
    ];
    let target = at([0., 0., -8.]);
    let sight = Sight::new(&camera(), &rooms, &doors);
    assert!(sight.allows(2, &target));
    assert!(!sight.allows(2, &at([1., 0., -8.])));
    doors[1].open = false;
    // The only other exit is behind the eye.
    assert!(!Sight::new(&camera(), &rooms, &doors).allows(2, &target));
}

#[test]
fn both_routes_around_a_cycle_can_reach_the_next_room() {
    let mut rooms = [room(2., 4.), room(4., 6.), room(6., 10.)];
    rooms[0].max[0] = 0.;
    let mut doors = [
        door([None, Some(0)], -0.5, 2.),
        door([Some(0), Some(1)], -1., 4.),
        door([None, Some(1)], 1., 4.),
        door([Some(1), Some(2)], -1.5, 6.),
        door([Some(1), Some(2)], 1.5, 6.),
    ];
    for _ in 0..2 {
        let sight = Sight::new(&camera(), &rooms, &doors);
        assert!(sight.allows(2, &at([-2., 0., -8.])));
        assert!(sight.allows(2, &at([2., 0., -8.])));
        assert!(!sight.allows(2, &at([0., 0., -8.])));
        doors.reverse();
    }
}

#[test]
fn near_clip_may_skip_an_entrance_or_a_solid_wall() {
    let view = View { near: 1., ..camera() };
    let target = at([2., 0., -4.]);
    let rooms = [room(0.9, 8.)];
    let doors = [door([None, Some(0)], 0., 0.9)];
    assert!(Sight::new(&view, &rooms, &doors).allows(0, &target));
    assert!(Sight::new(&view, &[room(2., 8.)], &doors).allows(0, &target));
    assert!(Sight::new(&view, &rooms, &[]).allows(0, &target));
    assert!(Sight::new(&view, &[room(-1., 0.5), room(2., 8.)], &[]).allows(1, &target));
    assert!(Sight::new(&camera(), &[room(0., 8.)], &[]).allows(0, &target));
    // Only a corner of the shifted near plane can see past this wall.
    let corner = RoomBox { min: [1.4, -2., -8.], max: [6., 2., -0.8] };
    let shifted = View { shift: [0.5, 0.], ..view };
    assert!(Sight::new(&shifted, &[corner], &[]).allows(0, &target));
}

#[test]
fn a_side_window_can_extend_behind_the_eye() {
    let mut view = camera();
    let offset = [1e7, -2e7, 3e7];
    view.pose.origin = offset;
    let shell = RoomBox { min: add(offset, [2., -3., -12.]), max: add(offset, [6., 3., 2.]) };
    let corners = [[2., -1., 1.], [2., -1., -4.], [2., 1., -4.], [2., 1., 1.]].map(|p| add(offset, p));
    let window = Opening { rooms: [None, Some(0)], corners, open: true };
    let sight = Sight::new(&view, &[shell], &[window]);
    assert!(sight.allows(0, &at(add(offset, [4., 0., -6.]))));
    assert!(!sight.allows(0, &at(add(offset, [4., 0., -10.]))));
}

#[test]
fn a_rotated_window_and_a_shifted_lens_keep_their_own_edges() {
    let mut window = door([None, Some(0)], 0., 2.);
    window.corners = [[-1., 0., -2.], [0., -1., -2.], [1., 0., -2.], [0., 1., -2.]];
    let rooms = [room(2., 8.)];
    let sight = Sight::new(&camera(), &rooms, &[window]);
    assert!(sight.allows(0, &at([0.9, 0.9, -4.])));
    assert!(!sight.allows(0, &at([1.3, 1.3, -4.])));
    let view = View { width: 0.25, shift: [1., 0.], ..camera() };
    let doors = [door([None, Some(0)], 0., 2.), door([None, Some(0)], 2., 2.)];
    let sight = Sight::new(&view, &rooms, &doors);
    assert!(!sight.allows(0, &at([0., 0., -4.])));
    assert!(sight.allows(0, &at([4., 0., -4.])));
}

#[test]
fn unusual_cameras_and_bad_input_disable_rejection() {
    let target = at([0., 0., -4.]);
    let rooms = [room(2., 8.)];
    let mut flat = camera();
    flat.pose.axes[1] = flat.pose.axes[0];
    for view in [
        View { parallel: true, ..camera() },
        View { mirror: Some(1.), ..camera() },
        View { near: 0., ..camera() },
        View { shift: [f64::NAN, 0.], ..camera() },
        flat,
    ] {
        assert!(Sight::new(&view, &rooms, &[]).allows(0, &target));
    }
    for ends in [[Some(1), None], [None, None], [Some(0), Some(0)]] {
        assert!(Sight::new(&camera(), &rooms, &[door(ends, 2., 2.)]).allows(0, &target));
    }
    let mut bad = door([None, Some(0)], 2., 2.);
    bad.corners.swap(0, 1);
    assert!(Sight::new(&camera(), &rooms, std::slice::from_ref(&bad)).allows(0, &target));
    bad.corners[0][2] = f64::NAN;
    assert!(Sight::new(&camera(), &rooms, &[bad]).allows(0, &target));
    assert!(Sight::new(&camera(), &[room(2., 8.), room(3., 2.)], &[]).allows(0, &target));
}

#[test]
fn sixty_rooms_fit_but_excessive_paths_discard_partial_results() {
    let rooms: Vec<_> = (2..62).map(|z| room(z as f64, z as f64 + 1.)).collect();
    let doors: Vec<_> = (0..rooms.len()).map(|i| door([i.checked_sub(1), Some(i)], 0., i as f64 + 2.)).collect();
    let sight = Sight::new(&camera(), &rooms, &doors);
    assert!(sight.allows(59, &at([0., 0., -61.5])));
    assert!(!sight.allows(59, &at([1., 0., -61.5])));
    let too_many = vec![doors[0].clone(); 300];
    assert!(Sight::new(&camera(), &rooms, &too_many).allows(59, &at([1., 0., -61.5])));
}
