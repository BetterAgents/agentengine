//! Motion comes from the same two poses as interpolation, including for a shot exactly on a tick.
use crate::any::AnyGame;
use crate::library::Library;
use crate::picture::Shot;
use crate::places::{Places, jumps};
use crate::rig;
use crate::session::Session;
use crate::stage::{Stage, belongs};
use crate::view::{Eye, Sight};
use crate::{Material, Sky};
use agentengine_core::{Transform3D, Vec2};
use agentengine_render::{Motion, Mover};
use agentengine_world::{Entity, World};
use std::sync::Arc;

/// Only this setting needs the tick before in a game without a window.
pub(crate) fn shutter_camera(world: &World) -> Option<Entity> {
    let (_, sky) = world.first::<Sky>()?;
    (sky.shutter() > 0.).then(|| rig::front(world).map(|(entity, _)| entity))?
}

/// The previous figure poses belong to the same exposure as the camera. A cut gives
/// no previous sample, while a stationary camera can still see a figure moving.
pub(crate) fn motion<'a>(
    session: &'a Session<dyn AnyGame>,
    shot: &Shot,
    eye: &Eye,
    stage: &Stage,
    library: &Library,
    mouse: Vec2,
    fraction: Option<f32>,
) -> Option<(Arc<Motion>, Option<&'a Places>)> {
    let fraction = fraction.filter(|share| *share > 0. && shot.sight == Sight::Game)?;
    let world = session.world()?;
    let (camera, _) = rig::front(world)?;
    // Prepare even the first, still picture. A cut of the eye or its target has
    // no first sample, including when a film draws this tick again later.
    let still = || Some((Arc::new(Motion { camera: [eye.pose(); 2], movers: vec![], fraction, part: 1. }), None));
    let Some(places) = session.places.shutter_sample(world, camera, &session.cuts) else {
        return still();
    };
    let first = |weight| {
        if let Some(rig) = rig::shown(&session.state.game, library, weight, mouse, session.preferences().shake) {
            (rig.eye.place, rig.place)
        } else {
            let place = places.global(world, camera, weight);
            (place, place)
        }
    };
    let [a, b] = [0., 1.].map(first);
    let actual = if shot.weight == 1. { b.0 } else { first(shot.weight).0 };
    // A hand-drawn view need not be where the camera is.
    if actual != eye.place || jumps(a.0, b.0) {
        return still();
    }
    let sensor = [a.0, b.0].map(|t| t.orthonormalized().into());
    let mut movers = Vec::new();
    for item in &stage.items {
        let entity = item.entity;
        let samples = [(0., a.1), (1., b.1)].map(|(t, rig)| sample(world, places, entity, t, camera, rig));
        if samples[0] == samples[1]
            || (samples[0].origin - samples[1].origin).length_squared() > 16.
            || stage.unseen.is_some_and(|ends| belongs(world, entity, ends))
            || world.get::<Material>(entity).is_some_and(|m| m.finish.transparent())
        {
            continue;
        }
        movers.push(Mover { place: item.place, bounds: item.bounds, samples });
    }
    Some((Arc::new(Motion { camera: sensor, movers, fraction, part: 1. }), Some(places)))
}

/// For something attached to the rig, follow its two unshaken poses just as the
/// picture follows its interpolated one.
fn sample(
    world: &World,
    places: &Places,
    entity: Entity,
    weight: f64,
    camera: Entity,
    rig: Transform3D,
) -> Transform3D {
    if entity == camera {
        return rig;
    }
    let mut pose = places.local(world, entity, weight).matrix();
    let mut next = world.parent(entity);
    while let Some(entity) = next {
        if entity == camera {
            return rig * pose;
        }
        pose = places.local(world, entity, weight).matrix() * pose;
        next = world.parent(entity);
    }
    pose
}

#[cfg(test)]
mod tests {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::prelude::*;
    use crate::session::Session;

