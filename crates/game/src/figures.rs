//! The models and graphs that animators name, loaded when they are first seen.
use crate::library::Library;
use crate::look::Hidden;
use agentengine_animation::{self as animation, Animator, Attached, Poses, Shown, Skeleton, Spans};
use agentengine_assets::{Kind, Model};
use agentengine_core::table::Problems;
use agentengine_core::{Aabb, Fault, Tick, Vec3};
use agentengine_reflect::closest;
use agentengine_render::skin::Blend;
use agentengine_world::{Entity, World};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

/// Where the graphs of a game are, below `assets`.
pub const FOLDER: &str = "animations";
/// The graph of the engine for a person, `person`: `speed` in metres per second, `grounded`, and it jumps and falls
/// by itself.
const PERSON: &str = include_str!("person.toml");

/// What the step tells a graph that asks for it with `ahead = "told"`, see [`crate::bodies::tell`].
pub const TOLD: [&str; 8] = ["speed", "grounded", "ahead", "side", "turning", "rising", "crouched", "aim"];

pub struct Figures {
    pub library: animation::Library,
    /// The first silent tick after each recording, also for a speaker without keys. Cleared on edits.
    pub(crate) ends: BTreeMap<String, Option<u64>>,
    faces: u64,
    models: BTreeSet<String>,
    graphs: BTreeSet<String>,
    pairs: BTreeSet<(String, String)>,
    /// Those that a picture has asked for.
    heads: RefCell<BTreeMap<String, Option<Aabb>>>,
}

impl Default for Figures {
    fn default() -> Self {
        Self {
            library: animation::Library::with_mannequin(),
            ends: BTreeMap::new(),
            faces: 0,
            models: BTreeSet::from(["mannequin".into()]),
            graphs: BTreeSet::new(),
            pairs: BTreeSet::new(),
            heads: RefCell::default(),
        }
    }
}

/// The host and a guest without physics must map rotations to the same
/// bones. Build their common plan after loading the model and shared clips.
#[cfg(any(feature = "physics", feature = "multiplayer"))]
pub(crate) fn load_doll(library: &Library, figures: &mut animation::Library, model: &str, graph: &str) {
    let Some(asked) = figures.graph(graph) else {
        return;
    };
    if asked.doll.is_none() && !asked.states.values().any(|state| state.limp.is_some()) {
        return;
    }
    let Some(mesh) = library.model(model) else {
        return;
    };
    match figures.make_doll_plan(model, graph, &mesh) {
        Ok(plan) => {
            figures.add_doll_plan(model, graph, plan);
        }
        Err(fault) => library.fault(fault),
    }
}

impl Figures {
    pub fn prepare(&mut self, world: &World, library: &Library) {
        let mut last = None;
        for (_, animator) in world.all::<Animator>() {
            let pair = (&animator.model, &animator.graph);
            if last == Some(pair) || self.pairs.iter().any(|(model, graph)| (model, graph) == pair) {
                continue;
            }
            last = Some(pair);
            self.load(&animator.model, &animator.graph, library);
            self.pairs.insert((animator.model.clone(), animator.graph.clone()));
        }
        // A saved line can outlive the graph that started it.
        let version = world.version::<animation::Face>();
        if self.faces != version {
            self.faces = version;
            for (_, face) in world.all::<animation::Face>() {
                if let Some(saying) = &face.says {
                    crate::speak::load(library, self, &saying.line);
                }
            }
        }
    }

    /// Around the head of a model as it rests, with hair, horns and jaw. It does not change when somebody lifts an arm.
    pub fn head(&self, model: &str, library: &Library) -> Option<Aabb> {
        if let Some(known) = self.heads.borrow().get(model) {
            return *known;
        }
        let skeleton = &self.library.rig(model)?.skeleton;
        let bone = skeleton.find("head")?;
        let found = with_model(model, library, |file| around_bone(file, skeleton, bone)).flatten();
        self.heads.borrow_mut().insert(model.into(), found);
        found
    }

