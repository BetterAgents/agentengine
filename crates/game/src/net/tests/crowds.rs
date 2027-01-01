//! Rooms with more to see than fits. What lies far away may come later or not at all, but nobody loses their place.
use super::*;
use crate::net::crowd::{self, Load, PATIENCE, Watch};
use crate::net::replicate::{HEAD, Objects, PART, Projection, ROOTS, Replica, Space};
#[cfg(feature = "p2p")]
use crate::net::room::Authority;
use crate::net::room::Line;
use agentengine_net::stream::{BACKLOG, FRAME, MESSAGES, get};
use std::collections::{BTreeMap, BTreeSet};

mod rest;

#[derive(Clone, Default, Reflect, Component)]
struct Stroller;
#[derive(Clone, Default, Reflect, Component)]
struct Parcel;
/// Seen from everywhere.
#[derive(Clone, Default, Reflect, Component)]
struct Monument;
/// Nobody sees this parcel.
#[derive(Clone, Default, Reflect, Component)]
struct Tucked;
#[derive(Clone, Reflect, Component)]
struct Inside(Option<Entity>);
message! {
    #[derive(Clone, PartialEq, Reflect, Component)]
    struct Label { words: [u32; 100] }
}
message! {
    #[derive(Clone, PartialEq, Reflect, Component)]
    struct Huge { words: [u32; 20000] }
}

message! {
    /// A frame has no space for it and one label.
    #[derive(Clone, PartialEq, Reflect, Component)]
    struct Bulk { words: [u32; 16300] }
}

const KEYS: [&str; 6] = ["n", "m", "w", "o", "right", "b"];
const ONE: u8 = 1;
const MANY: u8 = 2;
const WRITE_ALL: u8 = 3;
const WRITE_ONE: u8 = 4;
const WALK: u8 = 5;
const BULK: u8 = 6;

#[derive(Clone, Reflect)]
struct Yard {
    world: World,
}

#[derive(Clone, Reflect)]
enum Order {
    Join(PeerId),
    Key(PeerId, u8),
}

impl Yard {
    fn walker(&self, peer: PeerId) -> Option<Entity> {
        self.world.all::<Stroller>().map(|(e, _)| e).find(|&e| self.world.get::<Owner>(e) == Some(&Owner(peer)))
    }
    fn parcels(&self) -> Vec<Entity> {
        self.world.all::<Parcel>().map(|(e, _)| e).collect()
    }
    /// What the parcels say, sorted. A guest has other handles.
    fn labels(&self) -> Vec<u32> {
        let mut all: Vec<_> =
            self.parcels().iter().filter_map(|&e| self.world.get::<Label>(e).map(|l| l.words[0])).collect();
        all.sort_unstable();
        all
    }
}

impl Game for Yard {
    const NAME: &str = "yard";
    type Command = Order;
    fn types(types: &mut Types) {
        types.add::<Stroller>().add::<Parcel>().add::<Label>().add::<Owner>();
        types.add::<Monument>().add::<Tucked>().add::<Inside>().add::<Huge>().add::<Bulk>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        for command in step.commands {
            match *command {
                Order::Join(id) => {
                    let walker = self.world.spawn_unnamed();
                    self.world.with(walker, Stroller).with(walker, Owner(id)).with(walker, Transform::default());
                }
                Order::Key(_, key @ (ONE | MANY)) => {
                    for _ in 0..if key == ONE { 1 } else { 50 } {
                        let at = Vec3::BACK * self.parcels().len() as f64;
                        let parcel = self.world.spawn_unnamed();
                        self.world.with(parcel, Parcel).with(parcel, Transform::at(at));
                    }
                }
                Order::Key(_, key @ (WRITE_ALL | WRITE_ONE)) => {
                    let parcels = self.parcels();
                    let count = if key == WRITE_ALL { parcels.len() } else { 1 };
                    for (i, &parcel) in parcels[..count].iter().enumerate() {
                        self.world.insert(parcel, Label { words: [step.tick.0 as u32 * 1000 + i as u32; 100] });
                    }
                }
                Order::Key(id, WALK) => {
                    let walker = self.walker(id).unwrap();
                    self.world.get_mut::<Transform>(walker).unwrap().position.x += 1.;
                }
                Order::Key(_, BULK) => {
                    let monument = self.world.spawn_unnamed();
                    self.world.with(monument, Monument).with(monument, Transform::default());
                    self.world.insert(monument, Bulk { words: [1; 16300] });
                }
                Order::Key(..) => {}
            }
        }
    }
}

impl Multiplayer for Yard {
    type Input = u8;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Stroller>().reference::<Inside>(|inside| inside.0, Inside).sample::<Transform>();
        plan.entity::<Parcel>()
            .visible(|world, parcel, _| !world.has::<Tucked>(parcel))
            .on_change::<Label>()
            .reference::<Inside>(|inside| inside.0, Inside)
            .sample::<Transform>();
        plan.entity::<Monument>().always().on_change::<Huge>().on_change::<Bulk>().sample::<Transform>();
    }
    fn input(&self, _: PeerId, c: &Controls) -> u8 {
        KEYS.iter().position(|key| c.held(key)).map_or(0, |i| 1 + i as u8)
    }
    fn joined(id: PeerId) -> Option<Order> {
        Some(Order::Join(id))
    }
    fn command(peer: PeerId, key: u8) -> Order {
        Order::Key(peer, key)
    }
    fn view_for(&self, _: PeerId) {}
    fn map_anchor(&self, _: PeerId) -> Option<Entity> {
        self.world.find("gate")
    }
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

/// Ordinary parcels until there are so many roots, those of the players among them.
fn fill(room: &mut NetPlay<Yard>, roots: usize) -> Result {
    loop {
        let missing = roots - room.peer(HOST)?.game().world.len();
        match missing {
            0 => return Ok(()),
            1..50 => room.press(HOST, "n")?.step(1)?,
            _ => room.press(HOST, "m")?.step(1)?,
        };
    }
}

fn walks(room: &mut NetPlay<Yard>, peer: PeerId) -> Result {
    let place = |room: &NetPlay<Yard>, at: PeerId| -> Result<f32> {
        let yard = room.peer(at)?.game();
        Ok(yard.world.get::<Transform>(yard.walker(peer).expect("its own figure stays")).unwrap().position.x)
    };
    let before = place(room, HOST)?;
    room.hold(peer, "right")?.step(12)?.release(peer, "right")?.step(6)?;
    assert_eq!(room.peer(peer)?.tick(), room.tick());
    assert_eq!((place(room, HOST)?, place(room, peer)?), (before + 12., before + 12.));
    Ok(())
}

#[test]
fn one_more_root_than_fits_throws_nobody_out() -> Result {
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, ROOTS)?;
    assert_eq!(room.peer(2)?.game().world.len(), ROOTS);
    walks(&mut room, 2)?;
    fill(&mut room, ROOTS + 1)?;
    assert_eq!(room.peer(2)?.game().world.len(), ROOTS);
    walks(&mut room, 2)?;
    assert_eq!(room.stats(2)?.left_out, 1);
    let log = room.peer(HOST)?.host.session.log(Tick(0));
    assert_eq!(log.iter().filter(|(_, event)| event.to_string().contains("and the farthest")).count(), 1, "{log:?}");
    // The next one comes in as well.
    let late = room.join(Network::default())?;
    room.step(6)?;
    assert_eq!(room.peer(late)?.game().world.len(), ROOTS);
    walks(&mut room, late)
}

#[test]
fn a_tick_that_changes_more_than_a_frame_throws_nobody_out() -> Result {
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, 202)?;
    assert!(room.peer(2)?.game().labels().is_empty());
    room.press(HOST, "w")?.step(10)?;
    let labels = room.peer(HOST)?.game().labels();
    assert_eq!(labels.len(), 200);
    // An update with a label has more than 400 bytes.
    assert!(labels.len() * 400 > FRAME);
    assert_eq!(room.peer(2)?.game().labels(), labels);
    walks(&mut room, 2)?;
    let late = room.join(Network::default())?;
    room.step(10)?;
    assert_eq!(room.peer(late)?.game().labels(), labels);
    walks(&mut room, late)
}

