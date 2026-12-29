//! Keep a setting from silently doing nothing, both in files and when set by a game.
use super::{Air, MirrorRoom, Sky, Upscale};
use crate::{Finish, Material, library::Library};
use agentengine_core::Fault;
use agentengine_reflect::{Reader, Value};
use agentengine_world::World;

pub(crate) trait Pending {
    fn pending(&self, tell: impl FnMut(&'static str, Fault));
}

impl Pending for Sky {
    fn pending(&self, mut problem: impl FnMut(&'static str, Fault)) {
        let mut tell = |field| problem(field, fault(field));
        if self.rays.is_some_and(|r| r.sun) {
            tell("sky.rays.sun");
        }
        if self.upscale != Upscale::Off {
            tell("sky.upscale");
        }
        if self.rays.is_some_and(|r| r.mirrors) && !self.reflections.is_some_and(|r| r.screen) {
            let own = Fault::new("`sky.rays.mirrors` only fills what the search of the screen leaves open")
                .fix("add `reflections = { screen = true }` to the sky, or leave out `mirrors`");
            problem("sky.rays.mirrors", own);
        }
    }
}

fn fault(field: &str) -> Fault {
    if field == "sky.rays.sun" {
        return Fault::new(format!("`{field}` was tried and put aside, because shadow maps are faster and cleaner"))
            .fix(format!("leave out `{field}`, `shadows = true` in the sky is enough"));
    }
    Fault::new(format!("`{field}` is not built yet")).fix(format!("leave out `{field}`"))
}

pub(crate) fn read(own: &impl Pending, _: &Value, reader: &mut Reader) {
    own.pending(|field, problem| {
        let tell = |reader: &mut Reader| reader.problem(problem.cause, problem.fix);
        match field.rsplit_once('.') {
            Some(("sky.rays", key)) => reader.within("rays", |r| r.within(key, tell)),
            Some((_, key)) => reader.within(key, tell),
            None => tell(reader),
        }
    });
}

/// `materials` are given when one of them may have changed.
pub(crate) fn check(world: &World, sky: &Sky, materials: Option<&Library>, faults: &mut Vec<Fault>) {
    if let Some(cover) = sky.cover {
        faults.extend(cover.check().err());
    }
    sky.pending(|_, fault| faults.push(fault));
    if !sky.air.is_some_and(|air| air.shadows) {
        for (entity, _) in world.all::<Air>().filter(|(_, air)| air.shadow > 0.) {
            faults.push(
                Fault::new(format!("`{}` has `air.shadow` without `sky.air.shadows`", world.label(entity)))
                    .fix("Set `shadows = true` in `sky.air` or set the entity's `air.shadow` to 0"),
            );
        }
    }
    if let Some(known) = materials.map(Library::materials) {
        for (entity, own) in world.all::<Material>().filter(|(_, own)| known.polishes(own)) {
            let look = known.whole(own);
            if look.polish && look.finish != Finish::Lit {
                let finish = format!("{:?}", look.finish).to_lowercase();
                faults.push(
                    Fault::new(format!("`{}` has `material.polish` on `finish = \"{finish}\"`", world.label(entity)))
                        .fix("Set `finish = \"lit\"` or leave out `polish`, which only solid, lit surfaces can have"),
                );
            }
        }
    }
    let mut count = 0;
    let mut smallest = None;
    for (entity, room) in world.all::<MirrorRoom>() {
        if crate::stage::hidden(world, entity) {
            continue;
        }
        if let Some(mut fault) = room.problem() {
            fault.cause = format!("{} has an {}", world.label(entity), fault.cause);
            faults.push(fault);
            continue;
        }
        count += 1;
        let volume = room.size.to_array().map(f64::from).into_iter().product::<f64>();
        if smallest.is_none_or(|(size, _)| volume < size) {
            smallest = Some((volume, entity));
        }
    }
    let limit = agentengine_render::Mirrors::MAX_ROOMS;
    if count > limit
        && let Some((_, entity)) = smallest
    {
        faults.push(
            Fault::new(format!("{count} mirror rooms in the scene, at most {limit} fit"))
                .fix(format!("Combine adjacent boxes or remove the smallest room, `{}`", world.label(entity))),
        );
    }
}
