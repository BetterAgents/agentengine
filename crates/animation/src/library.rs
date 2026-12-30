//! The models and graphs that animators name, and the systems that use them.
use crate::animator::{Animator, Passed};
use crate::body::Build;
use crate::feet::Feet;
use crate::graph::Graph;
use crate::machine::Machine;
use crate::pose_order::Above;
use crate::rig::{Facts, Rig, Shown};
use crate::skeleton::{Pose, plain};
use crate::space;
use crate::space::By;
use crate::{Clip, DollPlan, Motions, Mouth, Wish, retarget};
use agentengine_assets::Model;
use agentengine_core::table::Problems;
use agentengine_core::{Fault, Quat, Result, Transform3D, Vec3};
use agentengine_reflect::closest;
use agentengine_world::{Entity, Transform, World};
use std::collections::{BTreeMap, BTreeSet};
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
    /// Versions of the last complete set of limb components.
    pub(crate) limbs_checked: Mutex<Option<crate::doll::LimbVersions>>,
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

#[derive(Debug)]
struct Fitted {
    rig: Arc<Rig>,
    remade: bool,
    physical: bool,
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
            return Ok(floors(rig.clone(), graph));
        }
        let physical = graph.doll.is_some() || graph.states.values().any(|s| s.limp.is_some());
        if physical {
            // Each file is fitted in full, even when the model later shadows a clip by name.
            // Repeated references to the same file reuse its fitted keys.
            let mut seen = std::collections::BTreeSet::new();
            let shared = graph
                .clips_from
                .0
                .iter()
                .filter(|file| seen.insert(*file))
                .filter_map(|file| self.shared.get(file))
                .flat_map(|source| &source.rig.clips);
            DollPlan::frame_count(rig, rig.clips.iter().chain(shared).map(AsRef::as_ref))?;
        }
        let mut whole = Rig::clone(rig);
        for file in &graph.clips_from.0 {
            let Some(shared) = self.shared.get(file) else {
                let fix = closest(file, self.shared.keys().map(String::as_str));
                let fix = if fix.is_empty() { "add it with `Library::share_clips`".into() } else { fix };
                problems.at("clips_from", format!("there are no clips of a file `{file}`"), fix);
                continue;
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
            let fitted = match shared.fit(rig, physical) {
                Ok(fitted) => fitted,
                Err(_) if !lost.is_empty() => continue,
                Err(fault) => {
                    problems.at("clips_from", format!("`{file}` does not fit `{model}`: {}", fault.cause), fault.fix);
                    continue;
                }
            };
            for (clip, facts) in fitted.clips.iter().zip(&fitted.facts) {
                if whole.find_clip(&clip.name).is_none() {
                    whole.put(clip.clone(), *facts);
                }
            }
        }
        Ok(floors(Arc::new(whole), graph))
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

    /// Inspect the given mesh with its registered model and graph, including the clips fitted for play.
    pub fn review_model(
        &self,
        model: &str,
        graph: &str,
        mesh: &Model,
        pictures: &BTreeMap<String, crate::Picture>,
    ) -> Result<String> {
        let source = self.graphs.get(graph).ok_or_else(|| self.no_graph(graph))?;
        let mut problems = Problems::default();
        let rig = self.rig_for(model, &source.graph, &mut problems)?;
        if rig.joints.as_ref() != mesh.joints() || *rig.skeleton != crate::Skeleton::of(mesh) {
            return Err(Fault::new(format!("the mesh does not match the skeleton registered for `{model}`"))
                .fix(format!("pass the same model as in `Library::add(\"{model}\", ...)`")));
        }
        if let Some(fault) = problems.faults(&source.path, &source.text).into_iter().next() {
            return Err(fault);
        }
        Ok(crate::review::fitted_text(model, mesh, pictures, &rig, Some(&source.graph)))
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
    fn fit(&self, to: &Rig, physical: bool) -> Result<Arc<Rig>> {
        let mut fitted = self.fitted.lock().unwrap_or_else(PoisonError::into_inner);
        // The same skeleton can wear meshes whose morph targets come in a different order.
        let fits = |f: &Fitted| f.physical == physical && (self.rig.morphs.is_empty() || f.rig.morphs == to.morphs);
        let same = |f: &Fitted| Arc::ptr_eq(&f.rig.skeleton, &to.skeleton) || f.rig.skeleton == to.skeleton;
        // Bodies of the same bones share keys, but each lies as high as it is thick.
        if let Some(known) = fitted.iter().find(|f| fits(f) && f.rig.hull == to.hull && same(f)) {
            return Ok(known.rig.clone());
        }
        // A rebake contains only the bones of the model that asked for it. A
        // different set of bones must start from the original, even if a facial
        // track alone would suffice to make the intermediate rig fit.
        // A physical handover must also reconstruct precisely the same pose
        // after loading the models in a different order.
        let remade = fitted
            .iter()
            .filter(|f| f.remade && fits(f) && (same(f) || !physical && f.rig.skeleton.bones == to.skeleton.bones))
            .map(|f| &*f.rig);
        let mut sources = std::iter::once(&self.rig).chain(remade);
        let seated = sources.find_map(|source| Some((source, retarget::seat(source, to)?)));
        let mut rig = Rig { clips: Vec::new(), facts: Vec::new(), ..to.clone() };
        let mut remade = false;
        if let Some((source, seat)) = seated {
            let ground = retarget::Ground::new(&self.rig, to);
            let same = seat.rests.is_empty() && seat.bones.iter().all(Option::is_some);
            let seat = Arc::new(seat);
            for (own, (clip, facts)) in self.rig.clips.iter().zip(source.clips.iter().zip(&source.facts)) {
                let clip = retarget::seated(clip, &seat, source, to);
                let clip = retarget::Ground::seek(ground.as_ref(), own, clip);
                // A discarded track may have carried the entire figure along the ground.
                let facts = if same {
                    Facts { carrier: facts.carrier.and_then(|bone| seat.bones[bone]), ..*facts }
                } else {
                    rig.learn(&clip)
                };
                rig.put(Arc::new(clip), facts);
            }
        } else {
            let clips = retarget::clips(&self.rig, to)?;
            // A child can point another way even when every moving bone fits.
            // In that case the keys still use the original bone and morph order.
            remade = clips.iter().all(|clip| !clip.is_seated());
            clips.into_iter().for_each(|clip| rig.add_clip(clip));
        }
        let rig = Arc::new(rig);
        fitted.push(Fitted { rig: rig.clone(), remade, physical });
        Ok(rig)
    }
}

/// What a graph says about the floor of clips goes before what their names say.
fn floors(mut rig: Arc<Rig>, graph: &Graph) -> Arc<Rig> {
    for (name, rules) in &graph.clips {
        let Some((floor, clip)) = rules.floor.zip(rig.find_clip(name)) else { continue };
        if rig.clips[clip].floor() == Some(!floor) {
            let clip = &mut Arc::make_mut(&mut rig).clips[clip];
            *clip = Arc::new(Clip::clone(clip).with_floor(floor));
        }
    }
    rig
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
    advance(world, library, seconds, tick, |entity| Some((wishes.get(&entity)?, None)), None);
}

/// Figures that follow those of another computer. See [`animate_led`].
#[derive(Clone, Copy)]
pub struct Led<'a> {
    /// Time passes for these alone.
    pub figures: &'a BTreeSet<Entity>,
    /// Whether a figure may take a way of its graph by itself. It gets the figure, the layer, the state in which that is,
    /// and the parameters of the graph on which the way depends.
    pub leaves: &'a dyn Fn(Entity, &str, &str, &[&str]) -> bool,
    /// How each figure is seen to go, for states with recordings. One without a wish uses its graph parameters.
    pub wishes: &'a BTreeMap<Entity, Wish>,
}