#[cfg(feature = "p2p")]
fn hold(host: &mut Room<Yard>, key: &str, ticks: u64) -> Result {
    host.key(key, true)?;
    for _ in 0..ticks {
        host.step()?;
        host.connection.forgive();
    }
    host.key(key, false)
}

#[cfg(feature = "p2p")]
#[test]
fn a_live_guest_joins_and_stays_where_a_frame_is_too_small() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Yard>::host_in(folder.path(), 7, None, Route::local(), true)?;
    hold(&mut host, "m", 4)?;
    hold(&mut host, "w", 1)?;
    let mut guest = super::live::pair(&mut host, folder.path())?;
    for _ in 0..2 {
        let labels = host.game().labels();
        assert_eq!(labels.len(), 200);
        super::live::wait(|| {
            host.step()?;
            guest.step()?;
            Ok((guest.game().labels() == labels).then_some(()))
        })?;
        assert_eq!(host.connection.roster(), [1, 2]);
        hold(&mut host, "w", 1)?;
    }
    Ok(())
}

/// The host counts what it sends while a guest loads. It must not send the guest away because the world goes on.
#[cfg(feature = "p2p")]
#[test]
fn a_guest_who_loads_for_long_joins_a_world_that_never_rests() -> Result {
    // Three baselines and what catches up with each of them last for fewer ticks: 128 changes, or 128 KiB.
    loads_while("n", "o", 600)?;
    loads_while("m", "w", 400)
}
#[cfg(feature = "p2p")]
fn loads_while(makes: &str, writes: &str, ticks: u64) -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Yard>::host_in(folder.path(), 7, None, Route::local(), true)?;
    hold(&mut host, makes, 1)?;
    let pass = super::live::ticket(&mut host)?;
    let mut join = Room::<Yard>::join_in(folder.path(), None, Route::local(), &pass)?;
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).ok())
    })?;
    hold(&mut host, writes, ticks)?;
    assert!(host.connection.stats(2).is_ok());
    let labels = host.game().labels();
    let mut guest = super::live::wait(|| {
        host.step()?;
        join.poll()
    })?;
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        Ok((guest.game().labels() == labels).then_some(()))
    })?;
    // It had to wait because it loaded, and that is no fault.
    let log = host.host.session.log(Tick(0));
    assert!(log.iter().all(|(_, event)| !event.to_string().contains("has waited")), "{log:?}");
    Ok(())
}

/// While it loads the host has nothing in its link, and could take that for a link with space.
#[cfg(feature = "p2p")]
#[test]
fn a_large_world_at_rest_is_loaded_once_however_slow_the_guest_is() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Yard>::host_in(folder.path(), 7, None, Route::local(), true)?;
    hold(&mut host, "m", 14)?;
    hold(&mut host, "w", 1)?;
    let labels = host.game().labels();
    assert!(labels.len() * 400 > BACKLOG);
    let pass = super::live::ticket(&mut host)?;
    let mut join = Room::<Yard>::join_in(folder.path(), None, Route::local(), &pass)?;
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).ok())
    })?;
    let waiting = host.connection.stats(2)?.waiting_roots;
    assert!(waiting > 100);
    for _ in 0..200 {
        host.step()?;
        host.connection.forgive();
    }
    // Nothing of the rest goes before the guest is there, or it would fill the queue of a slow one.
    assert_eq!(host.connection.stats(2)?.waiting_roots, waiting);
    let sent = host.connection.stats(2)?.route.sent;
    assert!(sent < FRAME as u64 + 2000, "it was sent {sent} bytes");
    let mut guest = super::live::wait(|| {
        host.step()?;
        join.poll()
    })?;
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        Ok((guest.game().labels() == labels).then_some(()))
    })
}

/// Its worker waits for space, so QUIC holds the host back, and the host sends less.
#[cfg(feature = "p2p")]
#[test]
fn a_guest_that_stands_still_for_a_moment_stays() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Yard>::host_in(folder.path(), 7, None, Route::local(), true)?;
    hold(&mut host, "m", 4)?;
    let mut guest = super::live::pair(&mut host, folder.path())?;
    // Four times what all the queues between them hold.
    host.key("w", true)?;
    let moment = std::time::Instant::now();
    for _ in 0..60 {
        host.step()?;
        std::thread::sleep(std::time::Duration::from_millis(5));
        // Ten seconds are too long for a room. A computer that hardly gets on does less in this moment.
        if moment.elapsed().as_secs() >= 5 {
            break;
        }
    }
    host.key("w", false)?;
    let labels = host.game().labels();
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        Ok((guest.game().labels() == labels).then_some(()))
    })?;
    assert_eq!(host.connection.roster(), [1, 2]);
    Ok(())
}

/// Each is small, but the queue holds only so many of them.
#[test]
fn a_small_change_in_every_tick_of_an_outage_throws_nobody_out() -> Result {
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, 12)?;
    let lost = Conditions { loss: 1., ..Conditions::default() };
    room.link(2, Conditions::default(), lost)?.hold(HOST, "o")?.step(300)?;
    room.release(HOST, "o")?.link(2, Conditions::default(), Conditions::default())?.step(300)?;
    assert_eq!(room.peer(2)?.game().labels(), room.peer(HOST)?.game().labels());
    Ok(())
}

/// Voice and samples can keep a link busy for as long as the room lasts.
#[test]
fn what_waits_arrives_although_the_link_always_has_datagrams_to_send() -> Result {
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, 202)?;
    let sent = |room: &NetPlay<Yard>| room.stats(2).map(|stats| stats.reliable_to_guest);
    let before = sent(&room)?;
    room.narrow(2, Some((5000, FRAME)))?.press(HOST, "w")?.step(1)?;
    // An event waits behind a frame, and on a thin link the datagrams go first.
    let bytes = sent(&room)? - before;
    assert!(PART / 2 < bytes as usize && bytes as usize <= PART + 8, "{bytes}");
    let labels = room.peer(HOST)?.game().labels();
    let waiting = room.stats(2)?.waiting_roots;
    assert_eq!(room.peer(2)?.game().labels().len(), 200 - waiting);
    let (mut shares, mut before) = (Vec::new(), waiting);
    for _ in 0..900 {
        room.step(1)?;
        let now = room.stats(2)?.waiting_roots;
        assert!(before - now <= 2048 / 400);
        if now < before {
            shares.push(room.tick().0);
        }
        before = now;
    }
    assert!(shares.len() > 9 && shares.windows(2).all(|two| two[1] - two[0] == 15), "{shares:?}");
    assert_eq!(room.peer(2)?.game().labels(), labels);
    assert_eq!(room.stats(2)?.waiting_roots, 0);
    // What alone needs more than that goes alone.
    room.press(HOST, "b")?.step(20)?;
    assert_eq!(room.peer(2)?.game().world.all::<Bulk>().count(), 1);
    walks(&mut room, 2)
}

/// Less than one datagram is speech, which leaves space for everything else.
#[test]
fn a_line_with_nothing_but_speech_is_not_busy() -> Result {
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, 202)?;
    room.narrow(2, Some((900, FRAME)))?.press(HOST, "w")?.step(10)?;
    assert_eq!(room.peer(2)?.game().labels(), room.peer(HOST)?.game().labels());
    Ok(())
}

const WHOLE: usize = Space::WHOLE.all;
/// An update with a label has 421 bytes.
const ONE_LABEL: usize = 500;

