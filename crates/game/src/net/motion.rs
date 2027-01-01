//! Only a movement function is replayed. A guest never steps the game to correct its position.
use super::ground::Grounds;
use super::plan::{Names, When};
use super::replicate::{Objects, Replica};
use super::{Multiplayer, NetId, Owner, PeerId, Plan, Wire};
use crate::base::Base;
use crate::session::Session;
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::predict::{Prediction, PredictionStats};
use agentengine_net::{decode, encode, stream::malformed};
use agentengine_reflect::Component;
use agentengine_world::{Entity, Transform, Transform2, World};

pub(super) const OWNER: u8 = 4;
/// So many ticks later a guest tries again to predict what it could not. Each try copies the scenery.
const REST: u64 = 30;
/// So many motors wait at most for ground that has not come yet.
pub(super) const SOON: usize = 16;

/// What a step of a motor can depend on besides the motor.
pub(super) struct Around<'a> {
    #[cfg_attr(not(feature = "physics"), allow(dead_code, reason = "only ground of blocks needs it"))]
    pub base: &'a Base,
    #[cfg_attr(not(feature = "physics"), allow(dead_code, reason = "only ground of blocks needs it"))]
    pub ground: &'a Grounds,
}
pub(super) type Step<I> = Box<dyn FnMut(&[u8], &I, Tick, &Around) -> Result<Vec<u8>>>;
pub(super) type Install = Box<dyn Fn(&[u8], &mut World, Entity) -> Result>;
pub(super) struct Driver<I> {
    pub step: Step<I>,
    pub install: Install,
    pub clear: fn(&mut World, Entity),
    /// Whether it stands on something, if the engine knows this motor.
    pub ground: fn(&World, Entity) -> Option<bool>,
    /// The scenery in which it walks, for a rule that acts ahead of the host.
    #[cfg(feature = "physics")]
    pub walking: Option<Walking>,
}
#[cfg(feature = "physics")]
pub(super) type Walking = std::rc::Rc<std::cell::RefCell<agentengine_physics::Walking>>;
#[cfg(feature = "physics")]
pub(super) type Act<G> = fn(&mut G, &agentengine_physics::Physics, Entity, &<G as Multiplayer>::Input, Tick);

/// The motor of this tick, or nothing if it is not predicted. The last is for what the host has to hear of that.
type Capture<G> = Box<dyn Fn(&G, Entity, &mut Option<Fault>) -> Result<Option<Vec<u8>>>>;
type Mount<G> = Box<dyn Fn(&G, Entity, &Base) -> Result<Driver<<G as Multiplayer>::Input>>>;

pub(super) struct Rule<G: Multiplayer> {
    pub marker: &'static str,
    pub name: String,
    pub pose: &'static str,
    pub capture: Capture<G>,
    pub mount: Mount<G>,
    pub cut: f64,
    #[cfg(feature = "physics")]
    pub act: Option<Act<G>>,
}

pub(super) fn save<T: Wire>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    value.write(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > agentengine_net::DATAGRAM - 30 {
        return Err(Fault::new(format!("a movement checkpoint uses {} bytes", bytes.len()))
            .fix("fit one complete motor into 1 to 970 bytes"));
    }
    Ok(bytes)
}
pub(super) fn read<T: Wire>(mut bytes: &[u8]) -> Result<T> {
    let value = T::read(&mut bytes)?;
    if !bytes.is_empty() {
        return Err(malformed());
    }
    Ok(value)
}

