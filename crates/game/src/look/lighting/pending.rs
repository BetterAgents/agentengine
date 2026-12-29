//! Keep a setting from silently doing nothing, both in files and when set by a game.
use super::{Air, BlocksLight, Material, MirrorRoom, Sky, Upscale};
use agentengine_core::Fault;
use agentengine_reflect::{Reader, Value};
use agentengine_world::World;

pub(crate) trait Pending {
    fn pending(&self, tell: impl FnMut(&'static str));
}

impl Pending for Sky {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        if self.cover.is_some() {
            tell("sky.cover");
        }
        if self.reflections.is_some() {
            tell("sky.reflections");
        }
        if let Some(rays) = self.rays {
            if rays.mirrors {
                tell("sky.rays.mirrors");
            }
            if rays.probes {
                tell("sky.rays.probes");
            }
            if rays.sun {
                tell("sky.rays.sun");
            }
        }
        if self.upscale != Upscale::Off {
            tell("sky.upscale");
        }
    }
}

impl Pending for Material {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        if self.polish {
            tell("material.polish");
        }
    }
}

impl Pending for MirrorRoom {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        tell("mirror_room");
    }
}

impl Pending for BlocksLight {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        tell("blocks_light");
    }
}

fn fault(field: &str) -> Fault {
    Fault::new(format!("`{field}` is not built yet")).fix(format!("leave out `{field}`"))
}

pub(crate) fn read(own: &impl Pending, _: &Value, reader: &mut Reader) {
    own.pending(|field| {
        let problem = fault(field);
        let tell = |reader: &mut Reader| reader.problem(problem.cause, problem.fix);
        match field.rsplit_once('.') {
            Some(("sky.rays", key)) => reader.within("rays", |r| r.within(key, tell)),
            Some((_, key)) => reader.within(key, tell),
            None => tell(reader),
        }
    });
}

pub(crate) fn check(world: &World, sky: &Sky, materials_changed: bool, faults: &mut Vec<Fault>) {
    sky.pending(|field| faults.push(fault(field)));
    if !sky.air.is_some_and(|air| air.shadows) {
        for (entity, _) in world.all::<Air>().filter(|(_, air)| air.shadow > 0.) {
            faults.push(
                Fault::new(format!("`{}` has `air.shadow` without `sky.air.shadows`", world.label(entity)))
                    .fix("Set `shadows = true` in `sky.air` or set the entity's `air.shadow` to 0"),
            );
        }
    }
    let mut at = |entity, field| {
        let mut problem = fault(field);
        problem.cause = format!("`{}` has a setting that cannot be used. {}", world.label(entity), problem.cause);
        faults.push(problem);
    };
    for (entity, room) in world.all::<MirrorRoom>() {
        room.pending(|field| at(entity, field));
    }
    for (entity, item) in world.all::<BlocksLight>() {
        item.pending(|field| at(entity, field));
    }
    if materials_changed {
        for (entity, material) in world.all::<Material>() {
            material.pending(|field| at(entity, field));
        }
    }
}
