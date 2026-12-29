//! One observation per game tick, even when several pass between two pictures.
use super::space::point;
use super::ways::Route;
use super::{Around, SoundSource, place_of};
use crate::game::Told;
use crate::speak::speakers;
use agentengine_core::{Tick, Vec3};
use agentengine_world::Entity;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Motion {
    places: BTreeMap<Entity, Vec3>,
}

pub struct Moving {
    pub pitch: f32,
    pub late: f32,
    pub place: Vec3,
}

impl Motion {
    pub fn tick(&mut self, around: &Around, told: &Told, tick: Tick) {
        if told.cut_all || around.world.is_none() {
            self.places.clear();
        }
        let Some(world) = around.world else { return };
        let sources = world.all::<SoundSource>().filter(|(_, source)| source.plays()).map(|(entity, _)| entity);
        // After a load nobody has asked for the line that goes on.
        let lines = speakers(world, tick).map(|(who, _)| who);
        for entity in sources.chain(lines).chain(told.sounds.iter().filter_map(|sound| sound.by)) {
            self.places.entry(entity).or_default();
        }
        self.places.retain(|entity, place| {
            if world.contains(*entity)
                && let Some((at, _)) = point(place_of(world, *entity))
            {
                *place = at;
                true
            } else {
                false
            }
        });
    }

    pub fn heard(&self, who: Entity, _route: Option<&Route>) -> Moving {
        Moving { pitch: 1., late: 0., place: self.places.get(&who).copied().unwrap_or_default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Hearing;
    use crate::prelude::*;

    #[derive(Clone, Reflect)]
    struct Run {
        world: World,
        who: Entity,
    }
    impl Game for Run {
        const NAME: &str = "run";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let who = world.spawn("runner");
            world.with(who, Transform::default());
            Ok(Self { world, who })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn step(&mut self, step: &mut Step<()>) {
            let at = &mut self.world.get_mut::<Transform>(self.who).unwrap().position;
            at.x += 1.;
            if at.x == 2. {
                step.sound("step", *at).by = Some(self.who);
            } else if at.x == 4. {
                step.cut_all();
            }
        }
    }

    #[test]
    fn motion_sees_each_tick_before_a_picture() -> Result<()> {
        let mut play = Play::<Run>::new(1)?;
        let who = play.game().who;
        play.step(1);
        assert!(play.host.session.now.motion.is_none());
        play.host.session.settings.hearing = Some(Hearing { late: true, ..Hearing::default() });
        play.step(2);
        let moving = play.host.session.now.motion.as_ref().unwrap().heard(who, None);
        assert_eq!((moving.pitch, moving.late, moving.place), (1., 0., Vec3::new(3., 0., 0.)));
        play.step(2);
        assert!(play.host.session.now.motion.as_ref().unwrap().places.is_empty());
        play.host.session.settings.hearing = None;
        play.step(1);
        assert!(play.host.session.now.motion.is_none());
        Ok(())
    }
}
