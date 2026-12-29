//! The models and graphs that animators name, and the systems that use them.
use crate::animator::Animator;
use crate::body::Build;
use crate::feet::Feet;
use crate::graph::Graph;
use crate::machine::Machine;
use crate::pose_order::Above;
use crate::rig::{Facts, Rig, Shown};
use crate::skeleton::{Pose, Skeleton, plain};
use crate::space;
use crate::space::By;
use crate::{DollPlan, Motions, Mouth, Wish, retarget};
use agentengine_assets::Model;
use agentengine_core::table::Problems;
use agentengine_core::{Fault, Quat, Result, Transform3D, Vec3};
use agentengine_reflect::closest;
use agentengine_world::{Entity, Transform, World};
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

/// Models and graphs by name. It is no part of the state: the program fills it while loading, and again when
/// a file changes.
#[derive(Debug, Default)]
pub struct Library {
    rigs: BTreeMap<String, Arc<Rig>>,
    graphs: BTreeMap<String, Source>,
    /// Files with clips for everybody, by the name that a graph gives in `clips_from`.
    shared: BTreeMap<String, Shared>,
    /// Sets shared by the states that name them.
    pub(crate) motions: BTreeMap<String, Arc<Motions>>,
    /// One plan per model and graph, one mouth per recording.
    pub(crate) dolls: BTreeMap<String, BTreeMap<String, DollPlan>>,
    pub(crate) mouths: BTreeMap<String, Mouth>,
    /// Graphs that are ready for a model.
    machines: Mutex<BTreeMap<(String, String), Arc<Machine>>>,
}

/// What is known about a state or a clip of a figure, from [`Library::movement`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Movement {
    /// The layer of the graph that shows it, such as `arms`, or empty for the whole body.
    pub layer: String,
    /// It ends by itself.
    pub once: bool,
    /// Whoever does it lies there afterwards, until [`Animator::stand_up`].
    pub stays: bool,
    /// Seconds at which the limbs take over, if the graph asks for it.
    pub limp: Option<f64>,
    /// What comes after it, or empty if the graph does not say that.
    pub then: String,
    /// In seconds, once from its start to its end.
    pub length: f64,
    /// When in its clip something can happen, such as `hit`: from and to in seconds.
    pub windows: BTreeMap<String, [f64; 2]>,
    /// When in its clip the graph or the model tells something, such as `footstep`, in seconds.
    pub events: BTreeMap<String, Vec<f64>>,
}

/// A file with clips, and what came of them for the skeletons that use them.
#[derive(Debug)]
struct Shared {
    rig: Rig,
    fitted: Mutex<Vec<Fitted>>,
}

#[derive(Clone, Debug)]
struct Fitted {
    skeleton: Arc<Skeleton>,
    /// Has the clips and what is known about them for this skeleton.
    rig: Arc<Rig>,
    /// They have keys of their own, since the bones of the file rest in other directions.
    remade: bool,
}

#[derive(Debug)]
struct Source {
    path: String,
    text: String,
    graph: Arc<Graph>,
}

impl Library {
    pub fn new() -> Self {
        Self::default()
    }

    /// With the figure that comes with the engine, under the name `mannequin`.
    pub fn with_mannequin() -> Self {
        let mut library = Self::new();
        library.add("mannequin", crate::mannequin());
        library
    }

    /// Add a model under a name, usually its asset path. An earlier one with this name is replaced.
    pub fn add(&mut self, name: &str, model: &Model) -> &mut Self {
        if self.rigs.insert(name.into(), Arc::new(Rig::of(model))).is_some() {
            self.dolls.remove(name);
        }
        self.forget();
        self
    }

    /// Give a model the clips of another one, such as a file with nothing but a movement. Bones belong together
    /// by their names, and other proportions are allowed. `file` names clips that have no good name of
    /// their own: `run.glb` becomes `run`. Returns the names of the new clips.
    pub fn add_clips(&mut self, model: &str, file: &str, from: &Model) -> Result<Vec<String>> {
        let Some(rig) = self.rigs.get(model) else { return Err(self.no_model(model)) };
        let mut rig = Rig::clone(rig);
        let source = Rig::of(from);
        let clips = retarget::clips(&source, &rig).map_err(|fault| fault.at(file, 0))?;
        let mut names = Vec::new();
        let several = clips.len() > 1;
        for (i, mut clip) in clips.into_iter().enumerate() {
            clip.name = good_name(&clip.name, file, several.then_some(i + 1));
            names.push(clip.name.clone());
            rig.add_clip(clip);
        }
        self.rigs.insert(model.into(), Arc::new(rig));
        self.dolls.remove(model);
        self.forget();
        Ok(names)
    }