/// One guest without a link. A test says what has space in each tick and which roots are cut.
struct Pair {
    yard: Yard,
    plan: Plan<Yard>,
    objects: Objects,
    view: Projection,
    guest: Play<Yard>,
    replica: Replica,
    walker: Entity,
    parcels: Vec<Entity>,
    tick: u64,
    ops: Vec<u8>,
}

impl Pair {
    /// The figure of player 2, who is the guest, at the origin, and parcels behind it, a metre from one to the next.
    fn new(parcels: usize) -> Result<Self> {
        let mut yard = Play::<Yard>::new(7)?.game().clone();
        let walker = yard.world.spawn_unnamed();
        yard.world.with(walker, Stroller).with(walker, Owner(2)).with(walker, Transform::default());
        let mut pair = Self {
            yard,
            plan: Plan::of()?,
            objects: Objects::default(),
            view: Projection::default(),
            guest: Play::<Yard>::new(7)?.still(),
            replica: Replica::default(),
            walker,
            parcels: Vec::new(),
            tick: 0,
            ops: Vec::new(),
        };
        pair.replica.verify = Some(2);
        for z in 1..=parcels {
            let parcel = pair.parcel(z as f32);
            pair.parcels.push(parcel);
        }
        Ok(pair)
    }
    /// After everything that has a place has arrived.
    fn settled(parcels: usize) -> Result<Self> {
        let mut pair = Self::new(parcels)?;
        pair.settle()?;
        Ok(pair)
    }
    fn settle(&mut self) -> Result {
        for _ in 0..40 {
            self.step(WHOLE, PART, &[])?;
        }
        assert_eq!((self.step(WHOLE, PART, &[])?, self.view.load.late), (0, 0));
        Ok(())
    }
    fn parcel(&mut self, z: f32) -> Entity {
        let parcel = self.yard.world.spawn_unnamed();
        self.yard.world.with(parcel, Parcel).with(parcel, Transform::at(Vec3::BACK * f64::from(z)));
        parcel
    }
    /// The reliable part of a tick. Returns its bytes.
    fn step(&mut self, all: usize, late: usize, cuts: &[Entity]) -> Result<usize> {
        self.tick += 1;
        self.objects.sync(&self.yard, &self.plan, &self.guest.host.session.base().library)?;
        self.replica.cuts.clear();
        let space = Space { all, alone: all, late };
        let ops = self.view.changes(&self.objects, &self.yard, &self.plan, 2, cuts, (Tick(self.tick), space))?;
        self.ops = ops.unwrap_or_default();
        assert!(self.ops.len() <= all);
        if !self.ops.is_empty() {
            let session = &mut self.guest.host.session;
            self.replica.changes(session, &self.plan, 2, self.view.revision, Tick(self.tick), &self.ops)?;
        }
        assert!(self.view.names.values().all(|id| self.replica.local.contains_key(id)));
        assert!(self.replica.local.len() <= ROOTS);
        Ok(self.ops.len())
    }
    /// The samples of this tick, each with its roots.
    fn samples(&mut self, waiting: usize) -> Result<Vec<(Vec<NetId>, Vec<u8>)>> {
        let packets =
            self.view.samples(&self.objects, &self.yard, &self.plan, 2, Tick(self.tick), (waiting, usize::MAX))?;
        packets
            .into_iter()
            .map(|packet| {
                let (mut ids, mut bytes) = (Vec::new(), packet.as_slice());
                while !bytes.is_empty() {
                    ids.push(NetId::read(&mut bytes)?);
                    get(&mut bytes)?;
                }
                Ok((ids, packet))
            })
            .collect()
    }
    fn id(&self, root: Entity) -> NetId {
        self.objects.id(root).unwrap()
    }
    /// What the guest has for a root of the host.
    fn local(&self, root: Entity) -> Option<Entity> {
        self.replica.local.get(&self.objects.id(root)?).copied()
    }
    fn write(&mut self, root: Entity, word: u32) {
        self.yard.world.insert(root, Label { words: [word; 100] });
    }
    fn word(&self, root: Entity) -> Option<u32> {
        Some(self.guest.game().world.get::<Label>(self.local(root)?)?.words[0])
    }
    fn inside(&self, root: Entity) -> Option<Entity> {
        self.guest.game().world.get::<Inside>(self.local(root)?)?.0
    }
    fn put(&mut self, root: Entity, at: Vec3) {
        self.yard.world.get_mut::<Transform>(root).unwrap().position = at;
    }
    fn place(&self, root: Entity) -> Option<Vec3> {
        Some(self.guest.game().world.get::<Transform>(self.local(root)?)?.position)
    }
    /// Where the parcels stand that the guest sees.
    fn seen(&self) -> Vec<usize> {
        (1..=self.parcels.len()).filter(|z| self.local(self.parcels[z - 1]).is_some()).collect()
    }
    /// The roots that this tick creates, and whether each has a cut.
    fn created(&self) -> Result<Vec<(NetId, bool)>> {
        let (mut all, mut bytes) = (Vec::new(), self.ops.as_slice());
        while !bytes.is_empty() {
            let op = u8::read(&mut bytes)?;
            let id = NetId::read(&mut bytes)?;
            if op == 0 {
                continue;
            }
            let (_, _, cut) = (u8::read(&mut bytes)?, PeerId::read(&mut bytes)?, bool::read(&mut bytes)?);
            get(&mut bytes)?;
            if op == 1 {
                all.push((id, cut));
            }
        }
        Ok(all)
    }
}

#[test]
fn everything_that_changes_in_every_tick_gets_its_turn_in_a_small_space() -> Result {
    let mut pair = Pair::settled(20)?;
    let mut last = [0; 20];
    for tick in 1..=100 {
        for i in 0..20 {
            pair.write(pair.parcels[i], tick);
        }
        let bytes = pair.step(ONE_LABEL, ONE_LABEL, &[])?;
        assert!(bytes > 0);
        for (last, &parcel) in last.iter_mut().zip(&pair.parcels) {
            if pair.word(parcel) == Some(tick) {
                *last = tick;
            }
            assert!(tick - *last <= 20, "tick {tick}: {last}");
        }
    }
    Ok(())
}

/// The guest loads, or its link takes nothing. The host keeps no queue for it that could grow.
#[test]
fn after_a_long_time_without_any_space_the_guest_gets_the_state_of_then() -> Result {
    let mut pair = Pair::settled(50)?;
    let gone = pair.parcels[7];
    for tick in 1..=300 {
        for i in 0..50 {
            if i != 7 || !(100..=200).contains(&tick) {
                pair.write(pair.parcels[i], tick);
            }
        }
        if tick == 100 {
            pair.yard.world.despawn(gone);
        }
        if tick == 200 {
            pair.parcels[7] = pair.parcel(8.);
        }
        assert_eq!(pair.step(0, 0, &[])?, 0);
        assert!(pair.view.load.late <= 50);
    }
    assert_eq!(pair.view.load.since, 300);
    pair.settle()?;
    assert_eq!(pair.guest.game().world.len(), pair.yard.world.len());
    assert!(pair.parcels.iter().all(|&parcel| pair.word(parcel) == Some(300)));
    Ok(())
}

#[test]
fn a_removal_and_a_cut_that_wait_are_not_lost() -> Result {
    let mut pair = Pair::settled(3)?;
    let [gone, cut, other] = pair.parcels[..] else { unreachable!() };
    let local = pair.local(cut);
    pair.yard.world.despawn(gone);
    pair.put(cut, Vec3::RIGHT * 100.);
    pair.put(other, Vec3::RIGHT);
    pair.step(0, 0, &[cut])?;
    // A place would show how it slides there.
    let sampled: Vec<_> = pair.samples(0)?.into_iter().flat_map(|(ids, _)| ids).collect();
    assert!(!sampled.contains(&pair.id(cut)) && sampled.contains(&pair.id(other)));
    pair.put(cut, Vec3::RIGHT * 101.);
    pair.step(0, 0, &[])?;
    assert_eq!((pair.replica.local.len(), pair.place(cut)), (4, Some(Vec3::BACK * 2.)));
    pair.step(WHOLE, PART, &[])?;
    assert_eq!((pair.replica.local.len(), pair.place(cut)), (3, Some(Vec3::RIGHT * 101.)));
    assert!(pair.replica.cuts.contains(&local.unwrap()));
    assert_eq!(pair.step(WHOLE, PART, &[])?, 0);
    Ok(())
}

