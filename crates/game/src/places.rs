//! Where entities are between two ticks.
use agentengine_animation::{Animator, Poses, Shown};
use agentengine_core::{Tick, Transform3D};
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

/// A tick or a presented picture. Only a view that asks for motion keeps this.
#[derive(Clone)]
struct Figures {
    library: u32,
    poses: BTreeMap<Entity, (String, String, Shown)>,
}

impl Figures {
    fn new(world: &World, library: u32, shown: Vec<(Entity, Shown)>) -> Arc<Self> {
        let poses = shown.into_iter().filter_map(|(id, pose)| {
            let animator = world.get::<Animator>(id)?;
            Some((id, (animator.model.clone(), animator.graph.clone(), pose)))
        });
        Arc::new(Self { library, poses: poses.collect() })
    }
}

/// Travel with a window frame until the surface presents it. Never part of a saved tick.
pub(crate) struct Displayed {
    camera: Entity,
    subject: Option<Entity>,
    eye: Transform3D,
    figures: Arc<Figures>,
}

pub(crate) fn cut(world: &World, cuts: &[Entity], entity: Entity) -> bool {
    if cuts.is_empty() {
        return false;
    }
    let mut at = Some(entity);
    while let Some(id) = at {
        if cuts.contains(&id) {
            return true;
        }
        at = world.parent(id);
    }
    false
}

fn subject(world: &World, camera: Entity) -> Option<Entity> {
    world.get::<crate::Rig>(camera).and_then(|rig| rig.target).or_else(|| world.parent(camera))
}

/// The same jump resets the shutter between ticks and between presented pictures.
pub(crate) fn jumps(a: Transform3D, b: Transform3D) -> bool {
    (a.origin - b.origin).length_squared() > 16.
        || (0..3).any(|i| a.basis.column(i).normalized().dot(b.basis.column(i).normalized()) < 0.9)
}

impl Displayed {
    pub(crate) fn new(world: &World, eye: Transform3D, library: u32, shown: Vec<(Entity, Shown)>) -> Option<Self> {
        if shown.is_empty() {
            return None;
        }
        let (camera, _) = crate::rig::front(world)?;
        Some(Self { camera, subject: subject(world, camera), eye, figures: Figures::new(world, library, shown) })
    }

    pub(crate) fn retain(&mut self, mut selected: impl FnMut(Entity) -> bool) {
        Arc::make_mut(&mut self.figures).poses.retain(|&entity, _| selected(entity));
    }
}

/// The transforms of the tick before. Pictures of a window are drawn between two ticks, so that motion is
/// smooth on a screen of any speed. Without them everything is where the last tick has put it.
#[derive(Default)]
pub struct Places {
    #[cfg(feature = "multiplayer")]
    pub(crate) display: Option<Box<crate::net::present::Display>>,
    /// The active camera before the tick, only when the shutter needs both samples.
    pub(crate) shutter: Option<Entity>,
    shutter_subject: Option<Entity>,
    figures: Option<Arc<Figures>>,
    pub(crate) displayed: Option<Displayed>,
    space: Vec<Option<(Entity, Transform)>>,
    flat: Vec<Option<(Entity, Transform2)>>,
    /// The camera that follows somebody, where it is in the picture that is made now. It knows more of the mouse than
    /// the ticks, and what hangs on it moves with it.
    pub camera: Cell<Option<(Entity, Transform3D)>>,
}

/// The part of a moment a still picture needs to reproduce movement. Neither
/// the mouse nor a window's prediction of other players belongs to the tick.
#[cfg(not(feature = "packaged"))]
pub(crate) struct ShutterSample {
    camera: Entity,
    subject: Option<Entity>,
    figures: Option<Arc<Figures>>,
    space: Vec<Option<(Entity, Transform)>>,
    cuts: Vec<Entity>,
}

fn fill<T: Copy>(list: &mut Vec<Option<(Entity, T)>>, all: impl Iterator<Item = (Entity, T)>) {
    list.clear();
    for (entity, item) in all {
        // They come by index.
        list.resize(entity.index(), None);
        list.push(Some((entity, item)));
    }
}

impl Places {
    /// Keep the poses of a tick for stills and films.
    pub(crate) fn keep_figures(&mut self, world: &World, library: u32, shown: Vec<(Entity, Shown)>) {
        self.figures = Some(Figures::new(world, library, shown));
    }

