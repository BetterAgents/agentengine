//! Rooms with more to see than fits. What lies far away may come later or not at all, but nobody loses their place.
use super::*;
use crate::net::replicate::ROOTS;

#[derive(Clone, Default, Reflect, Component)]
struct Walker;
#[derive(Clone, Default, Reflect, Component)]
struct Parcel;
message! {
    #[derive(Clone, PartialEq, Reflect, Component)]
    struct Label { words: [u32; 100] }
}

const KEYS: [&str; 5] = ["n", "m", "w", "o", "right"];
const ONE: u8 = 1;
const MANY: u8 = 2;
const WRITE_ALL: u8 = 3;
const WRITE_ONE: u8 = 4;
const WALK: u8 = 5;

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
        self.world.all::<Walker>().map(|(e, _)| e).find(|&e| self.world.get::<Owner>(e) == Some(&Owner(peer)))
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
        types.add::<Walker>().add::<Parcel>().add::<Label>().add::<Owner>();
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
                    self.world.with(walker, Walker).with(walker, Owner(id)).with(walker, Transform::default());
                }
                Order::Key(_, key @ (ONE | MANY)) => {
                    for _ in 0..if key == ONE { 1 } else { 50 } {
                        let at = Vec3::BACK * self.parcels().len() as f32;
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
                Order::Key(..) => {}
            }
        }
    }
}

impl Multiplayer for Yard {
    type Input = u8;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Walker>().sample::<Transform>();
        plan.entity::<Parcel>().on_change::<Label>().sample::<Transform>();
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
    assert!(labels.len() * 400 > agentengine_net::stream::FRAME);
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
    let folder = tempfile::tempdir()?;
    let mut host = Room::<Yard>::host_in(folder.path(), 7, None, Route::local(), true)?;
    hold(&mut host, "n", 1)?;
    let pass = super::live::ticket(&mut host)?;
    let mut join = Room::<Yard>::join_in(folder.path(), None, Route::local(), &pass)?;
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).ok())
    })?;
    // Three baselines and what catches up with each of them last for fewer ticks.
    hold(&mut host, "o", 600)?;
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
    })
}