#[test]
fn a_root_that_returns_has_nothing_of_its_former_life() -> Result {
    for hides in [true, false] {
        let mut pair = Pair::settled(1)?;
        let mut root = pair.parcels[0];
        pair.write(root, 5);
        pair.step(WHOLE, PART, &[])?;
        let (before, id) = (pair.local(root), pair.id(root));
        pair.write(root, 6);
        pair.step(0, 0, &[root])?;
        assert!(pair.view.is_behind_a_cut(id));
        if hides {
            pair.yard.world.insert(root, Tucked);
            pair.step(0, 0, &[])?;
            pair.yard.world.remove::<Tucked>(root);
        } else {
            pair.yard.world.despawn(root);
            pair.step(0, 0, &[])?;
            root = pair.parcel(1.);
            assert_ne!(root, pair.parcels[0]);
            pair.write(root, 6);
        }
        pair.step(0, 0, &[])?;
        // It leaves before it returns.
        assert_eq!(pair.local(pair.parcels[0]).is_some(), hides);
        pair.step(WHOLE, PART, &[])?;
        if hides {
            assert_eq!((pair.local(root), pair.created()?.len()), (None, 0));
            pair.step(WHOLE, PART, &[])?;
        }
        assert_eq!(pair.created()?, [(pair.id(root), false)]);
        assert!(pair.local(root).is_some() && pair.local(root) != before);
        assert_eq!((pair.id(root) == id, pair.word(root)), (hides, Some(6)));
        assert!(!pair.view.is_behind_a_cut(pair.id(root)));
        assert_eq!(pair.step(WHOLE, PART, &[])?, 0);
    }
    Ok(())
}

#[test]
fn a_reference_is_none_until_its_target_comes_and_never_stays_on_one_that_has_gone() -> Result {
    let mut pair = Pair::settled(1)?;
    let holder = pair.parcels[0];
    // The holder is nearer, so it goes first.
    let target = pair.parcel(5.);
    pair.write(target, 1);
    pair.yard.world.insert(holder, Inside(Some(target)));
    pair.step(50, 0, &[])?;
    assert_eq!((pair.local(target), pair.inside(holder)), (None, None));
    assert!(pair.guest.game().world.get::<Inside>(pair.local(holder).unwrap()).is_some());
    pair.step(WHOLE, PART, &[])?;
    let first = pair.local(target);
    assert!(first.is_some());
    assert_eq!(pair.inside(holder), first);

    // Only the removal has space. Until the holder has it as well, it names what is no longer there.
    pair.yard.world.insert(target, Tucked);
    pair.step(9, 0, &[])?;
    assert_eq!((pair.local(target), pair.inside(holder)), (None, first));
    assert!(!pair.guest.game().world.contains(first.unwrap()));
    // The target is back before the holder has had its turn. What the holder names is what it named before.
    pair.yard.world.remove::<Tucked>(target);
    pair.settle()?;
    assert!(pair.local(target).is_some() && pair.local(target) != first);
    assert_eq!(pair.inside(holder), pair.local(target));
    Ok(())
}

/// Each root is whole in every tick, but two that change in the same tick can reach the guest one after the other, the
/// near one first. So for some ticks it can see the thing in both chests or in neither.
#[test]
fn a_thing_that_goes_from_one_chest_into_another_ends_in_exactly_one() -> Result {
    let mut pair = Pair::settled(2)?;
    let [near, far] = pair.parcels[..] else { unreachable!() };
    let mut turn = |things: [u32; 2]| -> Result<[u32; 2]> {
        pair.write(near, things[0]);
        pair.write(far, things[1]);
        pair.step(ONE_LABEL, ONE_LABEL, &[])?;
        Ok([near, far].map(|chest| pair.word(chest).unwrap_or(0)))
    };
    turn([1, 0])?;
    assert_eq!(turn([1, 0])?, [1, 0]);
    // Out of the near one: in neither, and then in the other.
    assert_eq!(turn([0, 1])?, [0, 0]);
    assert_eq!(turn([0, 1])?, [0, 1]);
    // Out of the far one: in both.
    assert_eq!(turn([1, 0])?, [1, 1]);
    assert_eq!(turn([1, 0])?, [1, 0]);
    // In and out again, before the guest has heard of the second half.
    assert_eq!(turn([0, 1])?, [0, 0]);
    assert_eq!(turn([1, 0])?, [0, 0]);
    assert_eq!(turn([1, 0])?, [1, 0]);
    for _ in 0..5 {
        assert_eq!(turn([1, 0])?, [1, 0]);
    }
    assert_eq!(pair.step(WHOLE, PART, &[])?, 0);
    // Where both have space the guest never sees this.
    pair.write(near, 0);
    pair.write(far, 1);
    pair.step(WHOLE, 0, &[])?;
    assert_eq!([near, far].map(|chest| pair.word(chest)), [Some(0), Some(1)]);
    Ok(())
}

#[test]
fn a_root_larger_than_a_frame_stays_away_and_keeps_nobody_waiting() -> Result {
    let mut pair = Pair::new(20)?;
    let monument = pair.yard.world.spawn_unnamed();
    pair.yard.world.with(monument, Monument).with(monument, Transform::default());
    pair.yard.world.insert(monument, Huge { words: [1; 20000] });
    let holder = pair.parcels[1];
    pair.yard.world.insert(holder, Inside(Some(monument)));
    for tick in 0..10 {
        pair.write(pair.parcels[0], tick);
        pair.step(WHOLE, PART, &[])?;
        assert_eq!((pair.seen().len(), pair.word(pair.parcels[0])), (20, Some(tick)));
        assert_eq!((pair.view.load.large, pair.view.load.since), (Some(2), 0));
        assert_eq!(pair.inside(holder), None);
    }
    assert!(pair.local(monument).is_none());
    pair.yard.world.remove::<Huge>(monument);
    pair.step(WHOLE, PART, &[])?;
    assert!(pair.local(monument).is_some());
    pair.settle()?;
    assert_eq!(pair.inside(holder), pair.local(monument));
    assert_eq!(pair.view.load.large, None);
    Ok(())
}

/// One place in the guest's limit is for its own figure.
const NEAREST: usize = ROOTS - 1;

#[test]
fn the_nearest_come_in_and_the_far_ones_leave_when_the_guest_walks_on() -> Result {
    let mut pair = Pair::settled(1200)?;
    assert!(pair.seen().into_iter().eq(1..=NEAREST));
    assert_eq!((pair.view.load.roots, pair.view.load.out), (1201, 1201 - ROOTS));
    // At the edge nothing comes and goes with every step.
    let revision = pair.view.revision;
    for tick in 0..90 {
        pair.put(pair.walker, Vec3::BACK * f64::from(515 + tick % 10));
        assert_eq!(pair.step(WHOLE, PART, &[])?, 0);
    }
    assert_eq!(pair.view.revision, revision);
    pair.put(pair.walker, Vec3::BACK * 1200.);
    pair.settle()?;
    assert!(pair.seen().into_iter().eq(1200 - NEAREST + 1..=1200));
    // What becomes a secret goes at once, although the host chooses again only later.
    pair.yard.world.insert(pair.parcels[1100], Tucked);
    pair.step(WHOLE, PART, &[])?;
    assert!(pair.local(pair.parcels[1100]).is_none());
    pair.yard.world.remove::<Tucked>(pair.parcels[1100]);
    // Whoever is put somewhere else sees at once what is there.
    pair.put(pair.walker, Vec3::ZERO);
    pair.step(WHOLE, PART, &[pair.walker])?;
    assert!(pair.local(pair.parcels[0]).is_some());
    pair.settle()?;
    assert!(pair.seen().into_iter().eq(1..=NEAREST));
    Ok(())
}