    /// Called on a valid shutter sample. Use the last presented interpolation in this camera.
    pub(crate) fn player_sample(&self, eye: Transform3D) -> Option<Self> {
        let displayed = self.displayed.as_ref()?;
        if Some(displayed.camera) != self.shutter
            || displayed.subject != self.shutter_subject
            || jumps(displayed.eye, eye)
        {
            return None;
        }
        Some(Self {
            shutter: self.shutter,
            shutter_subject: self.shutter_subject,
            figures: Some(displayed.figures.clone()),
            ..Self::default()
        })
    }

    pub(crate) fn previous_pose(&self, entity: Entity) -> Option<&Shown> {
        Some(&self.figures.as_ref()?.poses.get(&entity)?.2)
    }

    /// An entity can keep its name and number while changing its mesh or the way it bends.
    pub(crate) fn same_figure(&self, world: &World, library: u32, entity: Entity) -> bool {
        self.figures.as_ref().is_some_and(|figures| {
            figures.library == library
                && figures.poses.get(&entity).is_some_and(|(model, graph, _)| {
                    world.get::<Animator>(entity).is_some_and(|a| a.model == *model && a.graph == *graph)
                })
        })
    }

    /// Keep the first sample before the step. A headless shot need not have drawn any earlier picture.
    pub fn for_picture(&mut self, world: Option<&World>, smooth: bool, library: &crate::library::Library, tick: Tick) {
        self.figures = None;
        if smooth {
            self.keep(world);
        } else {
            self.keep_shutter(world);
            if let Some(world) = world.filter(|_| self.shutter.is_some()) {
                fill(&mut self.space, world.all::<Transform>().map(|(entity, t)| (entity, *t)));
            }
        }
        if self.shutter.is_some()
            && let Some(world) = world.filter(|w| w.first::<Animator>().is_some())
        {
            let mut shown = Poses::current_at(world, &library.figures_of(world), tick.0);
            if world.first::<crate::look::Hidden>().is_some() {
                shown.retain(|(entity, _)| !crate::stage::hidden(world, *entity));
            }
            self.keep_figures(world, library.version(), shown);
        }
    }

    /// A switched camera or a cut of its subject starts a new shutter sample.
    pub(crate) fn shutter_sample(&self, world: &World, camera: Entity, cuts: &[Entity]) -> Option<&Self> {
        if self.shutter != Some(camera) || self.shutter_subject != subject(world, camera) {
            return None;
        }
        if cut(world, cuts, camera) || self.shutter_subject.is_some_and(|s| cut(world, cuts, s)) {
            return None;
        }
        Some(self)
    }
    /// A film can draw this same tick later without another step.
    pub fn for_copy(&self) -> Self {
        if self.shutter.is_none() {
            return Self::default();
        }
        Self {
            shutter: self.shutter,
            shutter_subject: self.shutter_subject,
            figures: self.figures.clone(),
            space: self.space.clone(),
            ..Self::default()
        }
    }
    #[cfg(not(feature = "packaged"))]
    pub fn sample(&self, cuts: &[Entity]) -> Option<ShutterSample> {
        Some(ShutterSample {
            camera: self.shutter?,
            subject: self.shutter_subject,
            figures: self.figures.clone(),
            space: self.space.clone(),
            cuts: cuts.to_vec(),
        })
    }
    #[cfg(not(feature = "packaged"))]
    pub fn restore(&mut self, sample: &ShutterSample, cuts: &mut Vec<Entity>) {
        self.shutter = Some(sample.camera);
        self.shutter_subject = sample.subject;
        self.displayed = None;
        self.figures.clone_from(&sample.figures);
        self.space.clone_from(&sample.space);
        cuts.clone_from(&sample.cuts);
    }
    fn keep_shutter(&mut self, world: Option<&World>) {
        self.shutter = world.and_then(crate::focus::shutter_camera);
        self.shutter_subject = self.shutter.and_then(|camera| subject(world?, camera));
    }
    /// Before a tick.
    pub fn keep(&mut self, world: Option<&World>) {
        self.keep_shutter(world);
        if let Some(world) = world {
            fill(&mut self.space, world.all::<Transform>().map(|(entity, t)| (entity, *t)));
            fill(&mut self.flat, world.all::<Transform2>().map(|(entity, t)| (entity, *t)));
        }
    }
    /// These did not move there but were put there.
    pub fn cut(&mut self, world: Option<&World>, entities: &[Entity]) {
        if entities.is_empty() {
            return;
        }
        // Several ticks or guest updates can separate two presentations.
        // A parent's cut reaches every figure and camera that travelled with it.
        let moved = |id| world.map_or_else(|| entities.contains(&id), |w| cut(w, entities, id));
        let keep = |figures: &mut Arc<Figures>| {
            Arc::make_mut(figures).poses.retain(|&id, _| !moved(id));
        };
        if let Some(sample) = &mut self.displayed {
            if moved(sample.camera) || sample.subject.is_some_and(moved) {
                self.displayed = None;
            } else {
                keep(&mut sample.figures);
            }
        }
        if self.shutter.is_some_and(moved) || self.shutter_subject.is_some_and(moved) {
            self.shutter = None;
            self.shutter_subject = None;
            self.figures = None;
        } else if let Some(figures) = &mut self.figures {
            keep(figures);
        }
        for entity in entities {
            #[cfg(feature = "multiplayer")]
            if let Some(display) = &mut self.display {
                display.cut(*entity);
            }
            if let Some(one) = self.space.get_mut(entity.index()) {
                *one = None;
            }
            if let Some(one) = self.flat.get_mut(entity.index()) {
                *one = None;
            }
        }
    }
    pub fn forget(&mut self) {
        #[cfg(feature = "multiplayer")]
        {
            self.display = None;
        }
        self.shutter = None;
        self.shutter_subject = None;
        self.figures = None;
        self.displayed = None;
        self.space.clear();
        self.flat.clear();
    }

