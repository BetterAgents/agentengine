//! Poses for pictures, which are drawn between two steps.
use crate::animator::Animator;
use crate::library::{Library, Own};
use crate::machine::Machine;
use crate::rig::Shown;
use crate::skeleton::Pose;
use agentengine_core::jobs;
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Keeps the poses of the last two steps. It belongs to the picture and not to the state.
///
/// Call [`update`](Self::update) after each step and [`figures`](Self::figures) for each picture.
#[derive(Default)]
pub struct Poses(BTreeMap<Entity, Kept>);

/// With fewer figures it takes longer to wake other threads than to do the work, and on a busy computer a picture waits
/// for them many milliseconds.
const FEW: usize = 16;

/// [`jobs::map`], but on this thread for a few.
fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    if items.len() < FEW { items.iter().map(work).collect() } else { jobs::map(items, work) }
}

struct Kept {
    machine: Arc<Machine>,
    before: Pose,
    now: Pose,
}

impl Poses {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take over the poses of this step. Many are computed on all threads.
    pub fn update(&mut self, world: &World, library: &Library) {
        let figures: Vec<_> = world
            .all::<Animator>()
            .filter_map(|(entity, animator)| {
                let machine = library.machine(&animator.model, &animator.graph).ok()?;
                Some((entity, animator, machine, Own::of(world, entity)))
            })
            .collect();
        let poses = map(&figures, |(_, animator, machine, own)| machine.pose(animator, own));
        let mut old = std::mem::take(&mut self.0);
        for ((entity, _, machine, ..), now) in figures.into_iter().zip(poses) {
            let before = old.remove(&entity).filter(|kept| kept.now.bones.len() == now.bones.len());
            let before = before.map_or_else(|| now.clone(), |kept| kept.now);
            self.0.insert(entity, Kept { machine, before, now });
        }
    }

    /// The pose of an entity between the last two steps. `weight` is 0 for the earlier and 1 for the last.
    pub fn pose(&self, entity: Entity, weight: f64) -> Option<Pose> {
        self.0.get(&entity).map(|kept| kept.between(weight))
    }

    /// What to draw for one entity.
    pub fn figure(&self, entity: Entity, weight: f64) -> Option<Shown> {
        self.0.get(&entity).map(|kept| kept.machine.rig.show(&kept.between(weight)))
    }

    /// What to draw for all of them, in the order of the entities.
    pub fn figures(&self, weight: f64) -> Vec<(Entity, Shown)> {
        let list: Vec<_> = self.0.iter().collect();
        map(&list, |(entity, kept)| (**entity, kept.machine.rig.show(&kept.between(weight))))
    }
}

impl Kept {
    fn between(&self, weight: f64) -> Pose {
        let mut pose = self.before.clone();
        pose.blend(&self.now, weight as f32);
        pose
    }
}

#[test]
fn a_few_figures_wake_no_other_thread() {
    let here = std::thread::current().id();
    let few: Vec<usize> = (0..FEW - 1).collect();
    assert!(map(&few, |_| std::thread::current().id()).iter().all(|thread| *thread == here));
    for count in [0, 1, FEW - 1, FEW, 10 * FEW] {
        let items: Vec<usize> = (0..count).collect();
        assert_eq!(map(&items, |i| i * 3), items.iter().map(|i| i * 3).collect::<Vec<_>>());
    }
}
