//! Where the physics of moving limbs meets the step of the game.
use crate::Step;
use crate::animation::{self, Blow};
use crate::library::Library;
use crate::physics::Physics;
use agentengine_world::{Entity, World};

/// Once per model and graph, after its own and shared clips are known.
pub(crate) fn load(_: &Library, _: &mut animation::Library, _model: &str, _graph: &str) {}

impl<C> Step<'_, C> {
    /// Let the limbs of a figure take over after a blow.
    pub fn limp(&mut self, _world: &mut World, _figure: Entity, _blow: Blow) {}

    /// Push a figure that can still keep its footing.
    pub fn shove(&mut self, _world: &mut World, _figure: Entity, _blow: Blow) {}

    /// Let a fallen figure get up.
    pub fn rise(&mut self, _world: &mut World, _figure: Entity) {}

    /// Limb bodies are placed before the solver and followed after it.
    pub(crate) fn step_bodies(&mut self, world: &mut World, physics: &mut Physics) {
        super::step(world, physics, &self.base.library.figures());
    }

    /// Check for a handover after the clips have moved.
    pub(crate) fn animate_dolls(&mut self, _world: &mut World) {}
}
