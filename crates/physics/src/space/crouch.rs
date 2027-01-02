//! Characters that make themselves lower, and stand up again where there is room.
use super::{Agile, Character, Collider, Filter, Mode, Physics, Shape};
use agentengine_core::Vec3;
use agentengine_world::{Entity, Transform, World};

/// How far the room above a head may be missing, and how much of the width does not count, in metres. So nobody is kept
/// down by the ground and the walls that they touch.
const SPARE: f32 = 0.03;

/// The height of a shape that stands upright.
fn height(shape: &mut Shape) -> Option<&mut f32> {
    match shape {
        Shape::Box { size } => Some(&mut size.y),
        Shape::Capsule { height, .. } | Shape::Cylinder { height, .. } => Some(height),
        _ => None,
    }
}
/// The same shape, a little narrower.
fn narrow(mut shape: Shape, by: f32) -> Shape {
    match &mut shape {
        Shape::Box { size } => (size.x, size.z) = (size.x - 2. * by, size.z - 2. * by),
        Shape::Capsule { radius, .. } | Shape::Cylinder { radius, .. } => *radius -= by,
        _ => {}
    }
    shape
}

impl Physics {
    /// Give those the height that they want, before the step looks at the colliders. Somebody who dives gets small
    /// around the middle, all others with their feet where they are.
    pub(super) fn duck(&self, world: &mut World) {
        let mut news: Vec<(Entity, Collider, Option<[f32; 2]>, f32)> = Vec::new();
        let mut small: Vec<(Entity, bool)> = Vec::new();
        let agile = world.first::<Agile>().is_some();
        for (entity, character) in world.all::<Character>() {
            let agile = if agile { world.get::<Agile>(entity) } else { None };
            let dives = agile.is_some_and(|agile| agile.mode == Mode::Dive);
            if character.crouch.is_none() && character.tall.is_none() && !dives {
                continue;
            }
            let Some(mut collider) = world.get::<Collider>(entity).cloned() else { continue };
            let least = if let Shape::Capsule { radius, .. } = collider.shape { 2. * radius } else { 0.1 };
            let middle = collider.offset.y;
            let Some(now) = height(&mut collider.shape) else { continue };
            let old = *now;
            let [tall, usual] = character.tall.unwrap_or([old, middle]);
            if dives {
                let wanted = least.max(0.35 * tall).min(tall);
                if wanted != old || middle != usual {
                    // Around its middle of now, or the feet of somebody who crouches would go through the ground.
                    *now = wanted;
                    collider.offset.y = usual;
                    news.push((entity, collider, Some([tall, usual]), middle - usual));
                    small.push((entity, true));
                }
                continue;
            }
            let wanted = character.crouch.map_or(tall, |low| low.max(least).min(tall));
            // After a dive its middle is where that of somebody who stands is. The first place counts where there is room,
            // and without one it goes on with its feet at the lower end.
            if agile.is_some_and(|agile| agile.small) {
                small.push((entity, false));
                let apart = (tall - old) * 0.5;
                let mut low = collider.clone();
                height(&mut low.shape).into_iter().for_each(|height| *height = wanted);
                low.offset.y = usual - (tall - wanted) * 0.5;
                let fits = (0..=4).map(|part| apart * part as f32 / 4.).find(|rise| {
                    let there = Collider { offset: low.offset + Vec3::UP * f64::from(*rise), ..low.clone() };
                    self.has_room(world, entity, &there)
                });
                match fits {
                    Some(rise) => news.push((entity, low, (wanted < tall).then_some([tall, usual]), rise)),
                    None => {
                        collider.offset.y = usual - apart;
                        news.push((entity, collider, Some([tall, usual]), apart));
                    }
                }
                continue;
            }
            if wanted == old || !wanted.is_finite() {
                continue;
            }
            let rises = wanted > old;
            *now = wanted;
            collider.offset.y = usual - (tall - wanted) * 0.5;
            if !rises || self.has_room(world, entity, &collider) {
                news.push((entity, collider, (wanted < tall).then_some([tall, usual]), 0.));
            }
        }
        for (entity, is_small) in small {
            world.get_mut::<Agile>(entity).into_iter().for_each(|agile| agile.small = is_small);
        }
        for (entity, collider, tall, rise) in news {
            world.insert(entity, collider);
            world.get_mut::<Character>(entity).into_iter().for_each(|character| character.tall = tall);
            if rise != 0.
                && let Some(mut place) = world.get::<Transform>(entity).copied()
            {
                place.position += place.rotation * (Vec3::UP * f64::from(rise * place.scale.y));
                world.insert(entity, place);
            }
        }
    }

    /// Whether nothing is where this collider would be.
    fn has_room(&self, world: &World, entity: Entity, collider: &Collider) -> bool {
        let spare = SPARE * self.unit;
        let place = world.global(entity);
        // The feet are on the ground, so it begins above them.
        let mut shape = narrow(collider.shape.clone(), spare);
        height(&mut shape).into_iter().for_each(|height| *height -= 2. * spare);
        let (_, rotation, scale) = (place.origin, place.basis.get_rotation_quaternion(), place.basis.get_scale());
        let position = place * (collider.offset + Vec3::UP * f64::from(spare));
        let place = Transform { position, rotation: rotation * collider.rotation, scale };
        let above = self.overlap(&shape, &place, &Filter::on(collider.hits.clone()).without(entity));
        above.iter().all(|other| world.get::<Collider>(*other).is_some_and(|other| other.one_way))
    }
}
