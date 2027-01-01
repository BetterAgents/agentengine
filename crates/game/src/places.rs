//! Where entities are between two ticks.
use agentengine_core::Transform3D;
use agentengine_world::{Entity, Reading, Seen, Transform, Transform2, World};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

/// The transforms of the tick before. Pictures of a window are drawn between two ticks, so that motion is
/// smooth on a screen of any speed. Without them everything is where the last tick has put it.
#[derive(Default)]
pub struct Places {
    #[cfg(feature = "multiplayer")]
    pub(crate) display: Option<Box<crate::net::present::Display>>,
    /// The cameras that were seen before the tick, only when the shutter needs both samples.
    pub(crate) shutter: Vec<Entity>,
    space: Vec<Option<(Entity, Transform)>>,
    flat: Vec<Option<(Entity, Transform2)>>,
    /// Which transforms these are.
    kept: Seen,
    /// Another number after they have come from somewhere else than the world.
    turn: u64,
    /// The camera that follows somebody, where it is in the picture that is made now. It knows more of the mouse than
    /// the ticks, and what hangs on it moves with it.
    pub camera: Cell<Option<(Entity, Transform3D)>>,
}

/// The part of a moment a still picture needs to reproduce movement. Neither
/// the mouse nor a window's prediction of other players belongs to the tick.
#[cfg(not(feature = "packaged"))]
pub(crate) struct ShutterSample {
    cameras: Vec<Entity>,
    space: Vec<Option<(Entity, Transform)>>,
    kept: Seen,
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

fn turn() -> u64 {
    static TURNS: AtomicU64 = AtomicU64::new(1);
    TURNS.fetch_add(1, Ordering::Relaxed)
}

/// What a [`Places`] was when somebody looked.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Kept {
    of: Seen,
    turn: u64,
    /// It shows other players where a world of its own has them.
    displays: bool,
}