    /// Add a file with clips for all models. Those whose graph names it in `clips_from` play them: the bones belong
    /// together by their names, and all figures with the same bones share one copy of the keys.
    /// An earlier file with this name is replaced.
    pub fn share_clips(&mut self, file: &str, from: &Model) -> &mut Self {
        let mut rig = Rig::of(from);
        let several = rig.clips.len() > 1;
        for (i, clip) in rig.clips.iter_mut().enumerate() {
            let name = good_name(&clip.name, file, several.then_some(i + 1));
            if name != clip.name {
                Arc::make_mut(clip).name = name;
            }
        }
        self.shared.insert(file.into(), Shared { rig, fitted: Mutex::default() });
        for plans in self.dolls.values_mut() {
            plans.retain(|name, _| {
                self.graphs.get(name).is_none_or(|source| !source.graph.clips_from.0.iter().any(|path| path == file))
            });
        }
        self.forget();
        self
    }

    /// Whether [`share_clips`](Self::share_clips) has added this file.
    pub fn has_clips(&self, file: &str) -> bool {
        self.shared.contains_key(file)
    }

    /// The skeleton of a model with its own clips and those that a graph takes from files. A clip of the model itself
    /// is not replaced by one of a file with the same name.
    pub(crate) fn rig_for(&self, model: &str, graph: &Graph, problems: &mut Problems) -> Result<Arc<Rig>> {
        let rig = self.rigs.get(model).ok_or_else(|| self.no_model(model))?;
        if graph.clips_from.0.is_empty() {
            return Ok(rig.clone());
        }
        let mut whole = Rig::clone(rig);
        for file in &graph.clips_from.0 {
            let Some(shared) = self.shared.get(file) else {
                let fix = closest(file, self.shared.keys().map(String::as_str));
                let fix = if fix.is_empty() { "add it with `Library::share_clips`".into() } else { fix };
                problems.at("clips_from", format!("there are no clips of a file `{file}`"), fix);
                continue;
            };
            let fitted = match shared.fit(rig) {
                Ok(fitted) => fitted,
                Err(fault) => {
                    problems.at("clips_from", format!("`{file}` does not fit `{model}`: {}", fault.cause), fault.fix);
                    continue;
                }
            };
            let lost = retarget::missing(&shared.rig, &rig.skeleton);
            if let Some(first) = lost.first() {
                let bones = lost.iter().take(6).map(|bone| format!("`{bone}`")).collect::<Vec<_>>().join(", ");
                let more = if lost.len() > 6 { format!(" and {} more", lost.len() - 6) } else { String::new() };
                let cause = format!("`{file}` moves {bones}{more}, and `{model}` has no bone for that");
                let advice = rig.skeleton.advice(first);
                let fix = "give the bones of the model the names of the file, or use clips that were made for it";
                problems.at(
                    "clips_from",
                    cause,
                    if advice.is_empty() { fix.into() } else { format!("{advice} {fix}") },
                );
            }
            for (clip, facts) in fitted.clips.iter().zip(&fitted.facts) {
                if whole.find_clip(&clip.name).is_none() {
                    whole.put(clip.clone(), *facts);
                }
            }
        }
        Ok(Arc::new(whole))
    }

    /// The bytes that the keys of all clips take, each counted once, however many models play them.
    pub fn clip_memory(&self) -> usize {
        let machines = self.machines.lock().unwrap_or_else(PoisonError::into_inner);
        let mut known = BTreeMap::new();
        let mut count = |rig: &Rig| known.extend(rig.clips.iter().map(|clip| clip.memory()));
        self.rigs.values().for_each(|rig| count(rig));
        self.shared.values().for_each(|shared| count(&shared.rig));
        machines.values().for_each(|machine| count(&machine.rig));
        known.values().sum()
    }

    /// Read a graph and add it under a name. `path` is only for the faults. After a fault an earlier graph
    /// with this name stays.
    pub fn add_graph(&mut self, name: &str, path: &str, text: &str) -> Result<&mut Self, Vec<Fault>> {
        let graph = Graph::parse(path, text)?;
        let source = Source { path: path.into(), text: text.into(), graph: Arc::new(graph) };
        if self.graphs.insert(name.into(), source).is_some() {
            for plans in self.dolls.values_mut() {
                plans.remove(name);
            }
        }
        self.forget();
        Ok(self)
    }

