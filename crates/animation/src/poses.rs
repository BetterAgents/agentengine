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
/// A clone is cheap until one of them is updated.
#[derive(Clone, Default)]
pub struct Poses(Arc<BTreeMap<Entity, Kept>>);

/// With the mannequin, waking a busy pool can cost more than posing even 256 figures.
const FEW: usize = 256;

/// [`jobs::map`], but on this thread for a few.
fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    if items.len() <= FEW { items.iter().map(work).collect() } else { jobs::map(items, work) }
}

#[derive(Clone)]
struct Kept {
    machine: Arc<Machine>,
    before: Pose,
    now: Pose,
}

type Figure<'a> = (Entity, &'a Animator, Arc<Machine>, Own<'a>);

fn prepare<'a>(world: &'a World, library: &'a Library, tick: u64) -> Vec<Figure<'a>> {
    let mut figures: Vec<Figure> = Vec::new();
    for (entity, animator) in world.all::<Animator>() {
        // Neighbours often use the same graph. Resolve it before the jobs so they never
        // contend for the library's lock.
        let machine = match figures.last() {
            Some((_, last, machine, _)) if last.model == animator.model && last.graph == animator.graph => {
                machine.clone()
            }
            _ => match library.machine(&animator.model, &animator.graph) {
                Ok(machine) => machine,
                Err(_) => continue,
            },
        };
        figures.push((entity, animator, machine, Own::of(world, entity, library, tick)));
    }
    figures
}

impl Poses {
    pub fn new() -> Self {
        Self::default()
    }

    /// What to draw at this step, without keeping a second copy for interpolation.
    pub fn current(world: &World, library: &Library) -> Vec<(Entity, Shown)> {
        Self::current_at(world, library, 0)
    }

    /// As [`current`](Self::current), with the tick of the picture.
    pub fn current_at(world: &World, library: &Library, tick: u64) -> Vec<(Entity, Shown)> {
        map(&prepare(world, library, tick), |(entity, animator, machine, own)| {
            (*entity, machine.rig.show(&machine.pose(animator, own)))
        })
    }

    /// Take over the poses of this step. Many are computed on all threads.
    pub fn update(&mut self, world: &World, library: &Library) {
        self.update_at(world, library, 0);
    }

    /// As [`update`](Self::update), with the tick of the picture.
    pub fn update_at(&mut self, world: &World, library: &Library, tick: u64) {
        let figures = prepare(world, library, tick);
        let poses = map(&figures, |(_, animator, machine, own)| machine.pose(animator, own));
        let mut old = Arc::unwrap_or_clone(std::mem::take(&mut self.0));
        let mut next = BTreeMap::new();
        for ((entity, _, machine, ..), now) in figures.into_iter().zip(poses) {
            let before = old.remove(&entity).filter(|kept| {
                let (from, to) = (&kept.machine.rig, &machine.rig);
                // A replacement with the same number of bones can have a different
                // order of joints or put a smile where the previous blink was.
                Arc::ptr_eq(from, to) || (from.skeleton == to.skeleton && from.morphs == to.morphs)
            });
            let before = before.map_or_else(|| now.clone(), |kept| kept.now);
            next.insert(entity, Kept { machine, before, now });
        }
        self.0 = Arc::new(next);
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
    let few: Vec<usize> = (0..FEW).collect();
    assert!(map(&few, |_| std::thread::current().id()).iter().all(|thread| *thread == here));
    for count in [0, 1, FEW - 1, FEW, FEW + 1, 10 * FEW] {
        let items: Vec<usize> = (0..count).collect();
        assert_eq!(map(&items, |i| i * 3), items.iter().map(|i| i * 3).collect::<Vec<_>>());
    }
}
