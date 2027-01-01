//! The window follows what was actually presented. An isolated picture starts
//! with the tick before it, even when the camera shutter is closed.
use crate::any::AnyGame;
use crate::library::Library;
use crate::picture::Shot;
use crate::places::Places;
use crate::rig;
use crate::session::Session;
use crate::stage::Stage;
use crate::view::{Eye, Sight};
use crate::{Rig, Water};
use agentengine_animation::{Animator, Poses, Shown};
use agentengine_core::{Result, Tick, Transform3D, Vec2};
use agentengine_render::{MotionSample, MotionVectors, NodeId};
use agentengine_world::{Entity, World};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::Arc;

type Identity = (Entity, Option<Entity>);

fn identity(world: &World, who: u8) -> Option<Identity> {
    let (camera, _) = rig::seen(world, who)?;
    let subject = world.get::<Rig>(camera).and_then(|rig| rig.target).or_else(|| world.parent(camera));
    Some((camera, subject))
}

/// How each figure stood. A node belongs to one entity and one skin, and is never used again.
pub(crate) type Figures = HashMap<NodeId, Shown>;

/// No transforms here. Interpolation and the shutter already have them when
/// needed. A player without a recorder can still take a single picture.
#[derive(Default)]
pub(crate) struct History {
    /// The figures of the last presented picture, if it had vectors.
    figures: Figures,
    /// Those of a picture that is drawn and may be presented.
    pub drawn: Figures,
    /// Of each view before the tick.
    before: Vec<Identity>,
    shown: bool,
    cuts: Vec<Entity>,
}

impl History {
    pub fn remember(&mut self, world: Option<&World>, interpolating: bool) {
        self.before.clear();
        if let Some(world) = world.filter(|_| interpolating) {
            self.before.extend(rig::views(world).iter().filter_map(|who| identity(world, *who)));
        }
    }

    pub fn cut(&mut self, cuts: &[Entity]) {
        if self.shown {
            self.cuts.extend_from_slice(cuts);
        }
    }

    pub fn missed(&mut self) {
        self.shown = false;
        self.figures.clear();
        self.drawn.clear();
        self.cuts.clear();
    }

    pub fn presented(&mut self) {
        self.shown = true;
        self.figures = std::mem::take(&mut self.drawn);
        self.cuts.clear();
    }

    /// How a figure stood in the last presented picture, unless it was put somewhere since then.
    fn figure(&self, world: &World, node: NodeId, entity: Entity) -> Option<&Shown> {
        self.figures.get(&node).filter(|_| !cut(world, &self.cuts, entity))
    }
}

fn cut(world: &World, cuts: &[Entity], entity: Entity) -> bool {
    if cuts.is_empty() {
        return false;
    }
    let mut at = Some(entity);
    while let Some(id) = at {
        if cuts.contains(&id) {
            return true;
        }
        at = world.parent(id);
    }
    false
}

/// Whether the camera or whom it follows was put somewhere.
fn starts(world: &World, cuts: &[Entity], (camera, subject): Identity) -> bool {
    cut(world, cuts, camera) || subject.is_some_and(|entity| cut(world, cuts, entity))
}

/// Give each figure its pose in the picture before: for the window in the last presented one, for a shot in the
/// tick before. It starts still without one, after a cut, and in a view that is not the player's own. A figure has one pose
/// for all views of a split screen: a view that starts anew looks at none, so there it does not matter.
pub(crate) fn bend(
    (session, who): (&Session<dyn AnyGame>, u8),
    shares: bool,
    stage: &Stage,
    library: &Library,
    window: Option<bool>,
    past: Option<&dyn AnyGame>,
) -> Result<()> {
    let Some(world) = session.world() else { return Ok(()) };
    let history = &session.motion_history;
    let cuts = if window == Some(true) { &history.cuts } else { &session.cuts };
    let window = window.filter(|_| shares || identity(world, who).is_some_and(|id| !starts(world, cuts, id)));
    // Without interpolation nobody has kept the poses of the tick before.
    let past = past.and_then(|game| game.world()).filter(|_| window == Some(false) && !session.smooth);
    let mut stood: HashMap<Entity, Shown> = past.map_or_else(HashMap::new, |past| {
        Poses::current_at(past, &library.figures(), session.tick.0 - 1).into_iter().collect()
    });
    let moves = |world: &World, entity| world.get::<Animator>(entity).map(|a| (a.model.clone(), a.graph.clone()));
    let mut result = Ok(());
    for (entity, node, figure) in stage.dressed() {
        let earlier = match window {
            Some(true) => history.figure(world, node, entity).map(Cow::Borrowed),
            Some(false) if !cut(world, cuts, entity) => match past {
                // Other bones are no earlier pose.
                Some(past) => stood.remove(&entity).filter(|_| moves(past, entity) == moves(world, entity)),
                None => session.poses.figure(entity, 0.),
            }
            .map(Cow::Owned),
            _ => None,
        };
        // One refused pose does not keep the others from theirs.
        result = result.and(figure.previous_pose(earlier.as_ref().map(|pose| (&*pose.matrices, &*pose.morphs))));
    }
    result
}

// The rig moves the camera after interpolation. Its children travel with its
// unshaken mount, while the picture follows the shaken eye.
fn place(world: &World, places: &Places, entity: Entity, mount: Option<(Entity, Transform3D)>) -> Transform3D {
    let mut at = Some(entity);
    let mut part = Transform3D::IDENTITY;
    while let Some(id) = at {
        if let Some((_, pose)) = mount.filter(|(camera, _)| *camera == id) {
            return pose * part;
        }
        part = places.local(world, id, 0.).matrix() * part;
        at = world.parent(id);
    }
    part
}