impl Places {
    pub(crate) fn kept(&self) -> Kept {
        #[cfg(feature = "multiplayer")]
        let displays = self.display.is_some();
        #[cfg(not(feature = "multiplayer"))]
        let displays = false;
        Kept { of: self.kept, turn: self.turn, displays }
    }
    /// Whether what stood still for somebody in this world still does, if nothing has changed its transform. That one has
    /// seen `old` together with the transforms up to `seen`. So these have to be the same as then, or to be from between
    /// then and now: a game can have gone back to a copy of its world that is older than they are.
    pub(crate) fn goes_on(&self, world: &World, old: Kept, seen: Seen) -> bool {
        let now = self.kept();
        let between = now.of.is_after(&seen) && world.seen::<Transform>().is_after(&now.of);
        let same = now.of == old.of || now.of == Seen::default() || between;
        same && now.turn == old.turn && !now.displays && !old.displays
    }
    /// Headless pictures normally need nothing from the previous tick.
    pub fn for_picture(&mut self, world: Option<&World>, smooth: bool) {
        if smooth {
            return self.keep(world);
        }
        self.shutter = world.map(crate::focus::shutter_cameras).unwrap_or_default();
        if let Some(world) = world.filter(|_| !self.shutter.is_empty()) {
            self.kept = world.seen::<Transform>();
            fill(&mut self.space, world.all::<Transform>().map(|(entity, t)| (entity, *t)));
        }
    }
    /// A film can draw this same tick later without another step.
    pub fn for_copy(&self) -> Self {
        if self.shutter.is_empty() {
            return Self::default();
        }
        let (shutter, space) = (self.shutter.clone(), self.space.clone());
        Self { shutter, space, kept: self.kept, turn: turn(), ..Self::default() }
    }
    #[cfg(not(feature = "packaged"))]
    pub fn sample(&self, cuts: &[Entity]) -> Option<ShutterSample> {
        if self.shutter.is_empty() {
            return None;
        }
        let (cameras, space) = (self.shutter.clone(), self.space.clone());
        Some(ShutterSample { cameras, space, kept: self.kept, cuts: cuts.to_vec() })
    }
    #[cfg(not(feature = "packaged"))]
    pub fn restore(&mut self, sample: &ShutterSample, cuts: &mut Vec<Entity>) {
        self.shutter.clone_from(&sample.cameras);
        self.space.clone_from(&sample.space);
        (self.kept, self.turn) = (sample.kept, turn());
        cuts.clone_from(&sample.cuts);
    }
    /// Before a tick.
    pub fn keep(&mut self, world: Option<&World>) {
        self.shutter = world.map(crate::focus::shutter_cameras).unwrap_or_default();
        if let Some(world) = world {
            self.kept = world.seen::<Transform>();
            fill(&mut self.space, world.all::<Transform>().map(|(entity, t)| (entity, *t)));
            fill(&mut self.flat, world.all::<Transform2>().map(|(entity, t)| (entity, *t)));
        }
    }
    /// These did not move there but were put there.
    pub fn cut(&mut self, entities: &[Entity]) {
        for entity in entities {
            self.shutter.retain(|camera| camera != entity);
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
        self.shutter.clear();
        self.space.clear();
        self.flat.clear();
        self.kept = Seen::default();
    }

    fn before<T: Copy + PartialEq>(list: &[Option<(Entity, T)>], entity: Entity) -> Option<T> {
        let (own, before) = (*list.get(entity.index())?)?;
        (own == entity).then_some(before)
    }

    /// Relative to the parent. `weight` goes from the tick before, 0, to the present one, 1.
    pub fn local(&self, world: &World, entity: Entity, weight: f64) -> Transform {
        self.between(entity, world.get::<Transform>(entity).copied().unwrap_or_default(), weight)
    }
    /// Where it is if the world has it there now.
    fn between(&self, entity: Entity, now: Transform, weight: f64) -> Transform {
        #[cfg(feature = "multiplayer")]
        if let Some(place) = self.display.as_ref().and_then(|p| p.space(entity, weight)) {
            return place;
        }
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
    /// [`global`](Self::global) for many of one picture.
    pub fn of<'w>(&'w self, world: &'w World, weight: f64) -> Globals<'w> {
        Globals { places: self, world, now: world.reading(), weight, parent: None, above: Vec::new() }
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

/// See [`Places::of`]. Most parts of a thing come one after the other, and what is above them is the same.
pub struct Globals<'w> {
    places: &'w Places,
    world: &'w World,
    now: Reading<'w, Transform>,
    weight: f64,
    parent: Option<Entity>,
    /// The places of the parent, of its parent and so on.
    above: Vec<Transform3D>,
}

impl Globals<'_> {
    /// Whether it is at the same place in all pictures until somebody changes a transform.
    pub(crate) fn rests(&self, entity: Entity) -> bool {
        std::iter::successors(Some(entity), |one| self.world.parent(*one)).all(|one| {
            let before = Places::before(&self.places.space, one);
            before.is_none_or(|before| before == self.now.get(one).copied().unwrap_or_default())
        })
    }
    fn local(&self, entity: Entity) -> Transform3D {
        let now = self.now.get(entity).copied().unwrap_or_default();
        self.places.between(entity, now, self.weight).matrix()
    }
    pub fn global(&mut self, entity: Entity) -> Transform3D {
        let camera = self.places.camera.get();
        let moved = |entity: Entity| camera.filter(|(own, _)| *own == entity).map(|(_, place)| place);
        if let Some(place) = moved(entity) {
            return place;
        }
        let parent = self.world.parent(entity);
        if self.parent != parent {
            let mut above = std::mem::take(&mut self.above);
            above.clear();
            let mut next = parent;
            while let Some(one) = next {
                let moved = moved(one);
                above.push(moved.unwrap_or_else(|| self.local(one)));
                next = self.world.parent(one).filter(|_| moved.is_none());
            }
            (self.parent, self.above) = (parent, above);
        }
        // In the same order as in `Places::global`, so that it is the same to the last digit.
        self.above.iter().fold(self.local(entity), |place, above| *above * place)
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
    places.cut(&[arm]);
    assert_eq!(places.global(&world, hand, 0.5).origin, Vec3::new(4., 1., 0.));
    // Another entity in the same place does not fly in from there.
    places.keep(Some(&world));
    world.despawn(arm);
    let new = world.spawn("new");
    world.with(new, Transform::at(Vec3::UP));
    assert_eq!((new.index(), places.global(&world, new, 0.).origin), (0, Vec3::UP));
}

#[test]
fn many_are_where_each_of_them_is() {
    use agentengine_core::{Quat, Vec3};
    use agentengine_world::Random;
    let mut random = Random::new(4);
    let (mut world, mut places) = (World::new(), Places::default());
    let all: Vec<_> = (0..60).map(|_| world.spawn_unnamed()).collect();
    for round in 0..40 {
        for _ in 0..10 {
            let (one, two) = (*random.pick(&all).unwrap(), *random.pick(&all).unwrap());
            let mut any = || random.range(-2., 2.) as f32;
            let (position, scale) = (Vec3::new(any(), any(), any()), Vec3::new(any(), any(), any()));
            let rotation = Quat::from_axis_angle(Vec3::UP, f64::from(any()));
            world.insert(one, Transform { position, rotation, scale });
            // Two neighbours go to the same parent, and not all can be attached to each other.
            let parent = random.chance(0.8).then_some(two);
            for one in [one, all[(one.index() + 1) % all.len()]] {
                let _ = world.attach(one, parent);
            }
        }
        let camera = Transform3D { origin: Vec3::ONE, ..Transform3D::IDENTITY };
        places.camera.set(random.chance(0.5).then(|| (all[round], camera)));
        for weight in [0.3, 1.] {
            let mut of = places.of(&world, weight);
            for one in &all {
                // As text, where 0 and -0 differ.
                let (many, single) = (of.global(*one), places.global(&world, *one, weight));
                assert_eq!(format!("{many:?}"), format!("{single:?}"), "{round}");
            }
        }
        places.keep(Some(&world));
    }
}