impl<G: Multiplayer> Plan<G> {
    /// Reuse the host's one-tick movement rule. The motor contains every value needed on the next tick.
    /// Sample Transform on the same root for everyone else.
    pub fn predict<P: Component, M: Wire + Component>(
        &mut self,
        step: fn(&mut M, &G::Input, Tick),
        pose: fn(&M) -> Transform,
    ) -> &mut Self {
        self.motor::<P, M, _>(step, pose)
    }
    /// As for predict, with a Transform2 for drawing.
    pub fn predict2<P: Component, M: Wire + Component>(
        &mut self,
        step: fn(&mut M, &G::Input, Tick),
        pose: fn(&M) -> Transform2,
    ) -> &mut Self {
        self.motor::<P, M, _>(step, pose)
    }
    fn motor<P: Component, M: Wire + Component, T: Component>(
        &mut self,
        step: fn(&mut M, &G::Input, Tick),
        pose: fn(&M) -> T,
    ) -> &mut Self {
        self.rules.push(Rule {
            marker: P::NAME,
            pose: T::NAME,
            name: M::schema(),
            cut: 1.,
            #[cfg(feature = "physics")]
            act: None,
            capture: Box::new(|g, e, fails| {
                let world = g.world().ok_or_else(malformed)?;
                let value = world.get::<M>(e).ok_or_else(|| {
                    Fault::new(format!("{} has no movement component {}", P::NAME, M::NAME))
                        .fix("initialize the motor on the host before spawning its root")
                })?;
                Ok(match save(value) {
                    Ok(bytes) => Some(bytes),
                    Err(why) => {
                        let cause = format!(
                            "warning: the movement of `{}` is not predicted for now, because its `{}` cannot be sent: {}",
                            world.label(e),
                            M::NAME,
                            why.cause
                        );
                        *fails = Some(Fault { cause, ..why });
                        None
                    }
                })
            }),
            mount: Box::new(move |_, _, _| {
                Ok(Driver {
                    ground: |_, _| None,
                    #[cfg(feature = "physics")]
                    walking: None,
                    clear: |world, e| {
                        world.remove::<M>(e);
                    },
                    step: Box::new(move |bytes, input, tick, _| {
                        let mut motor = read::<M>(bytes)?;
                        step(&mut motor, input, tick);
                        save(&motor)
                    }),
                    install: Box::new(move |bytes, world, e| {
                        let motor = read::<M>(bytes)?;
                        world.with(e, pose(&motor)).with(e, motor);
                        Ok(())
                    }),
                })
            }),
        });
        self
    }
    /// Ease corrections below this distance on the most recently registered motor.
    /// Use zero for immediate cuts, for example where the camera could otherwise pass a wall.
    pub fn smooth_below(&mut self, distance: f64) -> &mut Self {
        if let Some(rule) = self.rules.last_mut() {
            rule.cut = distance;
        }
        self
    }
    /// Let the owner of the last registered [`character`](Self::character) dig and build ahead of the host: `act` is the
    /// rule of [`Game::step`](crate::Game::step) for one input, before the character moves. A guest calls it once for each of its
    /// inputs. What it changes in the cells of [`Blocks`](crate::Blocks) is seen and walked on at once, and stays only if the host
    /// comes to the same. Nothing else that it changes is put right, so leave a bag or a score to the host.
    ///
    /// The physics has the ground and what stands still, and nobody else who moves.
    #[cfg(feature = "physics")]
    pub fn acts(&mut self, act: Act<G>) -> &mut Self {
        if let Some(rule) = self.rules.last_mut() {
            rule.act = Some(act);
        }
        self
    }
    pub(super) fn check_rules(&self) -> Result {
        let mut markers = std::collections::BTreeSet::new();
        for rule in &self.rules {
            if !markers.insert(rule.marker) || !rule.cut.is_finite() || rule.cut < 0. {
                return Err(Fault::new(format!("invalid prediction on `{}`", rule.marker))
                    .fix("register one motor and a nonnegative smoothing distance"));
            }
            if !self.kinds.iter().any(|k| {
                k.marker == rule.marker && k.fields.iter().any(|f| f.name == rule.pose && f.when == When::Sample)
            }) {
                return Err(Fault::new(format!("no sampled {} on predicted root `{}`", rule.pose, rule.marker))
                    .fix("register the marker with entity or prefab and sample its transform for other players"));
            }
        }
        Ok(())
    }
    pub(super) fn checkpoint(
        &self,
        game: &G,
        objects: &Objects,
        peer: PeerId,
        names: &Names,
        tick: Tick,
        (revision, ground): (u64, Option<u32>),
        grant: u32,
        is_behind_a_cut: impl Fn(NetId) -> bool,
        fails: &mut Option<Fault>,
    ) -> Result<Option<Vec<u8>>> {
        if self.rules.is_empty() {
            return Ok(None);
        }
        let world = game.world().ok_or_else(malformed)?;
        let mut packet = None;
        for rule in &self.rules {
            let kind = self.kinds.iter().find(|k| k.marker == rule.marker).ok_or_else(malformed)?;
            for entity in (kind.collect)(world) {
                let Some(&id) = names.get(&entity) else { continue };
                if world.get::<Owner>(entity) != Some(&Owner(peer)) {
                    continue;
                }
                if packet.is_some() {
                    return Err(Fault::new(format!("player {peer} has two predicted roots"))
                        .fix("give a player one motor and interpolate their other roots"));
                }
                // The guest still knows another owner or another place for it, so it has no use for the motor.
                if is_behind_a_cut(id) {
                    return Ok(None);
                }
                // Without the ground around it nobody walks ahead.
                let rests = objects.is_down(entity) || ground.is_none();
                let ground = ground.unwrap_or(0);
                let bytes = if rests { None } else { (rule.capture)(game, entity, fails)? }.unwrap_or_default();
                packet = Some(encode(OWNER, tick, &Checkpoint { revision, ground, grant, id, bytes })?);
            }
        }
        Ok(packet)
    }
}