/// A crowd that has the same target would fill all places with its oldest.
#[test]
fn who_only_names_the_player_goes_by_distance() -> Result {
    let mut pair = Pair::new(1100)?;
    for i in 0..1100 {
        pair.yard.world.insert(pair.parcels[i], Inside(Some(pair.walker)));
        pair.put(pair.parcels[i], Vec3::BACK * (1100 - i) as f64);
    }
    let (other, monument) = (pair.yard.world.spawn_unnamed(), pair.yard.world.spawn_unnamed());
    let far = Transform::at(Vec3::BACK * 5000.);
    pair.yard.world.with(other, Stroller).with(other, Owner(3)).with(other, far);
    pair.yard.world.with(monument, Monument).with(monument, far);
    pair.settle()?;
    assert!(pair.local(other).is_some() && pair.local(monument).is_some());
    assert!(pair.local(pair.parcels[1099]).is_some() && pair.local(pair.parcels[0]).is_none());
    Ok(())
}

#[test]
fn of_too_many_roots_of_players_the_nearest_come_in() -> Result {
    let mut pair = Pair::new(1100)?;
    for i in 0..1100 {
        pair.yard.world.insert(pair.parcels[i], Owner(3));
        pair.put(pair.parcels[i], Vec3::BACK * (1100 - i) as f64);
    }
    pair.settle()?;
    assert!(pair.seen().into_iter().eq(1100 - NEAREST + 1..=1100));
    Ok(())
}

#[test]
fn who_has_lost_the_figure_still_sees_what_was_around_it() -> Result {
    let mut pair = Pair::new(1200)?;
    pair.put(pair.walker, Vec3::BACK * 1200.);
    pair.settle()?;
    assert!(pair.local(pair.parcels[1199]).is_some());
    pair.yard.world.despawn(pair.walker);
    pair.settle()?;
    assert!(pair.local(pair.parcels[1199]).is_some() && pair.local(pair.parcels[0]).is_none());
    Ok(())
}

#[test]
fn who_dies_far_from_where_nothing_had_to_wait_sees_what_is_there() -> Result {
    let mut pair = Pair::settled(1000)?;
    pair.put(pair.walker, Vec3::BACK * 1000.);
    pair.step(WHOLE, PART, &[])?;
    pair.yard.world.despawn(pair.walker);
    let near: Vec<_> = (0..100).map(|_| pair.parcel(1000.)).collect();
    pair.settle()?;
    assert!(near.iter().all(|&parcel| pair.local(parcel).is_some()));
    Ok(())
}

/// A new figure has the highest number of all its own roots.
#[test]
fn the_figure_comes_in_before_all_other_own_roots() -> Result {
    let mut pair = Pair::new(1100)?;
    pair.plan.predict::<Stroller, Label>(|_, _, _| {}, |_| Transform::default());
    for i in 0..1100 {
        pair.yard.world.insert(pair.parcels[i], Owner(2));
    }
    pair.settle()?;
    pair.yard.world.despawn(pair.walker);
    let walker = pair.yard.world.spawn_unnamed();
    pair.yard.world.with(walker, Stroller).with(walker, Owner(2)).with(walker, Transform::default());
    pair.settle()?;
    assert!(pair.local(walker).is_some());
    Ok(())
}

/// Not even half of what a busy link takes is for the own roots alone.
#[test]
fn many_own_roots_leave_a_part_of_the_samples_of_a_busy_link() -> Result {
    for waiting in [0, 2500, 4500, 9000] {
        let mut pair = Pair::new(300)?;
        for i in 0..300 {
            pair.yard.world.insert(pair.parcels[i], Owner(2));
        }
        let other = pair.yard.world.spawn_unnamed();
        pair.yard.world.with(other, Stroller).with(other, Owner(3)).with(other, Transform::default());
        pair.settle()?;
        let (mut seen, id) = (0, pair.id(other));
        for tick in 1..=60 {
            for root in pair.parcels.clone().into_iter().chain([other]) {
                pair.put(root, Vec3::RIGHT * f64::from(tick));
            }
            pair.step(WHOLE, PART, &[])?;
            if tick % 3 == 0 {
                let packets = pair.samples(waiting)?;
                assert!(packets.len() <= (8 - (2 * waiting / agentengine_net::DATAGRAM).min(6)), "{waiting}");
                seen += usize::from(packets.iter().any(|(ids, _)| ids.contains(&id)));
            }
        }
        assert_eq!(seen, 20, "with {waiting} bytes that wait");
    }
    Ok(())
}

/// Its child has to wait, and so the line of the child goes with the root, for which it is too much.
#[test]
fn a_root_that_grows_too_large_because_another_waits_goes_whole_later() -> Result {
    use crate::speak::{Spoken, SpokenLine};
    for owner in [0, 2] {
        let mut pair = Pair::settled(1)?;
        pair.plan.kinds[2].speech();
        let (root, child) = (pair.yard.world.spawn_unnamed(), pair.parcel(5.));
        pair.yard.world.with(root, Monument).with(root, Transform::default()).with(root, Owner(owner));
        pair.yard.world.insert(root, Bulk { words: [1; 16300] });
        let last = Spoken { line: "x".repeat(300), began: 0, until: 1000 };
        pair.yard.world.with(child, Animator::new("none")).with(child, SpokenLine { last, before: None });
        pair.yard.world.attach(child, Some(root))?;
        pair.write(child, 7);
        for _ in 0..4 {
            pair.step(WHOLE, PART, &[])?;
            assert_eq!(pair.view.load.large, None);
        }
        let copy = pair.local(root).unwrap();
        assert_eq!(pair.guest.game().world.get::<Bulk>(copy).unwrap().words[0], 1);
        assert_eq!(pair.word(child), Some(7));
        pair.settle()?;
    }
    Ok(())
}

#[test]
fn a_player_with_many_roots_keeps_neither_them_nor_others_waiting() -> Result {
    const OWN: usize = 160;
    let mut pair = Pair::new(OWN + 5)?;
    for i in 0..OWN {
        pair.yard.world.insert(pair.parcels[i], Owner(2));
    }
    let other = pair.yard.world.spawn_unnamed();
    pair.yard.world.with(other, Stroller).with(other, Owner(3)).with(other, Transform::default());
    pair.settle()?;
    let (mut last, mut sampled) = ([0; OWN], BTreeMap::new());
    for i in OWN..OWN + 5 {
        pair.write(pair.parcels[i], 7);
    }
    let start = pair.tick;
    for tick in 1..=240 {
        for i in 0..OWN {
            pair.write(pair.parcels[i], tick);
        }
        for root in pair.parcels.clone().into_iter().chain([other]) {
            pair.put(root, Vec3::RIGHT * f64::from(tick));
        }
        pair.step(WHOLE, PART, &[])?;
        for (last, &parcel) in last.iter_mut().zip(&pair.parcels) {
            if pair.word(parcel) == Some(tick) {
                *last = tick;
            }
            assert!(tick - *last <= 3, "one of its own has waited since tick {last} at {tick}");
        }
        if pair.tick.is_multiple_of(3) {
            for id in pair.samples(0)?.into_iter().flat_map(|(ids, _)| ids) {
                sampled.insert(id, pair.tick);
            }
        }
        for root in pair.parcels.iter().chain([&other]) {
            let last = sampled.get(&pair.id(*root)).copied().unwrap_or(start);
            assert!(pair.tick - last <= 12, "one stands still for {} ticks", pair.tick - last);
        }
    }
    assert!(pair.parcels[OWN..].iter().all(|&parcel| pair.word(parcel) == Some(7)));
    Ok(())
}