    pub(crate) fn forget(&mut self) {
        self.machines.get_mut().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// Whether a graph fits a model: every clip and bone that it names is there. Good for a test, since an
    /// animator only leaves out what is missing.
    pub fn check(&self, model: &str, graph: &str) -> Result<(), Vec<Fault>> {
        let source = self.graphs.get(graph).ok_or_else(|| vec![self.no_graph(graph)])?;
        let mut problems = Problems::default();
        let rig = self.rig_for(model, &source.graph, &mut problems).map_err(|fault| vec![fault])?;
        source.graph.check_rig(&rig, &mut problems);
        Machine::new(self, rig, source.graph.clone(), &mut problems);
        let faults = problems.faults(&source.path, &source.text);
        if faults.is_empty() { Ok(()) } else { Err(faults) }
    }

    pub fn rig(&self, model: &str) -> Option<&Rig> {
        self.rigs.get(model).map(|rig| &**rig)
    }

    pub fn graph(&self, name: &str) -> Option<&Graph> {
        self.graphs.get(name).map(|source| source.graph.as_ref())
    }

    /// The names of all models.
    pub fn models(&self) -> impl Iterator<Item = &str> {
        self.rigs.keys().map(String::as_str)
    }

    fn no_model(&self, name: &str) -> Fault {
        let advice = closest(name, self.models());
        let fix = if advice.is_empty() { "add it with `Library::add`".into() } else { advice };
        Fault::new(format!("the library has no model `{name}`")).fix(fix)
    }

    fn no_graph(&self, name: &str) -> Fault {
        let advice = closest(name, self.graphs.keys().map(String::as_str));
        let fix = if advice.is_empty() { "add it with `Library::add_graph`".into() } else { advice };
        Fault::new(format!("the library has no graph `{name}`")).fix(fix)
    }

    pub(crate) fn machine(&self, model: &str, graph: &str) -> Result<Arc<Machine>> {
        let mut machines = self.machines.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (model.to_owned(), graph.to_owned());
        if let Some(known) = machines.get(&key) {
            return Ok(known.clone());
        }
        let mut problems = Problems::default();
        let machine = if graph.is_empty() {
            static PLAIN: LazyLock<Arc<Graph>> = LazyLock::new(Arc::default);
            let rig = self.rigs.get(model).ok_or_else(|| self.no_model(model))?;
            Machine::new(self, rig.clone(), PLAIN.clone(), &mut problems)
        } else {
            let source = self.graphs.get(graph).ok_or_else(|| self.no_graph(graph))?;
            let rig = self.rig_for(model, &source.graph, &mut problems)?;
            Machine::new(self, rig, source.graph.clone(), &mut problems)
        };
        Ok(machines.entry(key).or_insert(Arc::new(machine)).clone())
    }

    /// The pose of an entity in this step, with everything that reaches, looks and stands. `None` without an
    /// animator or its model.
    pub fn pose(&self, world: &World, entity: Entity) -> Option<Pose> {
        self.pose_at(world, entity, 0)
    }

    /// The pose for a picture at a particular simulation tick.
    pub fn pose_at(&self, world: &World, entity: Entity, tick: u64) -> Option<Pose> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        Some(machine.pose(animator, &Own::of(world, entity, self, tick)))
    }