/// Whether this is the motor of a root that the guest moves. [`OwnerMotion::finish`] ends the room for any other.
pub(super) fn fits<G: Multiplayer>(
    plan: &Plan<G>,
    replica: &Replica,
    world: Option<&World>,
    peer: PeerId,
    packet: &[u8],
) -> bool {
    let Ok((_, motor)) = decode::<Checkpoint>(OWNER, packet) else { return false };
    let (Some(e), Some(world)) = (replica.local.get(&motor.id), world) else { return false };
    let marker = plan.kinds[replica.kinds[&motor.id] as usize].marker;
    world.get::<Owner>(*e) == Some(&Owner(peer)) && plan.rules.iter().any(|rule| rule.marker == marker)
}

struct Checkpoint {
    /// Below 2^32, for its upper half is the next one. In a room without blocks the bytes are as ever.
    revision: u64,
    /// So many frames of ground belong to it.
    ground: u32,
    grant: u32,
    id: NetId,
    bytes: Vec<u8>,
}
impl Wire for Checkpoint {
    fn write(&self, out: &mut Vec<u8>) -> Result {
        (self.revision | u64::from(self.ground) << 32).write(out)?;
        self.grant.write(out)?;
        self.id.write(out)?;
        out.extend(&self.bytes);
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let both = u64::read(bytes)?;
        Ok(Self {
            revision: revision_of(both),
            ground: (both >> 32) as u32,
            grant: u32::read(bytes)?,
            id: u64::read(bytes)?,
            bytes: std::mem::take(bytes).to_vec(),
        })
    }
}

/// Without the number of ground frames.
pub(super) fn revision_of(both: u64) -> u64 {
    both & u64::from(u32::MAX)
}

struct Active<I> {
    entity: Entity,
    driver: Driver<I>,
    cut: f64,
}
pub(super) struct OwnerMotion<I> {
    pub enabled: bool,
    pub unsupported: bool,
    pub prediction: Prediction<I>,
    active: Option<Active<I>>,
    /// By their ticks. The last one counts for which the ground is there.
    newest: Vec<(Tick, Checkpoint)>,
    last: Option<Tick>,
    /// Why the last input could not be predicted.
    failed: Option<Fault>,
    /// Until then it does not try again.
    rests: Option<Tick>,
}

impl<I> Default for OwnerMotion<I> {
    fn default() -> Self {
        Self {
            enabled: true,
            unsupported: false,
            prediction: Prediction::default(),
            active: None,
            newest: Vec::new(),
            last: None,
            failed: None,
            rests: None,
        }
    }
}