    fn load(&mut self, model: &str, graph: &str, library: &Library) {
        if !model.is_empty() && self.models.insert(model.into()) {
            match library.find::<Model>(model) {
                Ok((path, file)) => {
                    self.library.add(model, &file);
                    for fault in self.clips(model, &path, library) {
                        library.fault(fault);
                    }
                }
                Err(fault) => library.fault(fault),
            }
        }
        if !graph.is_empty() && self.graphs.insert(graph.into()) {
            let own = library.graphs().map(|all| all.iter().find(|(name, ..)| name == graph).cloned());
            let found = match own {
                Ok(Some((_, path, text))) => Some((format!("assets/{path}"), text)),
                Ok(None) => source(graph).map(|text| (format!("{graph}.toml"), text.to_owned())),
                Err(fault) => return library.fault(fault),
            };
            match found {
                Some((path, text)) => self.read_graph(graph, &path, &text, library),
                None => library.fault(
                    Fault::new("there is no such graph")
                        .at(format!("assets/{FOLDER}/{graph}.toml"), 0)
                        .fix("write it, use `person`, or leave `graph` out to play the clips by their names"),
                ),
            }
        }
        if self.library.rig(model).is_some() && (graph.is_empty() || self.library.graph(graph).is_some()) {
            #[cfg(any(feature = "physics", feature = "multiplayer"))]
            load_doll(library, &mut self.library, model, graph);
            if !graph.is_empty()
                && let Err(faults) = self.library.check(model, graph)
            {
                faults.into_iter().for_each(|fault| library.fault(fault));
            }
        }
    }

    fn read_graph(&mut self, graph: &str, path: &str, text: &str, library: &Library) {
        if let Err(faults) = self.library.add_graph(graph, path, text) {
            faults.into_iter().for_each(|fault| library.fault(fault));
        }
        for fault in self.shared(graph, path, text, library) {
            library.fault(fault);
        }
        self.told(graph, path, text, library);
        if self.library.graph(graph).is_some() {
            crate::matching::load(library, &mut self.library, graph);
        }
    }

    /// Validate even graphs first requested by code, then check the model pairs in the candidate scenes.
    #[cfg(feature = "mods")]
    pub(crate) fn check_layers(base: &crate::base::Base) {
        let library = &base.library;
        let mut figures = Self::default();
        match library.texts(FOLDER) {
            Ok(graphs) => {
                for (name, path, text) in graphs {
                    figures.graphs.insert(name.clone());
                    figures.read_graph(&name, &format!("assets/{path}"), &text, library);
                }
            }
            Err(fault) => return library.fault(fault),
        }
        let scenes = base.scenes.scenes().map(|name| format!("scenes/{name}.toml"));
        let prefabs = base.scenes.prefabs().map(|name| format!("prefabs/{name}.toml"));
        for path in scenes.chain(prefabs) {
            // Base::check already reports malformed templates.
            let _ = base.scenes.visit_components(&base.types, &path, |component| {
                if let Some(a) = component.get::<Animator>()
                    && !a.graph.is_empty()
                    && figures.pairs.insert((a.model.clone(), a.graph.clone()))
                {
                    figures.load(&a.model, &a.graph, library);
                }
            });
        }
    }

    /// The files that a graph names in `clips_from`. Each is read once, whoever plays its clips.
    pub(crate) fn shared(&mut self, graph: &str, path: &str, text: &str, library: &Library) -> Vec<Fault> {
        let files = self.library.graph(graph).map(|graph| graph.clips_from.0.clone()).unwrap_or_default();
        let mut problems = Problems::default();
        for file in files.iter().filter(|file| !self.library.has_clips(file)).collect::<BTreeSet<_>>() {
            if file == "mannequin" {
                self.library.share_clips(file, animation::mannequin());
                continue;
            }
            match library.find::<Model>(file) {
                Ok((_, model)) => drop(self.library.share_clips(file, &model)),
                Err(fault) => problems.at("clips_from", format!("`{file}`: {}", fault.cause), fault.fix),
            }
        }
        problems.faults(path, text)
    }