/// As [`animate_at`], for figures whose place and states come from another computer. Root motion moves nobody.
pub fn animate_led(world: &mut World, library: &Library, seconds: f64, tick: u64, led: Led<'_>) {
    advance(world, library, seconds, tick, |entity| Some((led.wishes.get(&entity)?, None)), Some(led));
}

/// A wish can come with the body that carries it out. That goes where a recording leads by itself, and here it only turns.
pub(crate) fn advance<'a>(
    world: &mut World,
    library: &Library,
    seconds: f64,
    tick: u64,
    wish: impl Fn(Entity) -> Option<(&'a Wish, Option<Entity>)>,
    led: Option<Led<'_>>,
) -> Vec<Entity> {
    let mut ready = Vec::new();
    // Of bodies above their figure.
    let mut turns = BTreeMap::new();
    crate::attach::hold(world, library);
    // Figures of one kind usually stand side by side.
    let mut last: Option<(String, String, Arc<Machine>)> = None;
    let mut advance = |entity, animator: &mut Animator, build: Option<&Build>| {
        if led.is_some_and(|led| !led.figures.contains(&entity)) {
            return None;
        }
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
                    return None;
                }
            },
        };
        let size = build.map_or(1.0, Build::stride);
        let (wish, body) = wish(entity).unzip();
        let body = body.flatten();
        // Neither a body nor what is seen of a figure says the same twice.
        let time =
            Passed { led, ..Passed::new(animator, seconds, size, entity, tick, wish, body.is_some() || led.is_some()) };
        let (mut travel, limp) = animator.step(&machine, time, None);
        if limp {
            ready.push(entity);
        }
        if let Some(body) = body.filter(|_| crate::matching::leads(&machine, animator)) {
            travel.distance = Vec3::ZERO;
            if body != entity {
                turns
                    .insert(body, crate::clip::Travel { turn: std::mem::take(&mut travel.turn), ..Default::default() });
            }
        }
        Some((travel, size))
    };
    if led.is_none() && (library.dolls.is_empty() || world.first::<crate::Doll>().is_none()) {
        world.each::<(&mut Animator, Option<&mut Transform>, Option<&Build>)>(
            |entity, (animator, transform, build)| {
                if let Some((travel, size)) = advance(entity, animator, build) {
                    travel.apply(transform, size);
                }
            },
        );
    } else {
        // Requesting a mutable transform marks the column changed even for
        // a paused clip. Write only the figures with actual root motion.
        let mut moving = Vec::new();
        world.each::<(&mut Animator, Option<&Build>)>(|entity, (animator, build)| {
            if let Some((travel, size)) = advance(entity, animator, build)
                && led.is_none()
                && (travel.distance != Vec3::ZERO || travel.turn != 0.0)
            {
                moving.push((entity, travel, size));
            }
        });
        for (entity, travel, size) in moving {
            travel.apply(world.get_mut::<Transform>(entity), size);
        }
    }
    for (body, travel) in turns {
        travel.apply(world.get_mut::<Transform>(body), 1.);
    }
    crate::attach::follow(world, library);
    crate::attach::span(world, library);
    ready
}

