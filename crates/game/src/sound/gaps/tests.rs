use super::*;
use crate::sound::{Around, Ear};
use agentengine_core::Transform3D;
use std::cell::Cell;

const EAR: Vec3 = Vec3::new(0., 0., 4.);
const SOUND: Vec3 = Vec3::new(0., 0., -4.);
const WALL: Wall = Wall { entity: 1, near: 3.7, far: 3.7, unit: 1. };

fn ask<'a>(walls: crate::sound::space::Walls<'a>) -> Around<'a> {
    Around {
        world: None,
        ear: Ear::Space(Transform3D::IDENTITY),
        more: &[],
        walls,
        hits: &|_, _, _, _| None,
        motion: None,
        game: None,
        now: None,
        usual: None,
    }
}

#[test]
fn a_recess_blocked_at_the_far_end_is_not_a_gap() {
    let checked = Cell::new(0);
    let walls = |_: Vec3, to: Vec3, _: bool| {
        (to == SOUND).then(|| {
            checked.set(checked.get() + 1);
            WALL
        })
    };
    let around = ask(&walls);
    let spent = Cell::new(0);
    let rays = Rays::limited(&around, &spent, 160);
    let mut gaps = Gaps::default();
    gaps.behind(WALL, EAR, SOUND, false);
    assert!(gaps.routes(&rays, EAR, SOUND, 20.).is_none());
    assert!(gaps.failed());
    assert_eq!(checked.get(), 23);
    assert_eq!(spent.get(), 3 * checked.get());
}

#[test]
fn a_panel_can_close_after_the_clear_bound_but_before_the_last_halving() {
    for blocked in 0..3 {
        let closed = Cell::new(false);
        let walls = |a: Vec3, b: Vec3, _: bool| {
            let leg = if a == EAR {
                0
            } else if b == SOUND {
                2
            } else {
                1
            };
            (closed.get() && leg == blocked).then_some(WALL)
        };
        let around = ask(&walls);
        let mut gaps = Gaps::default();
        // One successful trial, but no rays for the first midpoint yet.
        let spent = Cell::new(0);
        gaps.behind(WALL, EAR, SOUND, false);
        assert!(gaps.routes(&Rays::limited(&around, &spent, 3), EAR, SOUND, 20.).is_none());
        assert!(gaps.search.as_ref().unwrap().clear);
        closed.set(true);
        gaps.invalidate(&[Aabb::default().grow(10.)]);
        for _ in 0..100 {
            let spent = Cell::new(0);
            gaps.behind(WALL, EAR, SOUND, false);
            assert!(gaps.routes(&Rays::limited(&around, &spent, 1), EAR, SOUND, 20.).is_none());
            if gaps.failed() {
                break;
            }
        }
        assert!(gaps.failed(), "a blocked leg {blocked} must rule out the old upper bound");
    }
}

#[test]
fn one_ray_at_a_time_finds_the_same_edge_and_checks_a_new_obstruction() {
    let closed = Cell::new(false);
    let calls = Cell::new(0);
    // The outermost step is 1.3 m. It needs one extra halving to get within four cm.
    let walls = |a: Vec3, b: Vec3, _: bool| {
        calls.set(calls.get() + 1);
        (a.z > 0. && b.z < 0. && (a.x < 6.24 || closed.get())).then_some(WALL)
    };
    let around = ask(&walls);
    let mut gaps = Gaps::default();
    let mut answer = None;
    for _ in 0..100 {
        let spent = Cell::new(0);
        let rays = Rays::limited(&around, &spent, 1);
        gaps.behind(WALL, EAR, SOUND, false);
        answer = gaps.routes(&rays, EAR, SOUND, 30.);
        assert!(spent.get() <= 1);
        if answer.is_some() {
            break;
        }
        assert!(!gaps.failed(), "an exhausted budget is not a failed search");
    }
    let found = answer.unwrap();
    assert!((6.24..6.28).contains(&found.points()[1].x), "{found:?}");
    let count = calls.get();
    let spent = Cell::new(0);
    let rays = Rays::limited(&around, &spent, 160);
    let near = EAR + Vec3::RIGHT * 0.24;
    gaps.behind(WALL, near, SOUND, false);
    assert!(gaps.routes(&rays, near, SOUND, 30.).is_some());
    assert_eq!(calls.get(), count, "a small move keeps the gap");
    let far = EAR + Vec3::RIGHT * 0.25;
    gaps.behind(WALL, far, SOUND, false);
    assert!(gaps.routes(&rays, far, SOUND, 30.).is_some());
    assert!(calls.get() > count, "a quarter metre asks again");
    closed.set(true);
    gaps.invalidate(&[Aabb::default().grow(10.)]);
    gaps.behind(WALL, far, SOUND, false);
    assert!(gaps.routes(&rays, far, SOUND, 30.).is_none());
    assert!(gaps.failed());
}

#[test]
fn no_gap_above_a_flat_wall_and_no_path_out_of_range() {
    let walls = |a: Vec3, b: Vec3, _: bool| (a.z > 0. && b.z < 0. && a.y < 1.1).then_some(WALL);
    let around = ask(&walls);
    let spent = Cell::new(0);
    let rays = Rays::limited(&around, &spent, 160);
    let mut gaps = Gaps::default();
    gaps.behind(WALL, EAR, SOUND, false);
    let route = gaps.routes(&rays, EAR, SOUND, 10.).unwrap();
    assert!((1.1..1.14).contains(&route.points()[1].y));
    assert!(gaps.routes(&rays, EAR, SOUND, 8.01).is_none());
    let mut flat = Gaps::default();
    let ear = Vec3::new(0., 4., 0.);
    let sound = -ear;
    let walls = |from: Vec3, to: Vec3, _: bool| {
        assert_eq!((from.z, to.z), (0., 0.));
        (from.y > 0. && to.y < 0.).then_some(WALL)
    };
    let around = ask(&walls);
    let rays = Rays::limited(&around, &spent, 160);
    flat.behind(WALL, ear, sound, true);
    assert!(flat.routes(&rays, ear, sound, 20.).is_none());
    assert!(flat.failed());
}
