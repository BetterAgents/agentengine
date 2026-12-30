//! Extra solver iterations. The largest number among bodies that touch or are joined holds for all of them, so one body
//! with 100 of them in a large heap makes the whole heap 25 times as slow. With a [`Physics::crowd_limit`] each step
//! limits what they cost in all.
use super::dim::*;
use super::physics::{Link, Physics};
use crate::common::Problem;

/// Never fewer than these, whatever they cost. Limbs have 4.
const LEAST: u32 = 8;
/// Extra iterations times the contacts and joints that they are for, in one step.
const MOST: u64 = 600_000;

/// The largest number that all may have, if so many `pairs` want each number.
fn most_extra(pairs: &[u64; 101], most: u32) -> u32 {
    let cost = |cap: u32| pairs.iter().zip(0_u32..).map(|(count, wish)| count * u64::from(wish.min(cap))).sum::<u64>();
    (LEAST..most).rev().find(|&cap| cost(cap) <= MOST).unwrap_or(LEAST)
}

/// Where a tree ends whose members each know one that is nearer to its root.
pub(super) fn root(next: &mut [usize], mut at: usize) -> usize {
    while next[at] != at {
        next[at] = next[next[at]];
        at = next[at];
    }
    at
}

impl Physics {
    /// Before the solver, and after a look at the crowds: so many pairs can touch among them. Their contacts are only
    /// known after the step in which they meet.
    pub(super) fn limit_extra(&mut self, crowd: u64) {
        let most = self.most_extra;
        // Nobody has fewer than was asked for as long as nobody asks for more than this.
        if FLAT || most <= LEAST {
            return;
        }
        let cap = if self.crowd_limit == 0 { most } else { self.extra_that_fits(crowd) };
        let state = &mut *self.state;
        for link in state.links.iter().flatten() {
            let (Some(handle), Some(body)) = (link.rigid, &link.body) else { continue };
            let extra = extra_iterations(body).min(cap as usize);
            if state.bodies.get(handle).is_some_and(|body| body.additional_solver_iterations() != extra) {
                state.bodies[handle].set_additional_solver_iterations(extra);
            }
        }
    }

    /// One for all of them, and the same in each step.
    pub(super) fn extra_problem(&self) -> Option<Problem> {
        if FLAT || self.most_extra <= LEAST {
            return None;
        }
        let lowered = |link: &&Link| {
            let wish = link.body.as_ref().map_or(0, extra_iterations);
            let body = link.rigid.and_then(|handle| self.state.bodies.get(handle));
            body.is_some_and(|body| body.additional_solver_iterations() < wish)
        };
        let cause =
            "it asks for more extra iterations than one step can take for all that touches it, so it gets fewer";
        let fix = "give `iterations` only to the few bodies that need them, and keep those away from large heaps";
        self.state.links.iter().flatten().map(Box::as_ref).find(lowered).map(|link| link.problem(cause, fix))
    }

    fn extra_that_fits(&self, crowd: u64) -> u32 {
        let (state, most) = (&self.state, self.most_extra);
        let touching = || state.narrow.contact_pairs().filter(|pair| pair.has_any_active_contact());
        let all = crowd.max(touching().count() as u64) + state.joints.len() as u64;
        // Even if all of them were joined.
        if all * u64::from(most) <= MOST {
            return most;
        }
        // The bodies that touch or are joined, as trees: each knows one that is nearer to the root.
        let place = |handle: RigidBodyHandle| handle.into_raw_parts().0 as usize;
        let moves = |handle: &RigidBodyHandle| {
            state.bodies.get(*handle).is_some_and(|body| body.is_dynamic() && !body.is_sleeping())
        };
        let size = state.bodies.iter().map(|(handle, _)| place(handle) + 1).max().unwrap_or(0);
        let mut next: Vec<usize> = (0..size).collect();
        let parent = |solid| state.colliders.get(solid).and_then(|solid| solid.parent());
        let ends: Vec<_> = touching()
            .map(|pair| [parent(pair.collider1), parent(pair.collider2)])
            .chain(state.joints.iter().map(|(_, joint)| [Some(joint.body1()), Some(joint.body2())]))
            .map(|ends| ends.map(|end| end.filter(moves).map(place)))
            .collect();
        for ends in &ends {
            if let [Some(a), Some(b)] = *ends {
                let (a, b) = (root(&mut next, a), root(&mut next, b));
                next[a] = b;
            }
        }
        let mut wishes = vec![0; size];
        for link in state.links.iter().flatten() {
            if let (Some(handle), Some(body)) = (link.rigid.filter(moves), &link.body) {
                let at = root(&mut next, place(handle));
                wishes[at] = extra_iterations(body).max(wishes[at]);
            }
        }
        let mut pairs = [0; 101];
        for end in ends.iter().filter_map(|ends| ends[0].or(ends[1])) {
            pairs[wishes[root(&mut next, end)]] += 1;
        }
        pairs[most as usize] += crowd;
        most_extra(&pairs, most + 1).min(most)
    }
}

#[test]
fn extra_iterations_fit_and_never_go_below_the_least() {
    let pairs = |all: &[(usize, u64)]| {
        let mut pairs = [0; 101];
        all.iter().for_each(|&(wish, count)| pairs[wish] = count);
        pairs
    };
    assert_eq!(most_extra(&pairs(&[(100, 6000)]), 101), 100);
    assert_eq!(most_extra(&pairs(&[(100, 12_000)]), 101), 50);
    // Groups that want less than that keep what they want.
    assert_eq!(most_extra(&pairs(&[(100, 6000), (4, 60_000)]), 101), 60);
    assert_eq!(most_extra(&pairs(&[(100, 1_000_000)]), 101), LEAST);
}
