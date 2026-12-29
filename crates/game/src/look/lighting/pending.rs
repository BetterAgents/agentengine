//! Keep a setting from silently doing nothing, both in files and when set by a game.
use super::{Air, BlocksLight, Material, MirrorRoom, Sky, SkyAir, Upscale};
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
        if self.rays.is_some() {
            tell("sky.rays");
        }
        if matches!(self.upscale, Upscale::Metalfx | Upscale::Dlss) {
            tell("sky.upscale");
        }
    }
}

impl Pending for SkyAir {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        if self.shadows {
            tell("sky.air.shadows");
        }
        if self.sun != 0. {
            tell("sky.air.sun");
        }
    }
}

impl Pending for Air {
    fn pending(&self, mut tell: impl FnMut(&'static str)) {
        if self.shadow != 0. {
            tell("air.shadow");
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
    if field == "sky.upscale" {
        return Fault::new("`sky.upscale` is not built yet for that native method")
            .fix("Choose fsr or auto with render_height below the window height, or choose off");
    }
    Fault::new(format!("`{field}` is not built yet")).fix(format!("leave out `{field}`"))
}

pub(crate) fn read(own: &impl Pending, _: &Value, reader: &mut Reader) {
    own.pending(|field| {
        let problem = fault(field);
        let tell = |reader: &mut Reader| reader.problem(problem.cause, problem.fix);
        match field.rsplit_once('.') {
            Some((_, key)) => reader.within(key, tell),
            None => tell(reader),
        }
    });
}

pub(crate) fn check(world: &World, sky: &Sky, materials_changed: bool, faults: &mut Vec<Fault>) {
    sky.pending(|field| faults.push(fault(field)));
    if let Some(air) = sky.air {
        air.pending(|field| faults.push(fault(field)));
    }
    let mut at = |entity, field| {
        let mut problem = fault(field);
        problem.cause = format!("`{}` has a setting that cannot be used. {}", world.label(entity), problem.cause);
        faults.push(problem);
    };
    for (entity, air) in world.all::<Air>() {
        air.pending(|field| at(entity, field));
    }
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
