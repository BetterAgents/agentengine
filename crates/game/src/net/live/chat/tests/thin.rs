//! Whole rooms over a link that is too thin: a host that speaks and shows 200 roots that move, one guest, and a relay
//! on this computer between them.
use super::*;
use crate::net::{Audience, Owner, Plan, Room, tests::live::ticket};
use crate::prelude::*;
use agentengine_net::peer::Invitation;
use relay::{Link, Relay};
use std::net::Ipv6Addr;
use std::sync::atomic::Ordering::Relaxed;
use std::{
    collections::BTreeMap,
    thread,
    time::{Duration, Instant},
};

#[path = "../../../../../../net/src/peer/tests/relay.rs"]
mod relay;

const STALLS: usize = 200;
const TICK: Duration = Duration::from_nanos(1_000_000_000 / Tick::RATE as u64);

#[derive(Clone, Default, Reflect, Component)]
struct Stall;
#[derive(Clone, Default, Reflect, Component)]
struct Visitor;
crate::net::message! {
    #[derive(Clone, PartialEq, Reflect, Component)]
    struct Goods { words: [u32; 100] }
}
crate::net::message! { struct Bell { tick: u64 } }

/// Every tick the host moves all stalls. While it holds `w`, it writes on all of them, which is 84 kB. While it holds
/// `c`, one stall closes and another one opens.
#[derive(Clone, Reflect)]
struct Fair {
    world: World,
    /// The bells that this guest has heard, by the tick of the host.
    bells: Vec<u64>,
}
#[derive(Clone, Reflect)]
enum Order {
    Nothing,
    Join(PeerId),
    Write,
    Change,
}
impl Fair {
    fn open(&mut self, z: f64) {
        let stall = self.world.spawn_unnamed();
        self.world.with(stall, Stall).with(stall, Transform::at(Vec3::BACK * z)).with(stall, Goods { words: [0; 100] });
    }
    fn stalls(&self) -> Vec<Entity> {
        self.world.all::<Stall>().map(|(e, _)| e).collect()
    }
    fn goods(&self) -> Vec<u32> {
        let mut all: Vec<_> = self.world.all::<Goods>().map(|(_, goods)| goods.words[0]).collect();
        all.sort_unstable();
        all
    }
}
impl Game for Fair {
    const NAME: &str = "fair";
    type Command = Order;
    fn settings(settings: &mut Settings) {
        settings.voice.on = true;
        settings.voice.from = Some(|| Ok(Box::new(crate::voice::Tone::new(242., 0.6)?)));
    }
    fn types(types: &mut Types) {
        types.add::<Stall>().add::<Visitor>().add::<Goods>().add::<Owner>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut fair = Self::replica(start, HOST)?;
        (0..STALLS).for_each(|i| fair.open(i as f64));
        Ok(fair)
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Order>) {
        let tick = step.tick.0;
        for stall in self.stalls() {
            self.world.get_mut::<Transform>(stall).unwrap().position.x = tick as f32;
        }
        for command in step.commands {
            match *command {
                Order::Nothing => {}
                Order::Join(id) => {
                    let visitor = self.world.spawn_unnamed();
                    self.world.with(visitor, Visitor).with(visitor, Owner(id)).with(visitor, Transform::default());
                }
                Order::Write => {
                    for (i, stall) in self.stalls().into_iter().enumerate() {
                        self.world.insert(stall, Goods { words: [tick as u32 * 1000 + i as u32; 100] });
                    }
                }
                Order::Change => {
                    self.world.despawn(self.stalls()[0]);
                    self.open(tick as f64);
                }
            }
        }
        if tick.is_multiple_of(Tick::RATE.into()) {
            step.event(Audience::All, Bell { tick });
        }
    }
}
impl Multiplayer for Fair {
    type Input = u8;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Visitor>().sample::<Transform>();
        plan.entity::<Stall>().on_change::<Goods>().sample::<Transform>();
        plan.event::<Bell>(|fair, bell| fair.bells.push(bell.tick));
    }
    fn input(&self, _: PeerId, c: &Controls) -> u8 {
        ["w", "c"].iter().position(|key| c.held(key)).map_or(0, |i| 1 + i as u8)
    }
    fn joined(id: PeerId) -> Option<Order> {
        Some(Order::Join(id))
    }
    fn command(_: PeerId, key: u8) -> Order {
        [Order::Nothing, Order::Write, Order::Change][usize::from(key.min(2))].clone()
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world(), bells: Vec::new() })
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