    #[derive(Clone, Reflect)]
    struct Crossing {
        world: World,
    }
    impl Game for Crossing {
        const NAME: &str = "crossing";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let eye = world.spawn("eye");
            world.with(eye, Camera::lens(35.)).with(eye, Transform::default());
            let sky = world.spawn("sky");
            world.with(
                sky,
                Sky { tone: Some(crate::Tone::Agx), motion_blur: Some(1.), shadows: false, ..Sky::default() },
            );
            let mut put = |name: &str, at, shape, color| {
                let id = world.spawn(name);
                world.with(id, Transform::at(at)).with(id, shape).with(id, Material::unshaded(color));
            };
            put("ball", Vec3::new(-0.6, 0., -3.), Mesh::ball(0.22), Color::rgb(1., 0.18, 0.01));
            put("post", Vec3::new(0., 0., -2.), Mesh::cuboid(0.09, 0.9, 0.12), Color::BLACK);
            for i in -9..=9 {
                let color = if i % 2 == 0 { Color::WHITE } else { Color::rgb(0.04, 0.14, 0.21) };
                put("", Vec3::new(i as f32 * 0.5, 0., -6.), Mesh::cuboid(0.5, 6., 0.1), color);
            }
            Ok(Self { world })
        }
        fn step(&mut self, step: &mut Step<()>) {
            let (name, x) = match step.tick.0 {
                1..=3 => ("ball", 0.2),
                4 => ("eye", 0.3),
                5 => ("eye", -0.3),
                6 => ("ball", 1.83),
                8 => ("eye", 5.),
                _ => return,
            };
            let id = self.world.find(name).unwrap();
            self.world.get_mut::<Transform>(id).unwrap().position.x += x;
            if step.tick.0 == 5 {
                step.cut(id);
            }
        }
        fn draw(&self, frame: &mut Frame) {
            for i in 0..16 {
                let size = Vec2::new(frame.size.x / 16., frame.size.y * 0.08);
                let at = Vec2::new(size.x * i as f32, 0.);
                let color = if i % 2 == 0 { Color::WHITE } else { Color::BLACK };
                frame.canvas.draw_rect(Rect2::new(at, size), color, true, -1., false);
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }

    #[test]
    fn camera_jumps_and_custom_eyes_reset_skin_motion_too() -> Result<()> {
        let folder = tempfile::tempdir().unwrap();
        let mut session = Session::<Crossing>::new(1, None, folder.path().into())?;
        let world = &mut session.state.game.world;
        let body = world.spawn("body");
        world.with(body, Animator::playing("mannequin", "run"));
        let mut stage = super::Stage::default();
        let shot = Shot::new([48, 48]);
        let mut matched = Vec::new();
        for tick in 1..=9 {
            session.step();
            if tick < 7 {
                continue;
            }
            let world = &session.state.game.world;
            let library = &session.base().library;
            let shown = agentengine_animation::Poses::current(world, &library.figures_of(world));
            assert_ne!(session.places.previous_pose(body).unwrap(), &shown[0].1);
            stage.sync((world, &Sky::default()), &session.places, 1., &shown, library, false);
            assert!(stage.faults.is_empty(), "{:?}", stage.faults);
            let eye = super::Eye::of(world).unwrap();
            for custom in [false, true] {
                let mut eye = eye;
                if custom {
                    eye.place.origin += Vec3::UP;
                }
                let (motion, previous) =
                    super::motion(&session, &shot, &eye, &stage, library, Vec2::ZERO, Some(1.)).unwrap();
                // Even a stationary camera can see movement within a figure.
                assert!(!motion.moving());
                matched.push(stage.previous_frame(world, previous, &session.cuts)?);
            }
        }
        // Each tick, the game eye then a custom eye. Only the game eye jumps on tick eight.
        assert_eq!(matched, [1, 0, 0, 0, 1, 0]);
        Ok(())
    }

    #[test]
    fn one_tick_supplies_camera_and_subject_motion_even_when_drawn_later() -> Result<()> {
        let folder = tempfile::tempdir().unwrap();
        let mut host = Host::new(Session::<Crossing>::new(1, None, folder.path().into())?);
        let shot = Shot::new([512, 288]);
        host.remember();
        host.session.record()?;
        let mut saved = Vec::new();
        for tick in 1..=7 {
            host.step();
            let picture = host.take(&shot)?;
            let copy = host.session.copy()?;
            let session = std::mem::replace(&mut host.session, copy);
            assert!(host.take(&shot)?.rgba == picture.rgba, "film copy at {tick}");
            let world = &mut host.session.state.game.world;
            let sky = world.find("sky").unwrap();
            world.get_mut::<Sky>(sky).unwrap().motion_blur = Some(0.);
            let sharp = host.take(&shot)?;
            host.session = session;
            let line = 512 * 4;
            assert!(picture.rgba[..line * 20] == sharp.rgba[..line * 20], "the score at {tick}");
            if matches!(tick, 5 | 7) {
                assert!(picture.rgba == sharp.rgba, "cut or still at {tick}");
            } else {
                assert!(picture.mismatches(&sharp)? > 50, "movement at {tick}");
            }
            if tick == 3 {
                let middle = (144 * 512 + 256) * 4;
                assert!(picture.rgba[middle..middle + 16] == sharp.rgba[middle..middle + 16], "behind the post");
            }
            saved.push(picture);
        }
        let replay = host.session.finish()?;
        assert_eq!(host.back(1)?.0, 6);
        assert!(host.take(&shot)?.rgba == saved[5].rgba, "back to the moving ball at tick 6");
        #[cfg(not(feature = "packaged"))]
        {
            let moment = host.session.moment();
            host.step();
            host.session.back_to(&moment);
            assert!(host.take(&shot)?.rgba == saved[5].rgba, "a saved moment at tick 6");
        }
        host.session.play(replay)?;
        for (tick, expected) in saved.iter().enumerate() {
            host.step();
            assert!(host.take(&shot)?.rgba == expected.rgba, "replayed tick {}", tick + 1);
        }
        Ok(())
    }
}
