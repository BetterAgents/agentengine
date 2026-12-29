//! Translate the boxes of the world into the coordinates and colours of the renderer.
pub(crate) mod vectors;

use super::{Places, World, around, hidden};
use crate::MirrorRoom;
use agentengine_core::Aabb;
use agentengine_render::{Environment, RoomMirror};

pub(crate) fn boxes(env: &mut Environment, world: &World, places: &Places, weight: f64) {
    for (entity, room) in world.all::<MirrorRoom>() {
        if hidden(world, entity) {
            continue;
        }
        let place = places.global(world, entity, weight);
        let bounds = around(place, Aabb::new(room.size * -0.5, room.size));
        env.mirror_layers = Some(crate::probes::LAYER);
        env.mirrors.get_or_insert_with(Default::default).rooms.push(RoomMirror {
            key: entity.to_bits(),
            bounds: [bounds.position, bounds.end()].map(|point| point.to_array().map(f64::from)),
            eye: place.origin.to_array().map(f64::from),
            soft: (bounds.size.x.min(bounds.size.y).min(bounds.size.z) * 0.2).min(0.4),
        });
    }
}