    /// A name with `"told"` that nobody tells would stay 0 for ever.
    fn told(&self, graph: &str, path: &str, text: &str, library: &Library) {
        let mut problems = Problems::default();
        for name in self.library.graph(graph).into_iter().flat_map(animation::Graph::told) {
            if !TOLD.contains(&name) {
                let advice = closest(name, TOLD.into_iter());
                let end = if advice.is_empty() { "" } else { "; " };
                let fix = format!("{advice}{end}the step tells {}", TOLD.map(|name| format!("`{name}`")).join(", "));
                problems.at(format!("parameters.{name}"), format!("nobody tells `{name}`"), fix);
            }
        }
        problems.faults(path, text).into_iter().for_each(|fault| library.fault(fault));
    }

    /// `hero@run.glb` beside `hero.glb` has nothing but a movement for it.
    pub(crate) fn clips(&mut self, model: &str, path: &str, library: &Library) -> Vec<Fault> {
        let mut faults = Vec::new();
        let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
        for file in library.list(Kind::Model, &format!("{stem}@")) {
            let name = file[stem.len() + 1..].to_owned();
            let added = library.find::<Model>(&file).and_then(|(_, from)| self.library.add_clips(model, &name, &from));
            if let Err(fault) = added {
                faults.push(if fault.file.is_empty() { fault.at(format!("assets/{file}"), 0) } else { fault });
            }
        }
        faults
    }
}

/// Around all that this bone moves more than any other, or one that hangs on it.
fn around_bone(model: &Model, skeleton: &Skeleton, bone: usize) -> Option<Aabb> {
    let rest = skeleton.rest.places(skeleton);
    let ours = |joint: agentengine_assets::Joint| {
        let node = joint.node as usize;
        skeleton.is_below(node, bone).then(|| rest[node] * joint.inverse_bind)
    };
    let joints: Vec<_> = model.joints().into_iter().map(ours).collect();
    let mut found: Option<Aabb> = None;
    for (i, node) in model.nodes.iter().enumerate().filter(|(_, node)| node.visible) {
        let (skin, whole) = model.joints_of(i as u32);
        for surface in node.mesh.iter().flat_map(|mesh| &model.meshes[*mesh as usize].surfaces) {
            let bends = if skin.is_some() { model.influences(surface) } else { Vec::new() };
            for (k, point) in model.points(surface).into_iter().enumerate() {
                let most = bends.get(k).and_then(|(own, weights)| {
                    let (_, one) =
                        weights.iter().zip(own).max_by(|a, b| a.0.total_cmp(b.0)).filter(|(w, _)| **w > 0.)?;
                    Some(skin? + u32::from(*one))
                });
                let Some(place) = joints[most.unwrap_or(whole) as usize] else { continue };
                let at = Aabb::new(place * point, Vec3::ZERO);
                found = Some(found.map_or(at, |found| found.merge(at)));
            }
        }
    }
    found
}

/// The file of a graph of the engine.
pub fn source(name: &str) -> Option<&'static str> {
    (name == "person").then_some(PERSON)
}

/// The ways of bending that the graphs of the game ask for, and whether for eight joints, as the extra ones for a twist
/// need. Every figure that comes in play has one of these graphs, whoever brings it. Linear with four joints is always
/// ready. A graph with a mistake shows no figure, and a model can have fewer joints than its graph allows.
pub fn skins(library: &Library) -> BTreeSet<(Blend, bool)> {
    let graphs = library.graphs().unwrap_or_default();
    let mut found = BTreeSet::new();
    for (_, path, text) in &*graphs {
        let Ok(graph) = animation::Graph::parse(path, text) else { continue };
        let blend = if graph.figure.skin == animation::twist::Skin::Linear { Blend::Linear } else { Blend::Dual };
        found.extend([(blend, false), (blend, graph.figure.joints == 8 || graph.figure.twist)]);
    }
    found.remove(&(Blend::Linear, false));
    found
}

/// Whether something of this module has to happen in a step.
pub fn moves(world: &World) -> bool {
    world.first::<Animator>().is_some() || world.first::<Attached>().is_some()
}