#[test]
fn a_large_thing_is_as_near_as_its_edge() -> Result {
    let mut pair = Pair::new(1100)?;
    let (small, large, part) = (pair.parcel(2000.), pair.parcel(2000.), pair.yard.world.spawn_unnamed());
    // Its model hangs on it as a part and ends 100 metres from the guest.
    let hall = Mesh::Box { size: vec3(10., 10., 1800.) };
    pair.yard.world.with(part, Transform::at(Vec3::BACK * -1000.)).with(part, hall);
    pair.yard.world.attach(part, Some(large))?;
    pair.settle()?;
    assert!(pair.local(small).is_none() && pair.local(large).is_some());
    Ok(())
}

#[cfg(all(feature = "physics", feature = "physics-flat"))]
#[test]
fn what_the_player_needs_comes_before_what_is_near() -> Result {
    use crate::physics::{Character, Character2, Joint, Joint2};
    let mut pair = Pair::new(2)?;
    let far: Vec<_> = (0..10).map(|_| pair.parcel(5000.)).collect();
    let [stood, stood_flat, held, held_flat, names, carried, nowhere, small, wide, follower] = far[..] else {
        unreachable!()
    };
    let monument = pair.yard.world.spawn_unnamed();
    let other = pair.yard.world.spawn_unnamed();
    let world = &mut pair.yard.world;
    world.with(pair.walker, Character { ground: Some(stood), ..Default::default() });
    world.with(pair.walker, Character2 { ground: Some(stood_flat), ..Default::default() });
    world.with(held, Joint { to: Some(pair.walker), ..Default::default() });
    world.with(held_flat, Joint2 { to: Some(pair.walker), ..Default::default() });
    world.with(pair.walker, Inside(Some(names)));
    world.attach(carried, Some(pair.walker))?;
    world.remove::<Transform>(nowhere);
    world.with(monument, Monument).with(monument, Transform::at(Vec3::BACK * 6000.));
    world.with(other, Stroller).with(other, Owner(3)).with(other, Transform::at(Vec3::BACK * 7000.));
    // Its size counts only when there are more roots than one guest sees.
    world.with(wide, Transform::at(Vec3::BACK * 4000.));
    // It names the player, but everybody could.
    world.with(follower, Transform::at(Vec3::BACK * 4500.)).with(follower, Inside(Some(pair.walker)));
    pair.step(WHOLE, PART, &[])?;
    let names = pair.view.names.clone();
    let order = |pair: &Pair, peer| {
        let mut eyes = Vec::new();
        crowd::look(&pair.objects, &pair.yard, peer, &mut eyes);
        crowd::order(&pair.objects, &pair.yard, &pair.plan, peer, &names, |_| false, &eyes)
    };
    let all: Vec<_> = order(&pair, 2).into_iter().map(|(entity, _)| entity).collect();
    let near = &pair.parcels;
    let linked = [stood, stood_flat, held, held_flat, far[4], carried];
    let wanted =
        [&[pair.walker][..], &linked, &[other, monument, nowhere, near[0], near[1], wide, follower, small]].concat();
    assert_eq!(all, wanted);
    // For somebody whose figure is not there yet the place of the map counts.
    let gate = pair.yard.world.spawn("gate");
    pair.yard.world.with(gate, Transform::at(Vec3::BACK * 4000.));
    let all = order(&pair, 9);
    assert_eq!((all.len(), all.last().map(|last| last.0)), (names.len(), Some(near[0])));
    Ok(())
}

/// 1,024 roots of which 400 move. The figures of the players are in every sample.
#[test]
fn behind_400_that_move_every_other_root_is_confirmed_within_two_seconds() -> Result {
    let mut pair = Pair::new(ROOTS - 2)?;
    let other = pair.yard.world.spawn_unnamed();
    pair.yard.world.with(other, Stroller).with(other, Owner(3)).with(other, Transform::default());
    pair.settle()?;
    let (start, end) = (pair.tick, pair.tick + 360);
    let players = [pair.walker, other].map(|walker| pair.id(walker));
    let moving: BTreeSet<_> = pair.parcels[..400].iter().map(|&parcel| pair.id(parcel)).collect();
    let mut last: BTreeMap<_, _> = pair.view.names.values().map(|&id| (id, start)).collect();
    assert_eq!(last.len(), ROOTS);
    let mut longest = [0; 3];
    while pair.tick < end {
        let x = Vec3::RIGHT * pair.tick as f64;
        for i in 0..400 {
            pair.put(pair.parcels[i], x + Vec3::BACK * i as f64);
        }
        pair.put(other, x);
        pair.put(pair.walker, x);
        assert_eq!(pair.step(WHOLE, PART, &[])?, 0);
        if !pair.tick.is_multiple_of(3) {
            continue;
        }
        let packets = pair.samples(0)?;
        assert!(packets.len() <= 8);
        for id in packets.into_iter().flat_map(|(ids, _)| ids) {
            last.insert(id, pair.tick);
        }
        for (id, &at) in &last {
            let kind = if players.contains(id) { 0 } else { 1 + usize::from(!moving.contains(id)) };
            longest[kind] = longest[kind].max(pair.tick - at);
        }
    }
    let [players, moving, still] = longest;
    eprintln!("a player every {players} ticks, one of 400 that move every {moving}, one that stands every {still}");
    assert!(players <= 3 && moving <= 18 && still <= 120, "{longest:?}");
    Ok(())
}

/// Nothing tells the host that a packet is lost, so the last place of what stops goes again.
#[test]
fn what_stops_stands_in_the_right_place_soon_even_with_loss() -> Result {
    let mut pair = Pair::settled(NEAREST)?;
    let (mut packets, mut wrong) = (0_u32, Vec::new());
    let stop = pair.tick + 60;
    for tick in pair.tick + 1..=stop + 240 {
        if tick <= stop {
            for i in 0..400 {
                pair.put(pair.parcels[i], Vec3::new(tick as f32, 0., i as f32));
            }
        }
        pair.step(WHOLE, PART, &[])?;
        if tick.is_multiple_of(3) {
            for (_, packet) in pair.samples(0)? {
                packets += 1;
                // Five in a hundred, without a pattern.
                if (packets.wrapping_mul(0x9e37_79b9) >> 16) % 100 >= 5 {
                    let world = &mut pair.guest.host.session.state.game.world;
                    pair.replica.sample(world, &pair.plan, (Tick(tick), false), &packet)?;
                }
            }
        }
        let is_wrong = |&&parcel: &&Entity| {
            pair.place(parcel) != pair.yard.world.get::<Transform>(parcel).map(|place| place.position)
        };
        wrong.push(pair.parcels.iter().filter(is_wrong).count());
    }
    let after = |ticks: usize| wrong[59 + ticks];
    eprintln!("wrong places after 0, 12, 24, 36, 120 and 240 ticks: {:?}", [0, 12, 24, 36, 120, 240].map(after));
    assert!(after(0) > 0 && after(15) <= 40 && after(24) == 0 && after(240) == 0);
    Ok(())
}

