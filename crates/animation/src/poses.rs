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

/// With the mannequin, waking a busy pool can cost more than posing even 256 figures.
const FEW: usize = 256;

/// [`jobs::map`], but on this thread for a few.
fn map<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    if items.len() <= FEW { items.iter().map(work).collect() } else { jobs::map(items, work) }
}

struct Kept {
    machine: Arc<Machine>,
    before: Pose,
    now: Pose,
}

type Figure<'a> = (Entity, &'a Animator, Arc<Machine>, Own<'a>);

fn machines<'a>(world: &'a World, library: &Library, mut visit: impl FnMut(Entity, &'a Animator, &Arc<Machine>)) {
    let mut last: Option<(&Animator, Arc<Machine>)> = None;
    for (entity, animator) in world.all::<Animator>() {
        // Neighbours often use the same graph. Resolve it once before the jobs.
        if let Some((previous, machine)) = &last
            && previous.model == animator.model
            && previous.graph == animator.graph
        {
            visit(entity, animator, machine);
            continue;
        }
        let Ok(machine) = library.machine(&animator.model, &animator.graph) else { continue };
        visit(entity, animator, &machine);
        last = Some((animator, machine));
    }
}

fn prepare<'a>(world: &'a World, library: &'a Library, tick: u64) -> Vec<Figure<'a>> {
    let mut figures = Vec::new();
    machines(world, library, |entity, animator, machine| {
        figures.push((entity, animator, machine.clone(), Own::of(world, entity, library, tick)));
    });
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
        let mut old = std::mem::take(&mut self.0);
        for ((entity, _, machine, ..), now) in figures.into_iter().zip(poses) {
            // Each model and graph has one machine until the library invalidates it.
            let before = old.remove(&entity).filter(|kept| kept.uses(&machine));
            let before = before.map_or_else(|| now.clone(), |kept| kept.now);
            self.0.insert(entity, Kept { machine, before, now });
        }
    }

    /// The pose of an entity between the last two steps. `weight` is 0 for the earlier and 1 for the last.
    pub fn pose(&self, entity: Entity, weight: f64) -> Option<Pose> {
        self.0.get(&entity).map(|kept| kept.between(weight))
    }

    /// A kept pose safe to read with the current skeleton. After a change of model, graph or
    /// library this returns `None` until the next [`update`](Self::update).
    pub fn pose_for(&self, world: &World, library: &Library, entity: Entity, weight: f64) -> Option<Pose> {
        let kept = self.0.get(&entity)?;
        let animator = world.get::<Animator>(entity)?;
        let machine = library.machine(&animator.model, &animator.graph).ok()?;
        kept.uses(&machine).then(|| kept.between(weight))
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

    /// Interpolate only figures that still use the same model and graph. Tuning can change
    /// either between ticks, before the next [`update`](Self::update).
    pub fn figures_at(&self, world: &World, library: &Library, weight: f64, tick: u64) -> Vec<(Entity, Shown)> {
        if weight >= 1. || self.0.is_empty() {
            return Self::current_at(world, library, tick);
        }
        enum Sample<'a> {
            Between(&'a Kept),
            Current(&'a Animator, Arc<Machine>),
        }
        let mut list = Vec::with_capacity(self.0.len());
        machines(world, library, |entity, animator, machine| {
            let sample = match self.0.get(&entity).filter(|kept| kept.uses(machine)) {
                Some(kept) => Sample::Between(kept),
                None => Sample::Current(animator, machine.clone()),
            };
            list.push((entity, sample));
        });
        map(&list, |(entity, sample)| {
            let shown = match sample {
                Sample::Between(kept) => kept.machine.rig.show(&kept.between(weight)),
                Sample::Current(animator, machine) => {
                    let own = Own::of(world, *entity, library, tick);
                    machine.rig.show(&machine.pose(animator, &own))
                }
            };
            (*entity, shown)
        })
    }
}

impl Kept {
    fn uses(&self, machine: &Arc<Machine>) -> bool {
        Arc::ptr_eq(&self.machine, machine)
    }

    fn between(&self, weight: f64) -> Pose {
        let mut pose = self.before.clone();
        pose.blend(&self.now, weight as f32);
        pose
    }
}

#[test]
fn changing_a_model_between_ticks_keeps_its_neighbour_interpolating() {
    let mut library = Library::with_mannequin();
    let mut world = World::new();
    let [one, two] = ["one", "two"].map(|name| world.spawn(name));
    for entity in [one, two] {
        world.with(entity, Animator::playing("mannequin", "run"));
    }
    let mut poses = Poses::new();
    for _ in 0..2 {
        crate::animate(&mut world, &library, 0.1);
        poses.update(&world, &library);
    }
    crate::animate(&mut world, &library, 0.1);
    // Models, graphs and shared clips can all arrive with a new cell.
    library.add("other", crate::mannequin());
    library.add_graph("other", "other.toml", "clips_from = 'acts'").unwrap();
    library.share_clips("acts", crate::mannequin());
    library.add_motions("steps", crate::Motions::default());
    world.get_mut::<Animator>(one).unwrap().model = "other".into();
    let now = library.show_at(&world, one, 3).unwrap();
    let between = poses.figure(two, 0.5).unwrap();
    assert_ne!(now, between);
    assert_eq!(poses.figures_at(&world, &library, 0.5, 3), [(one, now), (two, between)]);

    // Even identical skeletons cannot carry interpolation across the change.
    poses.update(&world, &library);
    let mut fresh = Poses::new();
    fresh.update(&world, &library);
    assert_eq!(poses.figure(one, 0.5), fresh.figure(one, 0.5));
    assert_ne!(poses.figure(two, 0.5), fresh.figure(two, 0.5));

    // An independent library may reuse all the names.
    let mut replacement = Library::with_mannequin();
    replacement.add("other", crate::mannequin());
    assert_eq!(poses.figures_at(&world, &replacement, 0.5, 3), Poses::current_at(&world, &replacement, 3));
    world.get_mut::<Animator>(one).unwrap().graph = "missing".into();
    assert_eq!(poses.figures_at(&world, &library, 0.5, 3), [(two, poses.figure(two, 0.5).unwrap())]);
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