impl<C> crate::Step<'_, C> {
    /// The same order whether the game asks during its step or the session finishes it afterwards.
    pub(crate) fn animate_figures(&mut self, world: &mut World) {
        self.base.library.prepare(world);
        #[cfg(feature = "physics")]
        crate::bodies::tell(world, &self.base.library.figures());
        #[cfg(feature = "physics")]
        crate::bodies::traverse(world);
        let wishes = self.match_motions(world);
        self.animate_speech(world);
        let _ready = animate(world, &self.base.library, self.tick, &wishes);
        #[cfg(feature = "physics")]
        self.animate_dolls(world, _ready);
    }
}

/// Let one tick pass and return the figures that crossed a handover time.
pub fn animate(
    world: &mut World,
    library: &Library,
    tick: Tick,
    wishes: &BTreeMap<Entity, (animation::Wish, Entity)>,
) -> Vec<Entity> {
    let ready = library.figures().animate_collect(world, Tick::DT, tick.0, wishes);
    // An arrow is only there while the hand holds it.
    for thing in world.having::<&Spans>() {
        let Some(own) = world.get::<Spans>(thing).filter(|own| own.rest.is_none()) else { continue };
        match (own.is_on(world, thing), world.has::<Hidden>(thing)) {
            (true, true) => drop(world.remove::<Hidden>(thing)),
            (false, false) => drop(world.insert(thing, Hidden)),
            _ => {}
        }
    }
    ready
}

/// What to draw: between the last two ticks, or exactly the last one.
pub fn shown(world: &World, library: &Library, poses: &Poses, weight: f64, tick: Tick) -> Vec<(Entity, Shown)> {
    if world.first::<Animator>().is_none() {
        return Vec::new();
    }
    let kept = if weight < 1. { poses.figures(weight) } else { Vec::new() };
    if !kept.is_empty() {
        return kept.into_iter().filter(|(entity, _)| world.has::<Animator>(*entity)).collect();
    }
    Poses::current_at(world, &library.figures(), tick.0)
}

#[test]
#[cfg(not(feature = "packaged"))]
fn a_graph_file_supplies_the_figure_and_the_time_of_a_handover() {
    let folder = tempfile::tempdir().unwrap();
    let files = folder.path().join("assets/animations");
    std::fs::create_dir_all(&files).unwrap();
    let text = "[states.drop]\nclip = 'fall'\nlimp = 0.35\n[doll]\nmass = 55\n[figure]\njoints = 8";
    std::fs::write(files.join("person.toml"), text).unwrap();
    let library = Library::new(folder.path().to_owned());
    let mut world = World::new();
    let figure = world.spawn("figure");
    world.insert(figure, Animator::with_graph("mannequin", "person"));
    let figures = library.figures_of(&world);
    let graph = figures.graph("person").unwrap();
    assert_eq!(graph.figure.joints, 8);
    assert_eq!(graph.doll.as_ref().unwrap().mass, 55.);
    assert_eq!(figures.movement(world.get(figure).unwrap(), "drop").unwrap().limp, Some(0.35));
}

#[test]
fn exact_pictures_see_changes_since_the_last_kept_pose() {
    let library = Library::new(Default::default());
    let mut world = World::new();
    let hero = world.spawn("hero");
    world.insert(hero, Animator::playing("mannequin", "run"));
    let mut poses = Poses::new();
    for _ in 0..2 {
        animation::animate(&mut world, &library.figures(), 0.1);
        poses.update(&world, &library.figures());
    }
    animation::animate(&mut world, &library.figures(), 0.1);
    let now = library.figures().show(&world, hero).unwrap();
    assert_ne!(poses.figure(hero, 1.).unwrap(), now);
    assert_eq!(shown(&world, &library, &poses, 0.5, Tick(3)), poses.figures(0.5));
    assert_eq!(shown(&world, &library, &Poses::new(), 0.5, Tick(3)), [(hero, now.clone())]);
    assert_eq!(shown(&world, &library, &poses, 1., Tick(3)), [(hero, now)]);
}

/// Do something with the model of a figure, such as its mesh.
pub fn with_model<T>(name: &str, library: &Library, act: impl FnOnce(&Model) -> T) -> Option<T> {
    if name == "mannequin" {
        return Some(act(animation::mannequin()));
    }
    library.find::<Model>(name).ok().map(|(_, model)| act(&model))
}