impl<I: Wire + Default + Clone> OwnerMotion<I> {
    pub fn stats(&self) -> PredictionStats {
        self.prediction.stats()
    }
    fn unmount(&mut self, world: Option<&mut World>) {
        if let Some(active) = self.active.take()
            && let Some(world) = world
        {
            (active.driver.clear)(world, active.entity);
        }
    }
    pub fn reset(&mut self, world: Option<&mut World>) {
        self.unmount(world);
        *self = Self { enabled: self.enabled, ..Self::default() };
    }
    /// Keep an absolute checkpoint from this receive batch if it covers the
    /// previous input history. Refuse older datagrams even when they arrive later.
    #[cfg(feature = "p2p")]
    pub fn rebase(&mut self, world: Option<&mut World>, earliest: Tick) {
        self.prediction.restart();
        let floor = earliest.0.checked_sub(1).map(Tick);
        self.last = self.last.max(floor);
        self.newest.retain(|(tick, _)| *tick >= earliest);
        if self.newest.is_empty() {
            self.unmount(world);
        }
    }
    pub fn cuts(&mut self, tick: Tick, entities: &[Entity], world: Option<&mut World>) {
        self.newest.clear();
        if self.entity().is_some_and(|e| entities.contains(&e)) {
            self.prediction.cut(tick);
            self.unmount(world);
            self.last = None;
        }
    }
    /// The scenery of the own character, if it is ahead of the host now.
    #[cfg(feature = "physics")]
    pub fn walking(&self) -> Option<(Entity, Walking)> {
        let active = self.active.as_ref().filter(|_| self.enabled && self.prediction.current().is_some())?;
        let is_ahead = !self.prediction.stats().waiting && self.failed.is_none();
        active.driver.walking.clone().filter(|_| is_ahead).map(|walking| (active.entity, walking))
    }
    pub fn entity(&self) -> Option<Entity> {
        self.active.as_ref().map(|a| a.entity)
    }
    pub fn ground(&self, world: Option<&World>) -> Option<bool> {
        let active = self.active.as_ref()?;
        (active.driver.ground)(world?, active.entity)
    }
    pub fn input(&mut self, tick: Tick, input: &I, around: &Around) -> Result {
        if !self.enabled {
            return Ok(());
        }
        self.prediction.push(tick, input.clone())?;
        if let Some(active) = &mut self.active {
            let step = |motor: &[u8], input: &I, tick| (active.driver.step)(motor, input, tick, around);
            self.failed = self.prediction.update(None, step).err();
        }
        Ok(())
    }
    /// This guest cannot go on from what the host has, for example on a floor that only the host has. That is no reason to
    /// leave the room: until the next try it shows its own root like those of others.
    fn rest<G: Multiplayer<Input = I>>(&mut self, session: &mut Session<G>, fault: Fault) {
        let tick = self.last.unwrap_or(Tick(0));
        self.unmount(session.state.game.world_mut());
        self.prediction.cut(tick);
        self.unsupported = true;
        self.rests = Some(Tick(tick.0 + REST));
        let cause = format!("warning: the own movement is not predicted for now: {}", fault.cause);
        session.once(&Fault { cause, ..fault });
    }
    /// Go on from this checkpoint, or from the last one.
    fn advance(
        &mut self,
        world: &mut World,
        checkpoint: Option<(Tick, Vec<u8>)>,
        vis: &mut super::present::Presentation,
        around: &Around,
    ) -> Result {
        let Some(active) = &mut self.active else { return Ok(()) };
        let e = active.entity;
        let before = if checkpoint.is_some()
            && let Some(bytes) = self.prediction.current()
        {
            (active.driver.install)(bytes, world, e)?;
            vis.position(world, e)
        } else {
            None
        };
        let step = |motor: &[u8], input: &I, tick| (active.driver.step)(motor, input, tick, around);
        let corrected = self.prediction.update(checkpoint, step)?;
        if let Some(bytes) = self.prediction.current() {
            (active.driver.install)(bytes, world, e)?;
            if corrected && let Some(old) = before {
                vis.correct(world, e, old, active.cut);
            }
        }
        Ok(())
    }
    pub fn receive(&mut self, replica: &Replica, grant: u32, packet: &[u8]) -> Result<bool> {
        let (tick, sample) = decode::<Checkpoint>(OWNER, packet)?;
        if sample.revision != replica.revision
            || sample.grant != grant
            || self.last.is_some_and(|old| old >= tick)
            || self.newest.last().is_some_and(|(old, _)| *old >= tick)
        {
            return Ok(false);
        }
        if !replica.local.contains_key(&sample.id) {
            return Err(malformed());
        }
        if self.newest.len() == SOON {
            // The oldest stays, as its ground comes first.
            let mut at = 0;
            self.newest.retain(|_| {
                at += 1;
                at % 2 == 1
            });
        }
        self.newest.push((tick, sample));
        Ok(true)
    }
    /// Run once after draining the inbox, even if several usable checkpoints arrived together.
    pub fn finish<G: Multiplayer<Input = I>>(
        &mut self,
        session: &mut Session<G>,
        plan: &Plan<G>,
        peer: PeerId,
        replica: &Replica,
        vis: &mut super::present::Presentation,
        ground: &mut Grounds,
    ) -> Result {
        if let Some(fault) = self.failed.take()
            && let Some(entity) = self.entity()
        {
            vis.forget(entity);
            self.rest(session, fault);
        }
        let (mut checkpoint, mut begins) = (None, false);
        let come = ground.received();
        let last = self.newest.iter().rposition(|(_, sample)| come.wrapping_sub(sample.ground) as i32 >= 0);
        let motor = last.and_then(|last| self.newest.drain(..=last).next_back());
        // The ground changes together with the motor that belongs to it, so nobody is in a block that has just come.
        let until = match &motor {
            Some((_, sample)) => Some(sample.ground),
            None => (self.active.is_none() || ground.is_late()).then_some(come),
        };
        if let Some(world) = session.state.game.world_mut() {
            let mut is_other = ground.apply(until, world, &replica.local)?;
            if let Some((tick, _)) = &motor {
                is_other |= ground.decided(*tick);
            }
            if self.active.is_none() {
                ground.forget_guesses();
            }
            ground.show(world, &replica.local);
            if is_other {
                self.prediction.doubt();
            }
        } else {
            ground.leave_out();
        }
        if let Some((tick, sample)) = motor {
            let entity = replica.local[&sample.id];
            let game = &session.state.game;
            if game.world().and_then(|w| w.get::<Owner>(entity)) != Some(&Owner(peer)) {
                return Err(malformed());
            }
            let marker = plan.kinds[replica.kinds[&sample.id] as usize].marker;
            let rule = plan.rules.iter().find(|r| r.marker == marker).ok_or_else(malformed)?;
            self.last = Some(tick);
            let rests = self.rests.is_some_and(|until| tick < until);
            self.unsupported = sample.bytes.is_empty() || rests || ground.is_asked();
            if self.unsupported || !self.enabled {
                if self.active.is_some() {
                    vis.forget(entity);
                }
                self.unmount(session.state.game.world_mut());
                self.prediction.cut(tick);
                return Ok(());
            }
            begins = self.entity() != Some(entity);
            let is_other = ground.is_other();
            if begins {
                self.prediction.cut(tick);
                match (rule.mount)(game, entity, &session.state.base) {
                    Ok(driver) => self.active = Some(Active { entity, driver, cut: rule.cut }),
                    Err(fault) => {
                        self.rest(session, fault);
                        return Ok(());
                    }
                }
            } else if is_other {
                // It walks in a copy of the scenery, which has the grounds of that time.
                #[cfg(feature = "physics")]
                if let Some(walking) = self.active.as_ref().and_then(|active| active.driver.walking.as_ref())
                    && let Some(world) = game.world()
                    && let Err(fault) = super::character::renew(walking, world, entity, &session.state.base)
                {
                    vis.forget(entity);
                    self.rest(session, fault);
                    return Ok(());
                }
                self.prediction.doubt();
            }
            checkpoint = Some((tick, sample.bytes));
        }
        let Some(entity) = self.entity() else { return Ok(()) };
        let world = session.state.game.world_mut().ok_or_else(malformed)?;
        let place = (world.get::<Transform>(entity).copied(), world.get::<Transform2>(entity).copied());
        let result = self.advance(world, checkpoint, vis, &Around { base: &session.state.base, ground });
        if result.is_err() {
            // A sample of this tick can have brought it to where the host has it.
            if let Some(place) = place.0 {
                world.insert(entity, place);
            }
            if let Some(place) = place.1 {
                world.insert(entity, place);
            }
        }
        // One that could not begin has been shown like those of others all the time.
        if begins == result.is_ok() {
            vis.forget(entity);
        }
        if let Err(fault) = result {
            self.rest(session, fault);
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "p2p"))]
#[test]
fn stale_checkpoints_cannot_restart_a_paused_motor() -> Result {
    let mut replica = Replica::default();
    replica.local.insert(1, World::new().spawn("pawn"));
    let mut owner = OwnerMotion::<i8>::default();
    let packet =
        |tick| encode(OWNER, Tick(tick), &Checkpoint { revision: 0, ground: 0, grant: 2, id: 1, bytes: vec![1] });
    assert!(owner.receive(&replica, 2, &packet(54)?)?);
    owner.rebase(None, Tick(60));
    assert!(owner.newest.is_empty());
    assert!(!owner.receive(&replica, 2, &packet(57)?)?);
    assert!(!owner.receive(&replica, 3, &packet(60)?)?);
    assert!(owner.receive(&replica, 2, &packet(60)?)?);
    assert!(!owner.receive(&replica, 2, &packet(60)?)?);
    Ok(())
}