impl crate::clip::Travel {
    pub(crate) fn apply(self, transform: Option<&mut Transform>, size: f64) {
        if let Some(transform) = transform.filter(|_| self.distance != Vec3::ZERO || self.turn != 0.0) {
            let distance = if size == 1.0 { self.distance } else { self.distance.by(size as f32) };
            transform.position += space::turn(transform.rotation, space::times(distance, transform.scale));
            let turn = Quat::from_axis_angle(Vec3::UP, self.turn.into());
            transform.rotation = space::unit(transform.rotation * turn);
        }
    }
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
fn a_model_report_checks_that_the_mesh_belongs_to_the_registered_rig() {
    let mut lib = Library::default();
    lib.add("prop", &Model::default());
    lib.add_graph("idle", "idle.toml", "[states.idle]\nclip = 'idle'").unwrap();
    let fault = lib.review_model("prop", "idle", crate::mannequin(), &BTreeMap::new()).unwrap_err();
    assert!(fault.to_string().contains("prop"), "{fault}");
}

#[test]
fn shared_clips_are_counted_together_before_the_first_fit() {
    let mut lib = Library::with_mannequin();
    for name in ["one", "two"] {
        let mut rig = Rig::of(crate::mannequin());
        rig.clips.clear();
        rig.facts.clear();
        rig.add_clip(crate::Clip::empty(name, 1900.));
        lib.shared.insert(name.into(), Shared { rig, fitted: Mutex::default() });
    }
    for trigger in ["[doll]", "[states.fall]\nclip = 'idle'\nlimp = 0.1"] {
        let graph = format!("clips_from = ['one', 'two']\n{trigger}");
        lib.add_graph("fall", "fall.toml", &graph).unwrap();
        let error = lib.check("mannequin", "fall").unwrap_err();
        assert!(error.iter().any(|fault| fault.cause.contains("two") && fault.fix.contains("split")), "{error:?}");
        assert!(lib.shared.values().all(|s| s.fitted.lock().unwrap().is_empty()));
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

#[cfg(test)]
mod fitted_faces {
    use super::*;
    use crate::{Clip, Poses};
    use agentengine_assets::{Interpolation, Morph, Node, Path};

    fn head(jaw: Vec3, names: [&str; 2]) -> Model {
        let mut model = Model::default();
        for (name, parent, origin) in [("head", None, Vec3::ZERO), ("jaw", Some(0), jaw)] {
            model.nodes.push(Node {
                name: name.into(),
                parent,
                visible: true,
                id: None,
                mesh: None,
                transform: Transform3D { origin, ..Transform3D::IDENTITY },
            });
        }
        model.morphs.push(Morph {
            mesh: 0,
            names: names.map(String::from).to_vec(),
            weights: vec![0., 0.],
            first: vec![],
        });
        model
    }

    #[test]
    fn a_second_fit_never_replaces_the_first_clips_mapping() {
        let mut rig = Rig::of(&head(Vec3::UP, ["blink", "smile"]));
        let mut talk = Clip::empty("talk", 1.);
        talk.push(vec![0.], 0, Path::Rotation, Interpolation::Step, &[0., 0., 0., 1.], 4);
        talk.push(vec![0.], 0, Path::Weights, Interpolation::Step, &[0.2, 0.7], 2);
        rig.add_clip(talk);
        let source = Shared { rig, fitted: Mutex::default() };
        for length in [1., 2., 1.] {
            let target = Rig::of(&head(Vec3::new(length, 0., 0.), ["smile", "blink"]));
            for physical in [false, true] {
                let made = source.fit(&target, physical).unwrap();
                assert_eq!(made.sample(&made.clips[0], 0.).morphs, [0.7, 0.2]);
            }
        }
    }

    #[test]
    fn earlier_faces_cannot_discard_a_bone_of_the_next_one() {
        let mut face = head(Vec3::UP, ["blink", "smile"]);
        face.nodes.push(Node { name: "brow".into(), ..face.nodes[1].clone() });
        let mut rig = Rig::of(&face);
        let mut talk = Clip::empty("talk", 1.);
        for bone in [1, 2] {
            talk.push(vec![0.], bone, Path::Rotation, Interpolation::Step, &[0., 0., 1., 0.], 4);
        }
        talk.push(vec![0.], 0, Path::Weights, Interpolation::Step, &[0.2, 0.7], 2);
        rig.add_clip(talk);
        let source = Shared { rig, fitted: Mutex::default() };
        for bone in ["jaw", "brow"] {
            let mut model = head(Vec3::UP, ["blink", "smile"]);
            model.nodes[1].name = bone.into();
            model.nodes[1].transform.basis = Quat::from_axis_angle(Vec3::UP, 0.7).into();
            let target = Rig::of(&model);
            for physical in [false, true] {
                let fitted = source.fit(&target, physical).unwrap();
                let direct = retarget::clips(&source.rig, &target).unwrap();
                assert!(fitted.clips[0].moves(1));
                assert_eq!(target.sample(&fitted.clips[0], 0.), target.sample(&direct[0], 0.));
            }
        }
    }

    #[test]
    fn sharing_only_the_mouth_leaves_the_figure_in_place() {
        let mut model = head(Vec3::UP, ["blink", "smile"]);
        model.nodes[0].name = "helper".into();
        model.nodes.truncate(1);
        let mut rig = Rig::of(&model);
        let mut talk = Clip::empty("talk", 1.);
        talk.push(vec![0., 1.], 0, Path::Translation, Interpolation::Linear, &[0., 0., 0., 1., 0., 0.], 3);
        talk.push(vec![0.], 0, Path::Weights, Interpolation::Step, &[0.2, 0.7], 2);
        rig.add_clip(talk);
        assert_eq!(rig.facts[0].travel.distance.x, 1.);
        let source = Shared { rig, fitted: Mutex::default() };
        let target = Rig::of(&head(Vec3::UP, ["smile", "blink"]));
        for physical in [false, true] {
            let fitted = source.fit(&target, physical).unwrap();
            assert_eq!(fitted.facts[0].carrier, None);
            assert_eq!(fitted.facts[0].travel.distance, Vec3::ZERO);
            assert_eq!(fitted.sample(&fitted.clips[0], 0.5).morphs, [0.7, 0.2]);
        }
    }

    #[test]
    fn changing_meshes_drops_an_incompatible_previous_face() {
        let mut library = Library::new();
        for (name, shapes) in [("one", ["smile", "blink"]), ("two", ["blink", "smile"])] {
            library.add(name, &head(Vec3::UP, shapes));
        }
        let graph = "[face.shapes]\nmouthSmileLeft = 'smile'\n[face.moods]\nglad = { mouthSmileLeft = 1 }";
        library.add_graph("happy", "happy.toml", graph).unwrap();
        let mut world = World::new();
        let entity = world.spawn_unnamed();
        world
            .with(entity, Animator::with_graph("one", "happy"))
            .with(entity, crate::Face { mood: "glad".into(), blinks: 0., ..crate::Face::default() });
        let mut poses = Poses::new();
        poses.update(&world, &library);
        assert_eq!(poses.pose(entity, 1.).unwrap().morphs, [1., 0.]);
        world.get_mut::<Animator>(entity).unwrap().model = "two".into();
        poses.update(&world, &library);
        assert_eq!(poses.pose(entity, 0.5).unwrap().morphs, [0., 1.]);
    }
}

#[cfg(test)]
/// Two bones. The walk goes a metre forward in a second, the others turn the upper bone.
fn walker() -> Model {
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let keys = [0., 1., 0., 0., 0., 0., 0., -1., 0., 0., 0., 1., 0., half, 0., half];
    let keys: Vec<u8> = keys.into_iter().flat_map(f32::to_le_bytes).collect();
    let clip = |name: &str, node: u8, path: &str, keys: u8| {
        serde_json::json!({
            "name": name, "samplers": [{"input": 0, "output": keys, "interpolation": "LINEAR"}],
            "channels": [{"sampler": 0, "target": {"node": node, "path": path}}]
        })
    };
    let file = serde_json::json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "root", "children": [1]}, {"name": "chest"}],
        "buffers": [{"uri": "keys.bin", "byteLength": 64}],
        "bufferViews": [
            {"buffer": 0, "byteLength": 8}, {"buffer": 0, "byteOffset": 8, "byteLength": 24},
            {"buffer": 0, "byteOffset": 32, "byteLength": 32}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "type": "SCALAR", "count": 2},
            {"bufferView": 1, "componentType": 5126, "type": "VEC3", "count": 2},
            {"bufferView": 2, "componentType": 5126, "type": "VEC4", "count": 2}
        ],
        "animations": [
            clip("walk", 0, "translation", 1), clip("fall", 1, "rotation", 2), clip("wave", 1, "rotation", 2)
        ]
    });
    agentengine_assets::read_gltf("walker.gltf", file.to_string().as_bytes(), |_| Some(keys.clone())).unwrap().model
}