    fn before<T: Copy + PartialEq>(list: &[Option<(Entity, T)>], entity: Entity) -> Option<T> {
        let (own, before) = (*list.get(entity.index())?)?;
        (own == entity).then_some(before)
    }

    /// Relative to the parent. `weight` goes from the tick before, 0, to the present one, 1.
    pub fn local(&self, world: &World, entity: Entity, weight: f64) -> Transform {
        #[cfg(feature = "multiplayer")]
        if let Some(place) = self.display.as_ref().and_then(|p| p.space(entity, weight)) {
            return place;
        }
        let now = world.get::<Transform>(entity).copied().unwrap_or_default();
        match Self::before(&self.space, entity) {
            Some(before) if weight < 1. && before != now => before.between(&now, weight),
            _ => now,
        }
    }
    pub fn flat(&self, world: &World, entity: Entity, weight: f64) -> Transform2 {
        #[cfg(feature = "multiplayer")]
        if let Some(place) = self.display.as_ref().and_then(|p| p.flat(entity, weight)) {
            return place;
        }
        let now = world.get::<Transform2>(entity).copied().unwrap_or_default();
        match Self::before(&self.flat, entity) {
            Some(before) if weight < 1. && before != now => before.between(&now, weight),
            _ => now,
        }
    }
    pub fn global(&self, world: &World, entity: Entity, weight: f64) -> Transform3D {
        let camera = self.camera.get();
        let moved = |entity: Entity| camera.filter(|(own, _)| *own == entity).map(|(_, place)| place);
        if let Some(place) = moved(entity) {
            return place;
        }
        let mut place = self.local(world, entity, weight).matrix();
        let mut above = world.parent(entity);
        while let Some(parent) = above {
            if let Some(above) = moved(parent) {
                return above * place;
            }
            place = self.local(world, parent, weight).matrix() * place;
            above = world.parent(parent);
        }
        place
    }
}

#[test]
fn entities_are_drawn_between_two_ticks_unless_they_were_put_somewhere() {
    use agentengine_core::Vec3;
    let mut world = World::new();
    let (arm, hand) = (world.spawn("arm"), world.spawn("hand"));
    world.with(arm, Transform::at(Vec3::ZERO)).with(hand, Transform::at(Vec3::UP));
    world.attach(hand, Some(arm)).unwrap();
    let mut places = Places::default();
    places.keep(Some(&world));
    world.get_mut::<Transform>(arm).unwrap().position = Vec3::new(4., 0., 0.);
    assert_eq!(places.global(&world, hand, 0.5).origin, Vec3::new(2., 1., 0.));
    assert_eq!(places.global(&world, hand, 1.).origin, Vec3::new(4., 1., 0.));
    places.cut(Some(&world), &[arm]);
    assert_eq!(places.global(&world, hand, 0.5).origin, Vec3::new(4., 1., 0.));
    // Another entity in the same place does not fly in from there.
    places.keep(Some(&world));
    world.despawn(arm);
    let new = world.spawn("new");
    world.with(new, Transform::at(Vec3::UP));
    assert_eq!((new.index(), places.global(&world, new, 0.).origin), (0, Vec3::UP));
}