    /// The pose to aim the limbs at, before any limb replaces it.
    pub fn body_pose(&self, world: &World, entity: Entity) -> Option<Pose> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        Some(machine.body_pose(animator, &Own::of(world, entity, self, 0)))
    }

    /// Attachments can follow moving limbs. Neither expressions nor correctives affect the state.
    pub(crate) fn physical_pose(&self, world: &World, entity: Entity) -> Option<Pose> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        Some(machine.physical_pose(animator, &Own::of(world, entity, self, 0)))
    }

    /// What the state of a figure leaves of the speed at which it walks: 1 for all of it, 0 while a state with
    /// `walk = 0` is shown, a pause goes on, or the figure is down.
    pub fn walk(&self, animator: &Animator) -> f64 {
        if animator.paused > 0 || animator.down {
            return 0.0;
        }
        let Ok(machine) = self.machine(&animator.model, &animator.graph) else { return 1.0 };
        let layers = animator.layers.values().map(|track| &track.state);
        let states = std::iter::once(&animator.state).chain(layers).filter_map(|name| machine.find(name));
        states.map(|state| machine.states[state].walk).fold(1.0, f64::min)
    }

    /// What a figure can do: the state or the clip with this name. `None` if it has neither, so that a game can choose
    /// another one.
    pub fn movement(&self, animator: &Animator, name: &str) -> Option<Movement> {
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let state = &machine.states[machine.find(name)?];
        let speed = state.speed.max(1e-3);
        // In a mixture of several clips the first one speaks for all.
        let clip = state.clips.first().map(|(clip, _)| &machine.clips[*clip]);
        let mut all = Movement {
            layer: state.layer.clone(),
            once: state.once,
            stays: state.stays,
            limp: state.limp,
            then: state.then.clone().unwrap_or_default(),
            length: clip.map_or(0.0, |clip| clip.length / speed),
            ..Movement::default()
        };
        for (window, from, to) in clip.iter().flat_map(|clip| &clip.windows) {
            all.windows.insert(window.clone(), [from, to].map(|time| f64::from(*time) / speed));
        }
        for event in clip.iter().flat_map(|clip| &clip.events) {
            all.events.entry(event.name.clone()).or_default().push(f64::from(event.time) / speed);
        }
        Some(all)
    }

    /// Where a bone is in the world.
    pub fn bone(&self, world: &World, entity: Entity, bone: &str) -> Option<Transform3D> {
        let rig = self.rig(&world.get::<Animator>(entity)?.model)?;
        let bone = rig.skeleton.find(bone)?;
        Some(world.global(entity) * self.physical_pose(world, entity)?.place(&rig.skeleton, bone))
    }

    /// What to draw for an entity in this step. Use [`crate::Poses`] for pictures between two steps.
    pub fn show(&self, world: &World, entity: Entity) -> Option<Shown> {
        self.show_at(world, entity, 0)
    }

    /// What to draw at a particular simulation tick, without keeping poses for interpolation.
    pub fn show_at(&self, world: &World, entity: Entity, tick: u64) -> Option<Shown> {
        let animator = world.get::<Animator>(entity)?;
        let machine = self.machine(&animator.model, &animator.graph).ok()?;
        let pose = machine.pose(animator, &Own::of(world, entity, self, tick));
        Some(machine.rig.show(&pose))
    }
}

impl Shared {
    /// The clips for the skeleton of a model. Models with the same bones get the same keys.
    fn fit(&self, to: &Rig) -> Result<Arc<Rig>> {
        let mut fitted = self.fitted.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = fitted.iter().find(|f| Arc::ptr_eq(&f.skeleton, &to.skeleton) || f.skeleton == to.skeleton)
        {
            return Ok(known.rig.clone());
        }
        let sources = std::iter::once(&self.rig).chain(fitted.iter().filter(|f| f.remade).map(|f| &*f.rig));
        let seated = sources.into_iter().find_map(|source| Some((source, retarget::seat(source, &to.skeleton)?)));
        let mut rig = Rig { clips: Vec::new(), facts: Vec::new(), ..to.clone() };
        let remade = seated.is_none();
        if let Some((source, seat)) = seated {
            let seat = Arc::new(seat);
            for (clip, facts) in source.clips.iter().zip(&source.facts) {
                let clip = clip.seated(&seat);
                // Where nothing is longer or shorter, everything known about the clip holds here too.
                let facts = if seat.rests.is_empty() {
                    Facts { carrier: facts.carrier.and_then(|bone| seat.bones[bone]), ..*facts }
                } else {
                    rig.learn(&clip)
                };
                rig.put(Arc::new(clip), facts);
            }
        } else {
            retarget::clips(&self.rig, to)?.into_iter().for_each(|clip| rig.add_clip(clip));
        }
        let rig = Arc::new(rig);
        fitted.push(Fitted { skeleton: to.skeleton.clone(), rig: rig.clone(), remade });
        Ok(rig)
    }
}

/// The name of a clip, or for one that a tool has named the file: `run.glb` becomes `run`, or `run-2` if there are
/// several.
fn good_name(name: &str, file: &str, number: Option<usize>) -> String {
    let own = plain(name);
    let generic = ["mixamocom", "layer0", "take001", "scene", "action", "armatureaction"].contains(&&*own)
        || own.starts_with("animation")
        || own.is_empty();
    if !generic {
        return name.to_owned();
    }
    let stem = file.rsplit(['/', '\\']).next().unwrap_or(file);
    let stem = stem.split('.').next().unwrap_or(stem);
    number.map_or_else(|| stem.to_owned(), |number| format!("{stem}-{number}"))
}

/// Let `seconds` pass for every [`Animator`]: clips go on, states change, events fire, root motion moves the
/// [`Transform`], and what is [`crate::Attached`] follows its bone. Call it in each step, after the parameters are set.
pub fn animate(world: &mut World, library: &Library, seconds: f64) {
    animate_at(world, library, seconds, 0)
}

/// As [`animate`], with the simulation tick for decisions staggered between figures.
pub fn animate_at(world: &mut World, library: &Library, seconds: f64, tick: u64) {
    animate_with(world, library, seconds, tick, &BTreeMap::new());
}

