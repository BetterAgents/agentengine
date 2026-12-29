//! Bones as lines and names, to see what an animation does.
use crate::Wish;
use crate::animator::Animator;
use crate::library::Library;
use agentengine_core::{Color, Vec3};
use agentengine_world::{Entity, World};
use std::collections::BTreeMap;

/// Lines and labels in the world, for whoever draws overlays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
    pub lines: Vec<(Vec3, Vec3, Color)>,
    pub labels: Vec<(Vec3, String, Color)>,
}

pub(crate) const BONE: Color = Color::rgb(1.0, 0.85, 0.2);
const LEFT: Color = Color::rgb(0.3, 0.7, 1.0);
const RIGHT: Color = Color::rgb(1.0, 0.4, 0.4);
pub(crate) const GOAL: Color = Color::rgb(0.4, 1.0, 0.5);

/// Overlays that see all the figures of a world. Each runs only when asked for by name.
pub const OVERLAYS: [&str; 5] = ["dolls", "matching", "faces", "correctives", "twist"];

/// `wishes` are those that the figures are animated with.
pub fn overlay_named(world: &World, library: &Library, wishes: &BTreeMap<Entity, Wish>, name: &str) -> Option<Overlay> {
    let mut out = Overlay::default();
    match name {
        "dolls" => crate::doll::overlay(world, library, &mut out),
        "matching" => crate::matching::overlay(world, library, wishes, &mut out),
        "faces" => crate::face::overlay(world, library, &mut out),
        "correctives" => crate::correct::overlay(world, library, &mut out),
        "twist" => crate::twist::overlay(world, library, &mut out),
        _ => return None,
    }
    Some(out)
}

/// The bones of an entity: the left side blue, the right side red. Above the head stands what it plays, and a
/// green line leads from a bone to its goal. `names` writes the name of each bone too.
pub fn overlay(world: &World, library: &Library, entity: Entity, names: bool) -> Option<Overlay> {
    overlay_at(world, library, entity, names, 0)
}

/// As [`overlay`], at the same tick as the picture.
pub fn overlay_at(world: &World, library: &Library, entity: Entity, names: bool, tick: u64) -> Option<Overlay> {
    let animator = world.get::<Animator>(entity)?;
    let rig = library.rig(&animator.model)?;
    let place = world.global(entity);
    let places = library.pose_at(world, entity, tick)?.places(&rig.skeleton);
    let points: Vec<Vec3> = places.iter().map(|bone| place * bone.origin).collect();
    let mut overlay = Overlay::default();
    let mut top = place.origin;
    for (i, bone) in rig.skeleton.bones.iter().enumerate() {
        let color = [LEFT, RIGHT].get(crate::rig::side(&bone.name).unwrap_or(2)).copied().unwrap_or(BONE);
        // A bone at the top has no line, and neither has one that only holds others at the ground.
        if let Some(parent) = bone.parent.filter(|parent| rig.skeleton.bones[*parent].parent.is_some()) {
            overlay.lines.push((points[parent], points[i], color));
        }
        if names {
            overlay.labels.push((points[i], bone.name.clone(), color));
        }
        if points[i].y > top.y {
            top = Vec3::new(top.x, points[i].y, top.z);
        }
    }
    for (name, goal) in &animator.goals {
        if let Some(bone) = rig.skeleton.find(name) {
            overlay.lines.push((points[bone], goal.target, GOAL));
        }
    }
    let shown = |playing: &crate::Playing| format!("{} {:.0}%", playing.state, 100.0 * playing.weight);
    let mut text: Vec<String> = animator.playing.iter().rev().map(shown).collect();
    text.extend(
        animator.layers.iter().filter(|(_, t)| !t.state.is_empty()).map(|(name, t)| format!("{name}: {}", t.state)),
    );
    if !animator.problem.is_empty() {
        text.push(animator.problem.clone());
    }
    overlay.labels.push((top + Vec3::new(0.0, 0.3, 0.0), text.join(", "), Color::WHITE));
    Some(overlay)
}