#[cfg(all(test, not(feature = "packaged")))]
pub(crate) mod moving {
    use crate::prelude::*;

    #[derive(Clone, Reflect)]
    pub(crate) struct Moving {
        pub(crate) world: World,
    }
    impl Game for Moving {
        const NAME: &str = "moving";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let [eye, sky, body] = ["eye", "sky", "body"].map(|name| world.spawn(name));
            world.with(eye, Camera::lens(35.)).with(eye, Transform::default());
            world.with(sky, Sky { motion_blur: Some(1.), ..Sky::default() });
            world.with(body, Animator::playing("mannequin", "run"));
            Ok(Self { world })
        }
        fn step(&mut self, step: &mut Step<()>) {
            if self.world.find("empty").is_some() {
                self.world = World::new();
                step.cut_all();
            } else if self.world.find("cut_eye").is_some() {
                step.cut(self.world.find("eye").unwrap());
            } else if step.tick.0 == 3 {
                let body = self.world.find("body").unwrap();
                step.cut(self.world.parent(body).unwrap_or(body));
            }
        }
        fn draw(&self, frame: &mut Frame) {
            if self.world.find("offset").is_some() {
                frame.eye.as_mut().unwrap().place.origin.x += 0.1;
            }
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
    }
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_uses_the_tick_before_even_after_a_copy_or_rewind() -> agentengine_core::Result<()> {
    use crate::prelude::*;
    use crate::session::Session;
    use moving::Moving;

    let root = tempfile::tempdir().unwrap();
    let mut game = Session::<Moving>::new(1, None, root.path().into())?;
    let body = game.state.game.world.find("body").unwrap();
    game.step();
    let shown = |game: &Session<Moving>| game.base().library.figures().show(&game.state.game.world, body).unwrap();
    let before = shown(&game);
    game.step();
    assert_ne!(before, shown(&game));
    assert_eq!(game.places.previous_pose(body), Some(&before));
    // A different camera, and a cut of the parent of the original camera, both start still.
    let mut other = game.state.game.world.clone();
    let eye = other.find("eye").unwrap();
    assert!(game.places.shutter_sample(&other, eye, &[]).is_some());
    other.attach(eye, Some(body)).unwrap();
    assert!(game.places.shutter_sample(&other, eye, &[body]).is_none());
    other.despawn(eye);
    let next = other.spawn("next");
    other.with(next, Camera::lens(50.));
    assert!(game.places.shutter_sample(&other, next, &[]).is_none());
    let (hash, bytes) = (game.hash(), game.save());
    let (moment, copy) = (game.moment(), game.copy()?);
    assert_eq!(copy.places.previous_pose(body), Some(&before));
    game.step();
    assert!(game.places.previous_pose(body).is_none());
    game.back_to(&moment);
    assert_eq!(game.places.previous_pose(body), Some(&before));
    assert_eq!(game.hash(), hash);
    game.step();
    game.go_to(copy)?;
    assert_eq!(game.places.previous_pose(body), Some(&before));
    game.places.forget();
    assert_eq!(game.hash(), hash);
    assert_eq!(game.save(), bytes);
    assert!(game.places.previous_pose(body).is_none());
    let world = &mut game.state.game.world;
    let sky = world.find("sky").unwrap();
    world.get_mut::<Sky>(sky).unwrap().motion_blur = None;
    game.step();
    assert!(game.places.figures.is_none());
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_starts_still_when_a_figure_or_its_parent_was_hidden() -> agentengine_core::Result<()> {
    use crate::look::Hidden;
    use crate::session::Session;
    use moving::Moving;
    let root = tempfile::tempdir()?;
    let mut game = Session::<Moving>::new(1, None, root.path().into())?;
    game.step();
    let library = game.base().library.clone();
    let world = &mut game.state.game.world;
    let body = world.find("body").unwrap();
    let parent = world.spawn("parent");
    world.attach(body, Some(parent)).unwrap();
    for (hidden, smooth) in [(body, false), (parent, true)] {
        world.with(hidden, Hidden);
        game.places.for_picture(Some(world), smooth, &library, game.tick);
        world.remove::<Hidden>(hidden);
        assert!(game.places.previous_pose(body).is_none());
        game.places.for_picture(Some(world), smooth, &library, game.tick);
        assert!(game.places.previous_pose(body).is_some());
    }
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_forgets_a_cut_parents_children_until_the_next_presentation() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use moving::Moving;

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
    let world = &mut host.session.state.game.world;
    let body = world.find("body").unwrap();
    let parent = world.spawn("parent");
    world.with(parent, Transform::default());
    world.attach(body, Some(parent)).unwrap();
    let other = world.spawn("other");
    world.with(other, Animator::playing("mannequin", "run"));
    host.session.smooth = true;
    host.session.step();
    host.session.step();
    let shot = Shot::new([96, 64]);
    let shown = host.composer.compose_for(&host.session, &shot, &[], true)?;
    let eye = shown.eye.unwrap().place;
    host.session.places.displayed = shown.displayed;
    let before = host.session.places.player_sample(eye).unwrap();
    assert!(before.previous_pose(body).is_some());
    host.session.step();
    assert!(host.session.places.previous_pose(body).is_none());
    assert!(host.session.places.previous_pose(other).is_some());
    host.session.step();
    let previous = host.session.places.player_sample(eye).unwrap();
    assert!(previous.previous_pose(body).is_none());
    assert!(previous.previous_pose(other).is_some());
    assert!(before.previous_pose(body).is_some());
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_does_not_carry_a_custom_eye_into_the_next_view() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use moving::Moving;

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    host.session.step();
    host.session.step();
    let shot = Shot::new([96, 64]);
    let frame = |host: &mut Host<Moving>| host.composer.compose_for(&host.session, &shot, &[], true);
    let offset = host.session.state.game.world.spawn("offset");
    let custom = frame(&mut host)?;
    assert_eq!(custom.eye.unwrap().place.origin.x, 0.1);
    host.session.places.displayed = custom.displayed;
    host.session.state.game.world.despawn(offset);
    let ordinary = frame(&mut host)?;
    assert!(host.session.places.player_sample(ordinary.eye.unwrap().place).is_none());
    assert!(ordinary.displayed.is_some());
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_detects_a_camera_jump_even_after_another_stationary_tick() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use agentengine_core::Vec3;
    use moving::Moving;

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    for _ in 0..4 {
        host.session.step();
    }
    let shot = Shot::new([96, 64]);
    let eye = host.session.state.game.world.find("eye").unwrap();
    let body = host.session.state.game.world.find("body").unwrap();
    let (_, presented) = host.show(&shot)?;
    host.session.places.displayed = presented;
    let sample = host.session.places.player_sample(Transform3D::IDENTITY).unwrap();
    assert!(sample.previous_pose(body).is_some());
    let mut nearby = Transform3D::IDENTITY;
    nearby.origin = Vec3::RIGHT;
    assert!(host.session.places.player_sample(nearby).is_some());

    host.session.step();
    // Jump back while keeping the figure in view.
    host.session.state.game.world.get_mut::<Transform>(eye).unwrap().position = Vec3::new(0., 0., 5.);
    host.session.step();
    let world = host.session.world().unwrap();
    let places = host.session.places.shutter_sample(world, eye, &host.session.cuts).unwrap();
    let current = places.global(world, eye, 1.);
    assert_eq!(places.global(world, eye, 0.), current);
    assert!(places.previous_pose(body).is_some());
    assert!(places.player_sample(current).is_none());
    let (_, presented) = host.show(&shot)?;
    host.session.places.displayed = presented;
    assert!(host.session.places.player_sample(current).unwrap().previous_pose(body).is_some());

    // A sideways jump can leave it outside all the camera's draw calls.
    host.session.state.game.world.get_mut::<Transform>(eye).unwrap().position = Vec3::RIGHT * 20.;
    host.session.step();
    host.session.step();
    let away = host.session.world().unwrap().global(eye);
    assert!(host.session.places.player_sample(away).is_none());
    let (_, presented) = host.show(&shot)?;
    host.session.places.displayed = presented;
    assert!(host.session.places.player_sample(away).unwrap().previous_pose(body).is_none());
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn cut_all_forgets_presented_skin_even_with_an_empty_world() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use moving::Moving;

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    host.session.step();
    host.session.step();
    let saved = host.session.state.game.world.clone();
    let body = saved.find("body").unwrap();
    let shot = Shot { weight: 0.25, exact: false, ..Shot::new([96, 64]) };
    let picture = host.composer.compose_for(&host.session, &shot, &[], true)?;
    let eye = picture.eye.unwrap().place;
    host.session.places.displayed = picture.displayed;
    assert!(host.session.places.player_sample(eye).unwrap().previous_pose(body).is_some());

    host.session.state.game.world.spawn("empty");
    host.session.step();
    assert!(host.session.state.game.world.find("body").is_none());
    // The camera and figure can reuse their numbers before the next picture.
    host.session.state.game.world = saved;
    host.session.state.game.world.with(body, Animator::playing("mannequin", "idle"));
    host.session.step();
    assert!(host.session.places.player_sample(eye).is_none());
    let poses = &host.session.poses;
    assert!(poses.figure(body, 0.).is_some());
    assert!(poses.figure(body, 0.) == poses.figure(body, 1.), "pose from the old level");
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn skin_motion_uses_the_last_presented_fraction_only_for_the_player() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use moving::Moving;

    let root = tempfile::tempdir()?;
    let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
    host.session.smooth = true;
    host.session.step();
    host.session.step();
    let body = host.session.state.game.world.find("body").unwrap();
    let moment = host.session.moment();
    let shot = |weight| Shot { weight, exact: false, ..Shot::new([96, 64]) };
    let frame = |host: &mut Host<Moving>, weight| host.composer.compose_for(&host.session, &shot(weight), &[], true);
    let first = host.session.poses.figure(body, 0.25).unwrap();
    let second = host.session.poses.figure(body, 0.75).unwrap();
    assert_ne!(first, second);
    assert_ne!(host.session.places.previous_pose(body), Some(&first));
    let picture = frame(&mut host, 0.25)?;
    let eye = picture.eye.unwrap().place;
    assert!(host.session.places.player_sample(eye).is_none());
    host.session.places.displayed = picture.displayed;
    let held = host.session.places.player_sample(eye).unwrap();
    assert_eq!(held.previous_pose(body), Some(&first));

    // Drop a candidate, draw a different picture and then fail after composing a window frame.
    drop(frame(&mut host, 0.5)?);
    assert!(host.prepare(&shot(0.6))?.displayed.is_none());
    host.without_card();
    assert!(host.show(&shot(0.65)).is_err());
    assert_eq!(host.session.places.player_sample(eye).unwrap().previous_pose(body), Some(&first));

    // A bad tick sample can only break a still. A bad presented sample can only break the window.
    let tick = host.session.places.figures.clone();
    let break_pose = |poses: &mut Arc<Figures>| {
        Arc::make_mut(poses).poses.get_mut(&body).unwrap().2.matrices.clear();
    };
    break_pose(host.session.places.figures.as_mut().unwrap());
    assert!(host.prepare(&shot(0.75)).is_err());
    let picture = frame(&mut host, 0.75)?;
    host.session.places.figures = tick;
    break_pose(&mut host.session.places.displayed.as_mut().unwrap().figures);
    assert!(frame(&mut host, 0.75).is_err());
    assert!(host.prepare(&shot(0.75))?.displayed.is_none());
    host.session.places.displayed = picture.displayed;
    assert_eq!(host.session.places.player_sample(eye).unwrap().previous_pose(body), Some(&second));
    assert_eq!(held.previous_pose(body), Some(&first));

    host.session.step(); // A cut of the figure.
    assert!(host.session.places.player_sample(eye).unwrap().previous_pose(body).is_none());
    host.session.back_to(&moment);
    assert!(host.session.places.player_sample(eye).is_none());
    assert!(host.session.places.previous_pose(body).is_some());
    Ok(())
}

#[cfg(not(feature = "packaged"))]
#[test]
fn a_cut_starts_motion_again_on_the_next_presented_picture_in_the_same_tick() -> agentengine_core::Result<()> {
    use crate::host::Host;
    use crate::picture::Shot;
    use crate::session::Session;
    use moving::Moving;

    for camera in [false, true] {
        let root = tempfile::tempdir()?;
        let mut host = Host::new(Session::<Moving>::new(1, None, root.path().into())?);
        host.session.smooth = true;
        host.session.step();
        host.session.step();
        let body = host.session.state.game.world.find("body").unwrap();
        if camera {
            host.session.state.game.world.spawn("cut_eye");
        }
        host.session.step();
        let shot = |weight| Shot { weight, exact: false, ..Shot::new([96, 64]) };
        let first = host.composer.compose_for(&host.session, &shot(0.25), &[], true)?;
        host.session.places.displayed = first.displayed;
        // Break that sample to see which view consumes it. A shot still respects the tick's cut.
        let sample = &mut host.session.places.displayed.as_mut().unwrap().figures;
        Arc::make_mut(sample).poses.get_mut(&body).unwrap().2.matrices.clear();
        assert!(host.prepare(&shot(0.75)).is_ok());
        assert!(host.composer.compose_for(&host.session, &shot(0.75), &[], true).is_err(), "camera cut {camera}");
    }
    Ok(())
}
