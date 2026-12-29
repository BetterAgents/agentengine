//! The recording and the movements of a speaking figure.
use crate::library::Library;
use crate::{Step, animation};
use agentengine_animation::Animator;
use agentengine_world::{Entity, World};

/// Who moves for this entity: itself, or its first child with an animation.
pub(crate) fn figure(world: &World, speaker: Entity) -> Entity {
    std::iter::once(speaker)
        .chain(world.children(speaker).iter().copied())
        .find(|&part| world.has::<Animator>(part))
        .unwrap_or(speaker)
}

/// The same library supplies the recording and its mouth file.
pub(crate) fn load(_: &Library, _: &mut animation::Library, _graph: &str) {}

impl<C> Step<'_, C> {
    /// Speak a recorded line with the figure's mouth.
    pub fn say(&mut self, _world: &mut World, _figure: Entity, _line: &str) {}

    pub(crate) fn animate_speech(&mut self, _world: &mut World) {}
}