#[test]
fn the_host_hears_once_what_its_guests_miss_until_the_room_has_been_calm() -> Result {
    let plan = Plan::<Yard>::of()?;
    let mut watch = Watch::default();
    let mut look = |load: Load| -> Vec<String> {
        let faults = watch.look(&plan, &[(HOST, Load::default()), (3, load)]);
        assert!(faults.iter().all(|fault| agentengine_scene::is_warning(fault) && !fault.fix.is_empty()));
        faults.into_iter().map(|fault| fault.cause).collect()
    };
    let roots = |roots: usize| Load { roots, out: roots.saturating_sub(ROOTS), common: 1, ..Load::default() };
    assert!(look(roots(819)).is_empty());
    let [close] = &look(roots(820))[..] else { panic!("one warning at four fifths") };
    assert!(close.contains("player 3 sees 820 of at most 1024") && close.contains("`parcel`"), "{close}");
    let [out] = &look(roots(1030))[..] else { panic!("one warning when some are left out") };
    assert!(out.contains("farthest 6 are left out") && out.contains("`parcel`"), "{out}");
    // Around the limit and in a short pause it says nothing.
    for tick in 0..3 * PATIENCE {
        assert!(look(roots(if tick % 200 < 100 { 1030 } else { 400 })).is_empty());
    }
    for _ in 0..=PATIENCE {
        assert!(look(roots(511)).is_empty());
    }
    assert_eq!(look(roots(1030)).len(), 1);

    let changes = |bytes, since| Load { bytes, since, late: 4, heavy: 2, ..Load::default() };
    let [bytes] = &look(changes(FRAME * 4 / 5 + 1, 1))[..] else { panic!("one warning near a full frame") };
    assert!(bytes.contains("`monument`"), "{bytes}");
    assert!(look(changes(0, PATIENCE)).is_empty());
    let [late] = &look(changes(0, PATIENCE + 1))[..] else { panic!("one warning about what never comes") };
    assert!(late.contains("4 roots") && late.contains("`monument`"), "{late}");
    let large = Load { large: Some(2), ..Load::default() };
    assert_eq!((look(large).len(), look(large).len()), (1, 0));
    Ok(())
}

/// What a tick may hold and the header are one frame, and half of the queue is for everything else.
#[test]
fn the_space_of_a_tick_leaves_the_header_its_place() -> Result {
    assert_eq!(WHOLE + HEAD, FRAME);
    assert_eq!(Line::new(0, (BACKLOG / 2 - 7, 0)).free, 7);
    assert_eq!(Line::new(0, (BACKLOG, 0)).free, 0);
    assert_eq!(Line::new(0, (0, MESSAGES / 2)).free, 0);
    #[cfg(feature = "p2p")]
    assert!(Line::loading((0, 0)).waiting >= agentengine_net::DATAGRAM, "who loads gets small frames");
    let mut room = NetPlay::<Yard>::new(7, 2)?;
    room.step(1)?;
    fill(&mut room, 12)?;
    room.hold(HOST, "w")?;
    let mut most = 0;
    for free in (300..900).step_by(8) {
        let before = room.stats(2)?.reliable_to_guest;
        room.narrow(2, Some((0, free)))?.step(1)?;
        let bytes = (room.stats(2)?.reliable_to_guest - before) as usize;
        assert!(bytes <= free, "{bytes} bytes where {free} are free");
        most = most.max(bytes);
    }
    assert!(most > 800, "{most}");
    Ok(())
}

#[test]
fn in_a_small_space_the_own_come_first_then_what_waits_and_then_the_nearest() -> Result {
    let mut pair = Pair::settled(10)?;
    let own = pair.parcel(5000.);
    pair.yard.world.insert(own, Owner(2));
    // The oldest are the farthest.
    for i in 0..10 {
        pair.put(pair.parcels[i], Vec3::BACK * (10 - i) as f64);
    }
    pair.settle()?;
    for i in 0..10 {
        pair.write(pair.parcels[i], 1);
    }
    let next = |pair: &mut Pair, word| -> Result<Vec<usize>> {
        pair.step(ONE_LABEL, ONE_LABEL, &[])?;
        Ok((0..10).filter(|&i| pair.word(pair.parcels[i]) == Some(word)).collect())
    };
    assert_eq!(next(&mut pair, 1)?, [9]);
    assert_eq!(next(&mut pair, 1)?, [8, 9]);
    // The two do not fit into one tick, so the own one gives way once and then not again.
    pair.write(own, 2);
    assert_eq!((next(&mut pair, 1)?, pair.word(own)), (vec![7, 8, 9], None));
    for word in 2..10 {
        pair.write(own, word);
        assert_eq!((next(&mut pair, 1)?, pair.word(own)), (vec![7, 8, 9], Some(word)));
    }
    // What is new and near does not pass what has waited.
    pair.write(pair.parcels[9], 3);
    assert_eq!(next(&mut pair, 1)?, [6, 7, 8, 9]);
    Ok(())
}

/// Small ones could fill the queue again and again, and a large one would never find its space.
#[test]
fn nothing_small_takes_the_space_for_which_a_large_one_waits() -> Result {
    for owner in [0, 2] {
        let mut pair = Pair::new(1)?;
        let large = pair.parcels[0];
        pair.yard.world.insert(large, Owner(owner));
        pair.settle()?;
        pair.write(large, 1);
        assert_eq!(pair.step(300, 300, &[])?, 0);
        for _ in 0..5 {
            pair.parcel(1.);
            assert_eq!(pair.step(300, 300, &[])?, 0);
        }
        pair.step(ONE_LABEL, ONE_LABEL, &[])?;
        assert_eq!(pair.word(large), Some(1));
    }
    Ok(())
}

/// On a busy link only one tick in fifteen has a part for what waits.
#[test]
fn a_tick_without_a_part_does_not_use_up_the_turn_of_what_waits() -> Result {
    let mut pair = Pair::settled(1)?;
    let (own, other) = (pair.parcel(1.), pair.parcels[0]);
    pair.yard.world.insert(own, Owner(2));
    pair.settle()?;
    pair.write(other, 1);
    for (word, late) in [(1, 0), (2, 0), (3, ONE_LABEL)] {
        pair.write(own, word);
        pair.step(ONE_LABEL, late, &[])?;
    }
    assert_eq!((pair.word(own), pair.word(other)), (Some(2), Some(1)));
    Ok(())
}

/// The own roots go first in every tick, but not for ever.
#[test]
fn own_roots_that_always_change_leave_a_tick_to_what_has_waited_long() -> Result {
    for own_is_large in [false, true] {
        let mut pair = Pair::settled(50)?;
        let large = pair.yard.world.spawn_unnamed();
        pair.yard.world.with(large, Monument).with(large, Transform::default());
        let own = pair.parcel(1.);
        pair.yard.world.insert(own, Owner(2));
        pair.yard.world.insert(large, Owner(if own_is_large { 2 } else { 0 }));
        pair.settle()?;
        // One of them changes in every tick, the other once.
        let bulk = |pair: &mut Pair, word| {
            pair.yard.world.insert(large, Bulk { words: [word; 16300] });
        };
        let has = |pair: &Pair| Some(pair.guest.game().world.get::<Bulk>(pair.local(large)?)?.words[0]);
        let (mut late, mut last) = (0, 0);
        for tick in 1..=400 {
            if own_is_large || tick == 1 {
                bulk(&mut pair, tick);
            }
            if !own_is_large || tick == 1 {
                pair.write(own, tick);
            }
            if tick == 2 {
                for i in 0..50 {
                    pair.write(pair.parcels[i], 7);
                }
            }
            pair.step(WHOLE, PART, &[])?;
            let now = if own_is_large { has(&pair) } else { pair.word(own) };
            if now == Some(tick) {
                last = tick;
            } else {
                late += 1;
            }
            // Whoever waits for a tick keeps its place in the samples and its motor.
            assert!(tick - last <= 3, "the own root waits since tick {last}");
            assert!(!pair.view.is_behind_a_cut(pair.id(own)) && !pair.view.is_behind_a_cut(pair.id(large)));
            pair.put(own, Vec3::UP * f64::from(tick));
            let sampled = pair.samples(0)?;
            assert!(sampled[0].0.contains(&pair.id(own)));
        }
        let arrived = pair.parcels.iter().filter(|&&parcel| pair.word(parcel) == Some(7)).count();
        assert_eq!((pair.word(own).is_some(), has(&pair).is_some(), arrived), (true, true, 50));
        assert!(late <= 10, "the own root has waited in {late} ticks");
    }
    Ok(())
}