/// As [`animate_at`], with local wishes for matching states. A figure without a wish uses its graph parameters.
pub fn animate_with(world: &mut World, library: &Library, seconds: f64, tick: u64, wishes: &BTreeMap<Entity, Wish>) {
    crate::attach::hold(world, library);
    // Figures of one kind usually stand side by side.
    let mut last: Option<(String, String, Arc<Machine>)> = None;
    world.each::<(&mut Animator, Option<&mut Transform>, Option<&Build>)>(|entity, (animator, transform, build)| {
        let known = last.as_ref().filter(|(model, graph, _)| *model == animator.model && *graph == animator.graph);
        let machine = match known {
            Some((.., machine)) => machine.clone(),
            None => match library.machine(&animator.model, &animator.graph) {
                Ok(machine) => {
                    last = Some((animator.model.clone(), animator.graph.clone(), machine.clone()));
                    machine
                }
                Err(fault) => {
                    animator.fired.clear();
                    animator.moved = Vec3::ZERO;
                    animator.problem = fault.to_string();
                    return;
                }
            },
        };
        let size = build.map_or(1.0, Build::stride);
        let mut travel = animator.step(&machine, seconds, size, entity, tick, wishes.get(&entity));
        travel.distance = if size == 1.0 { travel.distance } else { travel.distance.by(size as f32) };
        if let Some(transform) = transform.filter(|_| travel.distance != Vec3::ZERO || travel.turn != 0.0) {
            transform.position += space::turn(transform.rotation, space::times(travel.distance, transform.scale));
            let turn = Quat::from_axis_angle(Vec3::UP, travel.turn.into());
            transform.rotation = space::unit(transform.rotation * turn);
        }
    });
    crate::attach::follow(world, library);
    crate::attach::span(world, library);
}

/// Change the clip or state of an entity within `fade` seconds: `play(&mut world, player, "run", 0.2)?`.
pub fn play(world: &mut World, entity: Entity, state: &str, fade: f64) -> Result<()> {
    let label = world.label(entity);
    let animator = world
        .get_mut::<Animator>(entity)
        .ok_or_else(|| Fault::new(format!("`{label}` has no animator")).fix("insert `Animator::new(model)` first"))?;
    animator.play(state, fade);
    Ok(())
}

/// The events of the last step with the entities they happened to.
pub fn events(world: &World) -> impl Iterator<Item = (Entity, &str)> {
    world.all::<Animator>().flat_map(|(entity, animator)| animator.fired.iter().map(move |event| (entity, &**event)))
}

/// What a figure has beside its animator.
pub(crate) struct Own<'a> {
    pub above: Above<'a>,
    pub library: &'a Library,
    pub feet: Option<&'a Feet>,
    pub build: Option<&'a Build>,
    /// Where it is in the world.
    pub place: Transform3D,
}

impl<'a> Own<'a> {
    pub fn of(world: &'a World, entity: Entity, library: &'a Library, tick: u64) -> Self {
        Self {
            above: Above { world, entity, tick },
            library,
            feet: world.get(entity),
            build: world.get(entity),
            place: world.global(entity),
        }
    }
}

#[test]
fn a_set_is_shared_until_replaced_and_a_plan_belongs_to_its_graph() {
    let mut library = Library::with_mannequin();
    let graph = "[states.move]\nmatch = 'walks'";
    library.add_graph("person", "person.toml", graph).unwrap();
    library.add_motions("walks", Motions::default()).add_motions("runs", Motions::default());
    library.add_doll_plan("mannequin", "person", DollPlan::default());
    library.add_mouth("hello", Mouth { keys: vec![(0., 0, 1.)] });
    assert_eq!(library.motion_sets().map(|(name, _)| name).collect::<Vec<_>>(), ["runs", "walks"]);
    let set = |library: &Library| {
        let machine = library.machine("mannequin", "person").unwrap();
        let state = &machine.states[machine.find("move").unwrap()];
        state.matching.as_ref().unwrap().motions.clone().unwrap()
    };
    let old = set(&library);
    assert!(std::ptr::eq(old.as_ref(), library.motions("walks").unwrap()));
    library.add_motions("walks", Motions { feel: 0.5, ..Motions::default() });
    assert_eq!((old.feel, set(&library).feel), (0., 0.5));
    assert!(library.doll_plan("mannequin", "person").is_some());
    library.add_graph("person", "person.toml", "[states.move]\nclip = 'walk'").unwrap();
    assert!(library.doll_plan("mannequin", "person").is_none());
    assert_eq!(library.mouth("hello").unwrap().keys, [(0., 0, 1.)]);
}