/// Whoever may leave each state by itself does what it does anyway, only that its clips carry it nowhere.
#[test]
fn a_figure_that_is_led_differs_only_in_its_place_and_in_the_ways_that_it_may_not_take() {
    let graph = "start = 'go'\n[parameters]\ngrounded = true\nblock = false\n[states.go]\nclip = 'walk'\n\
        [states.guard]\nclip = 'fall'\n[clips.walk]\nroot = 'move'\n[layers.arms]\nmask = 'chest'\n\
        [states.wave]\nclip = 'wave'\nlayer = 'arms'\nonce = true\n\
        [[transitions]]\nfrom = 'go'\nto = 'guard'\nwhen = 'block'\n\
        [[transitions]]\nfrom = 'guard'\nto = 'go'\nwhen = 'not block'\n\
        [[transitions]]\nto = 'wave'\nwhen = 'not grounded'";
    let mut library = Library::new();
    library.add("walker", &walker());
    library.add_graph("move", "move.toml", graph).unwrap();
    let mut world = World::new();
    let [free, led, held, other] = ["free", "led", "held", "other"].map(|name| {
        let figure = world.spawn(name);
        world.with(figure, Animator::with_graph("walker", "move")).with(figure, Transform::default());
        figure
    });
    let figures = BTreeSet::from([led, held]);
    let leaves = |figure: Entity, _: &str, _: &str, names: &[&str]| figure == led || names != ["block"];
    let mut whole = world.clone();
    for tick in 0..240 {
        for world in [&mut world, &mut whole] {
            for figure in [free, led, held, other] {
                let animator = world.get_mut::<Animator>(figure).unwrap();
                animator.set("block", (60..120).contains(&tick)).set("grounded", tick != 90);
            }
        }
        animate_at(&mut whole, &library, 1. / 60., tick);
        animate_led(
            &mut world,
            &library,
            1. / 60.,
            tick,
            Led { figures: &figures, leaves: &leaves, wishes: &BTreeMap::new() },
        );
        assert_eq!(world.get::<Animator>(led), whole.get::<Animator>(led), "at {tick}");
        assert_eq!(world.get::<Animator>(held).unwrap().state, "go");
    }
    assert!(world.get::<Animator>(held).unwrap().problem.is_empty());
    assert!(world.get::<Animator>(other).unwrap().playing.is_empty());
    assert!(whole.get::<Transform>(led) != Some(&Transform::default()), "the clip carries nobody");
    assert_eq!(world.get::<Transform>(led), Some(&Transform::default()));
}