/// The game in the tick before, for what a shot needs of it and the session has not kept.
pub(crate) fn earlier(session: &Session<dyn AnyGame>, stage: &Stage) -> Option<Box<dyn AnyGame>> {
    if session.smooth || !session.places.shutter.is_empty() && stage.dressed().next().is_none() {
        return None;
    }
    let replay = session.recorded()?;
    if replay.from >= session.tick {
        return None;
    }
    #[cfg(feature = "mods")]
    let _known = session.base().for_replay();
    let (at, _, saved) = session.state.game.play_until(&replay, session.tick, &mut || true)?;
    if at.next() != session.tick {
        return None;
    }
    let mut reader = session.base().reader();
    let game = session.state.game.read(&saved, &mut reader)?;
    reader.finish().ok()?;
    Some(game)
}

/// Walk the very same copies that Stage committed, including the separate
/// fading parts and the rigid pose of a figure. Order is local to each node.
fn copies(stage: &Stage, mut visit: impl FnMut(NodeId, u32, usize, Transform3D, bool)) {
    for group in &stage.groups {
        let Some(node) = group.node else { continue };
        for (copy, (&owner, item)) in group.owners.iter().zip(&group.next).enumerate() {
            visit(node, copy as u32, owner, item.transform, false);
        }
    }
    for one in stage.veils.values() {
        visit(one.node, 0, one.owner, one.place, false);
    }
    for one in stage.figures.values() {
        if let Some(node) = one.node {
            visit(node, 0, one.owner, one.place, false);
        }
    }
    for (owner, node) in stage.waters.motion_nodes() {
        visit(node, 0, owner, stage.items[owner].place, true);
    }
}

/// Reconstruct only a requested shot, never all the poses on every headless
/// step. The old world is needed only if that step kept no interpolation data.
fn shot_sample(
    (session, who): (&Session<dyn AnyGame>, u8),
    stage: &Stage,
    library: &Library,
    mouse: Vec2,
    id: Identity,
    past: Option<&dyn AnyGame>,
    vectors: &mut MotionVectors,
) -> Option<MotionSample> {
    if session.tick == Tick(0) {
        return None;
    }
    let current = session.world()?;
    let plain;
    let (world, places) = if session.smooth || !session.places.shutter.is_empty() {
        if !session.motion_history.before.contains(&id) {
            return None;
        }
        (current, &session.places)
    } else {
        let world = past?.world()?;
        if identity(world, who) != Some(id) {
            return None;
        }
        plain = Places::default();
        (world, &plain)
    };
    let camera = id.0;
    let rig = rig::shown(&session.state.game, who, library, 0., mouse, session.preferences().shake);
    let mount = rig.as_ref().map(|one| (camera, one.place));
    let eye = rig.map_or_else(|| place(world, places, camera, None), |one| one.eye.place);
    let mut instances = Vec::new();
    copies(stage, |node, copy, owner, transform, water| {
        let item = &stage.items[owner];
        let entity = item.entity;
        if !world.contains(entity)
            || cut(current, &session.cuts, entity)
            || world.parent(entity) != current.parent(entity)
        {
            vectors.cuts.push((node, copy));
            return;
        }
        let old = place(world, places, entity, mount);
        let previous = if water {
            let Some(water) = world.get::<Water>(entity) else {
                vectors.cuts.push((node, copy));
                return;
            };
            crate::water::sheet(water, old).0
        } else if item.place == transform {
            old
        } else if item.place.basis.determinant().abs() > 1e-10 {
            old * item.place.affine_inverse() * transform
        } else {
            vectors.cuts.push((node, copy));
            return;
        };
        instances.push((node, copy, previous.into()));
    });
    Some(MotionSample {
        camera: eye.orthonormalized().into(),
        time: (session.tick.seconds() - Tick::DT) as f32,
        instances,
    })
}

pub(crate) fn request(
    (session, who): (&Session<dyn AnyGame>, u8),
    shot: &Shot,
    stage: &Stage,
    library: &Library,
    mouse: Vec2,
    window: bool,
    past: Option<&dyn AnyGame>,
    original: Option<Eye>,
    eye: &Eye,
) -> Arc<MotionVectors> {
    let mut vectors =
        MotionVectors { overlay: shot.overlays.iter().any(|name| name == "motion"), cut: true, ..Default::default() };
    // Without a matching eye, isolate this recording in both directions.
    // It cannot supply a presentation token for the next ordinary view.
    if shot.sight != Sight::Game || original.is_none_or(|first| first.place != eye.place) {
        vectors.previous =
            Some(MotionSample { camera: eye.pose(), time: session.tick.seconds() as f32, instances: vec![] });
        return Arc::new(vectors);
    }
    let Some(world) = session.world() else { return Arc::new(vectors) };
    let Some(id @ (camera, subject)) = identity(world, who) else { return Arc::new(vectors) };
    vectors.camera = camera.to_bits();
    vectors.subject = subject.map(|entity| entity.to_bits());
    let history = &session.motion_history;
    let cuts = if window { &history.cuts } else { &session.cuts };
    if starts(world, cuts, id) {
        return Arc::new(vectors);
    }
    if window {
        vectors.cut = !history.shown;
        copies(stage, |node, copy, owner, _, _| {
            let entity = stage.items[owner].entity;
            vectors.owners.insert((node, copy), entity.to_bits());
            if cut(world, cuts, entity) {
                vectors.cuts.push((node, copy));
            }
        });
    } else {
        vectors.previous = shot_sample((session, who), stage, library, mouse, id, past, &mut vectors);
        vectors.cut = vectors.previous.is_none();
    }
    Arc::new(vectors)
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