#[derive(Default)]
struct Report {
    /// Age in ms on arrival. A view goes the way of speech.
    views: Vec<f64>,
    bells: Vec<f64>,
    /// The age of the oldest bell that has not come.
    missing: f64,
    /// The longest time without a new view.
    gap: f64,
    lost: f64,
    /// To the guest, in kbit/s: all, and what the relay took in.
    rate: f64,
    out: Option<String>,
}

struct Pair {
    host: Room<Fair>,
    guest: Room<Fair>,
    relay: Relay,
    /// When the host began each tick.
    ticks: BTreeMap<u64, Instant>,
    next: Instant,
}
impl Pair {
    fn open(home: &std::path::Path, rate: Option<f64>) -> Result<Self> {
        let link = Link { rate, buffer: Duration::from_millis(100), delay: Duration::from_millis(30), loss: 0. };
        let mut host = Room::<Fair>::host_in(home.join("host"), 7, None, Route::local(), true)?;
        let pass = ticket(&mut host)?;
        let address = pass.text().rsplit("lan:").next().unwrap().to_owned();
        let relay = Relay::new(address.parse().unwrap(), link).map_err(|e| Fault::new(e.to_string()))?;
        let pass = Invitation::parse(&pass.text().replace(&address, &relay.address.to_string()))?;
        let mut join = Room::<Fair>::join_in(home.join("guest"), None, Route::Lan(Ipv6Addr::LOCALHOST.into()), &pass)?;
        let mut next = Instant::now();
        let limit = next + Duration::from_secs(30);
        let guest = loop {
            host.step()?;
            if let Some(guest) = join.poll()? {
                break guest;
            }
            assert!(Instant::now() < limit, "the guest never came in");
            next += TICK;
            thread::sleep(next.saturating_duration_since(Instant::now()));
        };
        let mut pair = Self { host, guest, relay, ticks: BTreeMap::new(), next: Instant::now() };
        while !(granted(&pair.guest, HOST) && pair.guest.game().stalls().len() == STALLS) {
            assert!(Instant::now() < limit, "the guest never had it all");
            pair.tick()?;
        }
        start(&mut pair.host);
        Ok(pair)
    }
    /// Both in real time. A computer that is late makes up for it.
    fn tick(&mut self) -> Result {
        self.ticks.insert(self.host.tick().0 + 1, Instant::now());
        self.host.step().map_err(|f| Fault::new(format!("host: {}", f.cause)))?;
        self.guest.step().map_err(|f| Fault::new(format!("guest: {}", f.cause)))?;
        while let Some(change) = self.host.connection.change() {
            if let crate::net::Change::Left { reason, .. } = change {
                let cause = reason.map_or("no reason".into(), |fault| fault.cause);
                return Err(Fault::new(format!("the host sent the guest away: {cause}")));
            }
        }
        self.next += TICK;
        thread::sleep(self.next.saturating_duration_since(Instant::now()));
        Ok(())
    }
    fn play(&mut self, key: Option<&str>, seconds: u64) -> Result<Report> {
        let mut report = Report::default();
        let age = |ticks: &BTreeMap<u64, Instant>, tick: u64| ticks[&tick].elapsed().as_secs_f64() * 1e3;
        let voice = |pair: &Self| -> Result<[u64; 3]> {
            let (host, guest) = (pair.host.connection.stats(2)?.route, pair.guest.connection.stats(HOST)?.route);
            Ok([host.voice_sent, host.voice_dropped, guest.voice_received])
        };
        if let Some(key) = key {
            self.host.key(key, true)?;
        }
        let (from, first) = (self.host.tick().0, voice(self)?);
        let bytes = self.relay.counts[1].bytes.load(Relaxed);
        let (mut heard, mut shown, start) = (self.guest.game().bells.len(), 0, Instant::now());
        let mut last = start;
        while start.elapsed().as_secs() < seconds {
            if let Err(fault) = self.tick() {
                report.out = Some(format!("{:.1} s, {}", start.elapsed().as_secs_f64(), fault.cause));
                break;
            }
            for &bell in &self.guest.game().bells[heard..] {
                if bell > from {
                    report.bells.push(age(&self.ticks, bell));
                }
            }
            heard = self.guest.game().bells.len();
            let confirmed = self.guest.connection.stats(HOST)?.confirmed.0;
            if confirmed > shown.max(from) {
                shown = confirmed;
                report.views.push(age(&self.ticks, confirmed));
                report.gap = report.gap.max(last.elapsed().as_secs_f64() * 1e3);
                last = Instant::now();
            }
        }
        report.gap = report.gap.max(last.elapsed().as_secs_f64() * 1e3);
        let rate = u64::from(Tick::RATE);
        let next = self.guest.game().bells.last().map_or(0, |bell| bell + rate).max((from / rate + 1) * rate);
        report.missing = if next <= self.host.tick().0 { age(&self.ticks, next) } else { 0. };
        // Whoever is out has no numbers.
        let now = voice(self).unwrap_or(first);
        let [sent, dropped, came] = std::array::from_fn(|i| (now[i] - first[i]) as f64);
        report.lost = 100. * (1. - came / (sent + dropped).max(1.));
        let bytes = self.relay.counts[1].bytes.load(Relaxed) - bytes;
        report.rate = bytes as f64 * 0.008 / start.elapsed().as_secs_f64();
        if let Some(key) = key {
            self.host.key(key, false)?;
        }
        Ok(report)
    }
}

