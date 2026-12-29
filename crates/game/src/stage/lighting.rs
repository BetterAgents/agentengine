//! Translate the boxes of the world into the coordinates and colours of the renderer.
pub(crate) mod vectors;

use super::{Material, Places, World, around, hidden};
use crate::{BlocksLight, MirrorRoom};
use agentengine_core::{Aabb, Color};
use agentengine_render::{Blocker, Environment, RoomMirror};
use std::sync::Arc;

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
    if world.first::<BlocksLight>().is_some() {
        // An empty list keeps the view ready while every blocker is hidden.
        let mut boxes = Vec::new();
        for (entity, own) in world.all::<BlocksLight>() {
            if hidden(world, entity) {
                continue;
            }
            let Some(size) = own.size else { continue };
            let place = places.global(world, entity, weight);
            let color = own.color.or_else(|| world.get::<Material>(entity).map(|look| look.color));
            let [r, g, b, _] = color.unwrap_or(Color::WHITE).srgb_to_linear().to_array();
            boxes.push(Blocker {
                key: entity.to_bits(),
                place: place.orthonormalized().into(),
                half: (place.basis.get_scale().abs() * size * 0.5).to_array(),
                color: [r, g, b],
            });
        }
        env.blockers = Some(Arc::new(boxes));
    }
}