/// Its voice would come from the old place, for it gets no samples until the guest knows the cut.
#[test]
fn a_player_who_is_put_somewhere_else_does_not_stand_behind_what_has_waited_long() -> Result {
    let mut pair = Pair::new(950)?;
    // What it needs does not find space behind the others.
    let (own, other) = (pair.parcel(1.), pair.parcel(1.));
    pair.yard.world.insert(other, Owner(3));
    pair.yard.world.insert(own, Owner(2));
    pair.settle()?;
    for i in 0..950 {
        pair.write(pair.parcels[i], 1);
    }
    let busy = |pair: &mut Pair, tick: u32, cuts: &[Entity]| -> Result {
        pair.write(own, tick);
        pair.step(PART, if tick.is_multiple_of(15) { 2048 } else { 0 }, cuts)?;
        assert_eq!(pair.word(own), Some(tick));
        Ok(())
    };
    for tick in 1..=PATIENCE as u32 + 30 {
        busy(&mut pair, tick, &[])?;
    }
    assert!(pair.view.load.bytes > 300_000 && pair.view.load.since > PATIENCE);
    pair.put(other, Vec3::RIGHT * 100.);
    pair.write(other, 9);
    pair.step(0, 0, &[other])?;
    assert!(pair.view.is_behind_a_cut(pair.id(other)));
    for tick in 1..=15 {
        busy(&mut pair, 1000 + tick, &[])?;
    }
    assert!(!pair.view.is_behind_a_cut(pair.id(other)), "it still waits");
    assert_eq!(pair.place(other), Some(Vec3::RIGHT * 100.));
    Ok(())
}

#[test]
fn what_has_waited_takes_only_its_part_of_a_tick() -> Result {
    let mut pair = Pair::settled(100)?;
    for i in 0..100 {
        pair.write(pair.parcels[i], 1);
    }
    assert!(pair.step(ONE_LABEL, 0, &[])? > 0);
    assert_eq!(pair.step(WHOLE, 0, &[])?, 0);
    // There is space for all that waits, so it does not hold up what is new.
    let new = pair.parcel(1.);
    pair.step(WHOLE, 0, &[])?;
    assert!(pair.local(new).is_some());
    let bytes = pair.step(WHOLE, PART, &[])?;
    assert!(PART / 2 < bytes && bytes <= PART, "{bytes}");
    // The space is for removals as well.
    for i in 60..100 {
        pair.yard.world.despawn(pair.parcels[i]);
    }
    assert_eq!(pair.step(ONE_LABEL, ONE_LABEL, &[])?, 40 * 9);
    Ok(())
}

/// Below the limits the order is as old as the network: the own roots, and then by age and number.
#[test]
fn where_all_fit_nothing_goes_ahead_in_a_sample() -> Result {
    let mut pair = Pair::settled(5)?;
    pair.samples(0)?;
    for root in [pair.walker].into_iter().chain(pair.parcels.clone()) {
        pair.put(root, Vec3::UP);
    }
    pair.step(WHOLE, PART, &[])?;
    let wanted: Vec<_> = [pair.walker].iter().chain(&pair.parcels).map(|&root| pair.id(root)).collect();
    let [(ids, _)] = &pair.samples(0)?[..] else { panic!("one packet") };
    assert_eq!(ids, &wanted);
    Ok(())
}

/// The host counts what a slow link has yet to take.
#[test]
fn a_long_way_with_large_changes_in_every_tick_throws_nobody_out() -> Result {
    let far = Network { to_guest: Conditions { delay_ms: 400, ..Conditions::default() }, ..Network::default() };
    let mut room = NetPlay::<Yard>::with(7, 2, far)?;
    room.step(1)?;
    fill(&mut room, 152)?;
    room.hold(HOST, "w")?.step(240)?.release(HOST, "w")?.step(240)?;
    let labels = room.peer(HOST)?.game().labels();
    assert_eq!((labels.len(), room.peer(2)?.game().labels()), (150, labels.clone()));
    walks_later(&mut room)
}
fn walks_later(room: &mut NetPlay<Yard>) -> Result {
    let place = |room: &NetPlay<Yard>| {
        let yard = room.peer(HOST).unwrap().game();
        yard.world.get::<Transform>(yard.walker(2).unwrap()).unwrap().position.x
    };
    let before = place(room);
    room.hold(2, "right")?.step(60)?;
    assert!(place(room) > before);
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn the_box_of_a_root_has_its_collider_and_not_the_roots_that_hang_on_it() -> Result {
    use crate::physics::Collider;
    let mut world = World::new();
    let [root, part, other] = [0; 3].map(|_| world.spawn_unnamed());
    world.with(root, Collider { offset: Vec3::UP, ..Collider::cuboid(Vec3::new(2., 2., 2.)) });
    world.with(part, Transform::at(Vec3::RIGHT * 5.)).with(part, Collider::cuboid(Vec3::new(2., 2., 2.)));
    world.with(other, Transform::at(Vec3::LEFT * 90.)).with(other, Collider::cuboid(Vec3::new(2., 2., 2.)));
    world.attach(part, Some(root))?;
    world.attach(other, Some(root))?;
    let library = Play::<Yard>::new(7)?;
    let size = crowd::size(&world, &library.host.session.base().library, root, |e| e == other);
    assert_eq!((size.position, size.end()), (Vec3::new(-1., -1., -1.), Vec3::new(6., 2., 1.)));
    Ok(())
}

/// How many ticks a guest on a free link waits for the rest of a world that does not fit into its baseline. It loads for
/// some ticks before, and in one tick after that a datagram waits.
#[cfg(feature = "p2p")]
fn ticks_for_the_rest(loading: u64, held_up: Option<u64>) -> Result<u64> {
    let mut host = Play::<Yard>::new(7)?;
    let world = &mut host.game_mut().world;
    for i in 0..400 {
        let parcel = world.spawn_unnamed();
        world.with(parcel, Parcel).with(parcel, Transform::at(Vec3::BACK * f64::from(i)));
        world.insert(parcel, Label { words: [i; 100] });
    }
    let mut authority = Authority::new(&host.host.session)?;
    authority.step(&mut host.host)?;
    authority.reserve(2, Who(2))?;
    authority.outgoing(&host.host.session, 2, true)?;
    for _ in 0..loading {
        authority.step(&mut host.host)?;
        authority.outgoing_on(&host.host.session, 2, false, Line::loading((0, 0)))?;
    }
    authority.activate(2, host.host.session.tick.next())?;
    for n in 1..=1200 {
        authority.step(&mut host.host)?;
        let now = host.host.session.tick.0;
        let waiting = if held_up == Some(now) { agentengine_net::DATAGRAM } else { 0 };
        authority.outgoing_on(&host.host.session, 2, false, Line::new(waiting, (0, 0)))?;
        if authority.players[&2].missing().0 == 0 {
            return Ok(n);
        }
    }
    Err(Fault::new("the rest of the world never came"))
}

/// The host says of everybody who loads that a datagram waits, and that is no slow link.
#[cfg(feature = "p2p")]
#[test]
fn who_has_loaded_gets_the_rest_of_a_large_world_at_once() -> Result {
    let ticks = ticks_for_the_rest(0, None)?;
    assert!((10..30).contains(&ticks), "{ticks}");
    assert_eq!(ticks_for_the_rest(92, None)?, ticks);
    Ok(())
}

#[cfg(feature = "p2p")]
#[test]
fn one_datagram_that_waits_for_a_tick_holds_up_the_rest_of_a_world_for_that_tick_only() -> Result {
    let ticks = ticks_for_the_rest(0, None)?;
    // In every third tick there is a sample, and then the host looks at the link.
    for now in 4..=6 {
        let held_up = ticks_for_the_rest(0, Some(now))?;
        assert!((ticks..=ticks + 1).contains(&held_up), "{held_up} ticks in place of {ticks}");
    }
    Ok(())
}