fn part(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(((values.len() as f64 - 1.) * share).round() as usize).copied().unwrap_or(f64::NAN)
}

/// 84 kB of changes in every tick, far more than the line takes at once.
#[test]
fn a_burst_on_a_good_line_throws_nobody_out() -> Result {
    let folder = tempfile::tempdir()?;
    let mut pair = Pair::open(folder.path(), None)?;
    let report = pair.play(Some("w"), 2)?;
    assert_eq!(report.out, None);
    assert!(!report.views.is_empty());
    let goods = pair.host.game().goods();
    let limit = Instant::now() + Duration::from_secs(12);
    while pair.guest.game().goods() != goods {
        assert!(Instant::now() < limit, "the last state never came");
        pair.tick()?;
    }
    Ok(())
}

#[test]
#[ignore = "a table for people, run it with --nocapture on a quiet computer"]
fn a_table_of_rooms_on_thin_links() -> Result {
    let seconds = std::env::var("THIN_SECONDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
    let rates = [Some(300_000.), Some(600_000.), Some(1_300_000.), None];
    let mut cases: Vec<_> = rates.iter().flat_map(|&rate| [(rate, None), (rate, Some("w"))]).collect();
    cases.extend([(Some(600_000.), Some("c")), (Some(1_300_000.), Some("c"))]);
    println!("kbit/s key | speech lost % | view ms 50% 99% gap | event ms 50% most missing | kbit/s | out");
    thread::scope(|scope| {
        let run = |(rate, key): (Option<f64>, Option<&str>)| -> Result<String> {
            let folder = tempfile::tempdir()?;
            let mut r = Pair::open(folder.path(), rate)?.play(key, seconds)?;
            Ok(format!(
                "{} {} | {:.1} | {:.0} {:.0} {:.0} | {} {:.0} {:.0} {:.0} | {:.0} | {}",
                rate.map_or("free".into(), |rate| format!("{:.0}", rate / 1000.)),
                key.unwrap_or("-"),
                r.lost,
                part(&mut r.views, 0.5),
                part(&mut r.views, 0.99),
                r.gap,
                r.bells.len(),
                part(&mut r.bells, 0.5),
                part(&mut r.bells, 1.),
                r.missing,
                r.rate,
                r.out.as_deref().unwrap_or("nobody"),
            ))
        };
        let all: Vec<_> = cases.into_iter().map(|case| scope.spawn(move || run(case))).collect();
        for one in all {
            match one.join() {
                Ok(line) => println!("{}", line.unwrap_or_else(|f| f.cause)),
                Err(_) => println!("one room failed"),
            }
        }
    });
    Ok(())
}
