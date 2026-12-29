use crate::{
    Air, Frame, Listener, LowPass, Place, Source, Spatial, Tap,
    air::{Falloff, Shared},
    db_to_linear,
    dsp::{Coeff, Filter},
    respond::Unit,
    source::{Cursor, OFFLINE_BLOCK},
    tap::Monitor,
};
use agentengine_core::{Fault, Result, Vec3};
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

mod room;
#[cfg(test)]
mod tests;
mod transport;
use room::Slot;
use transport::{Delay, Pitch, When};

/// Maximum number of voices sounding or waiting together, including both sides of a transition.
pub const VOICES: usize = 256;
const COMMANDS: usize = 1024;
const BLOCK: usize = 512;
/// Include both sides of each fade, their successors and units awaiting collection.
const RESPONSES: usize = 8;
pub const BUSES: usize = 16;
/// How many places can answer at once.
pub const ROOMS: usize = 2;
/// Blocks in which a place falls silent before another takes over.
const LEAVE: usize = 12;

/// When another player gets to a place in its source, to the sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// The other player. When it is gone, the moment is now.
    pub id: u32,
    /// Seconds in the source, as [`Playback::position`] has them. A loop comes back to them.
    pub seconds: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Player {
    /// Concurrent plays with the same id share controls and a voice limit.
    pub id: u32,
    pub polyphony: usize,
    /// Per-play offset in seconds. Updates leave running voices in place.
    pub start_seconds: Option<f64>,
    /// Delay before the first sample, in seconds from 0 to 10. Counts down
    /// after [`Self::at`] is reached. Updates leave a running delay alone.
    pub after: f32,
    pub volume_db: f32,
    pub pitch: f32,
    pub bus: usize,
    pub spatial: Option<Spatial>,
    /// Seconds that a change of the volume takes. 0 is as fast as it goes without a click.
    pub glide: f32,
    /// What lies in between at the start. [`Playback::set_air`] changes it, and an update does not.
    pub air: Air,
    /// When it begins. Without it: with the next block.
    pub at: Option<Moment>,
}
impl Default for Player {
    fn default() -> Self {
        Self {
            id: 0,
            polyphony: 1,
            start_seconds: None,
            after: 0.,
            volume_db: 0.,
            pitch: 1.,
            bus: 0,
            spatial: None,
            glide: 0.,
            air: Air::default(),
            at: None,
        }
    }
}

/// Makes a bus quieter while another one is loud, such as the music under speech.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Duck {
    /// The other bus. It has a higher index.
    pub by: usize,
    /// From this level on the bus is as quiet as it gets. From half of it on it begins to give way.
    pub threshold_db: f32,
    /// How much quieter, below 0.
    pub depth_db: f32,
    /// Seconds to give way, and to come back.
    pub attack: f32,
    pub release: f32,
}
impl Default for Duck {
    fn default() -> Self {
        Self { by: BUSES - 1, threshold_db: -26., depth_db: -9., attack: 0.08, release: 0.9 }
    }
}
impl Duck {
    fn good(&self, own: usize) -> bool {
        let time = |seconds: f32| (0.001..=60.).contains(&seconds);
        (own + 1..BUSES).contains(&self.by)
            && (-90. ..=20.).contains(&self.threshold_db)
            && (-90. ..=0.).contains(&self.depth_db)
            && time(self.attack)
            && time(self.release)
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Bus {
    pub volume_db: f32,
    pub mute: bool,
    /// Destination must have a lower index. Zero is master.
    pub send: usize,
    pub filter: Option<LowPass>,
    pub duck: [Option<Duck>; 2],
}

/// Shared once per voice. A looping cursor can be at zero long after the
/// start gate opened, so position alone cannot describe a reservation.
struct Progress {
    id: u32,
    /// Cleared after the callback has applied the play and published its fades.
    queued: AtomicBool,
    waiting: AtomicBool,
    /// A start scheduled for this block can time commands for the next one,
    /// even while the play is still waiting for its first rendered sample.
    clock_ready: AtomicBool,
    stopping: AtomicBool,
    /// Latest stop at the exact start gate while the play was still waiting.
    cancel_on: AtomicU64,
    position: AtomicU64,
}

#[derive(Clone)]
pub struct Playback {
    progress: Arc<Progress>,
    air: Arc<Shared>,
    duration: f64,
}
impl Playback {
    /// Source length at the original pitch in seconds, or infinity for live input.
    pub fn duration(&self) -> f64 {
        self.duration
    }
    pub fn playing(&self) -> bool {
        self.progress.position.load(Ordering::Relaxed) != u64::MAX
    }
    /// Whether this play still waits for its start moment. A propagation
    /// delay after the moment does not extend the wait.
    pub fn waiting(&self) -> bool {
        self.progress.waiting.load(Ordering::Acquire) && self.playing()
    }
    pub fn position(&self) -> Option<f64> {
        let bits = self.progress.position.load(Ordering::Relaxed);
        (bits != u64::MAX).then(|| f64::from_bits(bits))
    }
    /// What lies between this play and the ear from now on. It takes no command, so it can change
    /// for each sound in each picture. Pitch glides over 1024 frames.
    /// Gains and filters glide over 512 frames unless the player requests a longer volume glide.
    /// Restores the player's own falloff after [`Self::set_air_with_falloff`].
    /// Out-of-range values leave the previous settings in place.
    pub fn set_air(&self, air: Air) {
        if air.good() {
            self.air.store(air.for_mixer(), None);
        }
    }

    /// Like [`Self::set_air`], also overriding this play's spatial unit size,
    /// maximum distance and maximum dB. Useful when a flat camera zooms.
    /// Other spatial settings, including position, stay with the player.
    pub fn set_air_with_falloff(&self, air: Air, spatial: Spatial) {
        let Spatial { unit_size, max_distance, max_db, .. } = spatial;
        if air.good() && unit_size.is_finite() && unit_size > 0. && max_distance.is_finite() && valid_volume(max_db) {
            self.air.store(air.for_mixer(), Some(Falloff { unit_size, max_distance, max_db }));
        }
    }
}

enum Command {
    Play(Box<Voice>),
    Update(Player),
    Stop(u32, Stop),
    Turn(usize, Vec3),
    Room(usize, Option<Box<Unit>>),
    Pause(u32, bool),
    Seek(u32, f64),
    Listen(Listener),
    Bus(usize, Bus),
}

/// What the callback is done with. It is destroyed on the other side.
enum Spent {
    Voice(Box<Voice>),
    Room(Box<Unit>),
}

/// Two plays of one player can reach the same source time in different blocks.
#[derive(Clone, Copy, PartialEq)]
struct Gate {
    at: Moment,
    clock: u64,
}

#[derive(Clone, Copy)]
struct Stop {
    when: Option<When>,
    gate: Option<Gate>,
    fade: f32,
    serial: u64,
    replacing: bool,
}

impl Stop {
    fn immediate(self) -> bool {
        self.when.is_none() || matches!(self.when, Some(When::After(delay)) if delay.0 == 0.)
    }
}

struct StopPlan<'a> {
    ids: &'a [u32],
    command: Stop,
    at_start: BTreeSet<u64>,
}

/// What the controller must account for until this play is drained.
enum Pending {
    Ordinary,
    /// An ordinary retrigger can spare an older play if a newer one
    /// ends naturally. The exact overlap of this ID is not yet known.
    Retrigger,
    /// An immediate member of a timed group still needs its first block.
    Stem,
}

/// One entry per outstanding play, including those still in the command
/// queue. Only the controller writes stop requests, in publication order.
struct Reservation {
    progress: Arc<Progress>,
    serial: u64,
    start: Option<Gate>,
    stop: Option<Gate>,
    empty: bool,
    cancelled: bool,
    pending: Pending,
    /// A stop or an ordinary retrigger can move this play to the front
    /// of the eviction order during a render.
    may_fade: bool,
    /// A queued play may already have claimed this physical slot.
    at_risk: bool,
}

impl Reservation {
    fn present(&self) -> bool {
        self.progress.position.load(Ordering::Relaxed) != u64::MAX
    }

    fn fading(&self) -> bool {
        self.cancelled || self.progress.stopping.load(Ordering::Acquire)
    }

    fn live(&self) -> bool {
        !self.fading() && self.present()
    }

    fn waiting(&self) -> Option<Gate> {
        self.start.filter(|_| self.progress.waiting.load(Ordering::Acquire))
    }

    fn queued_stem(&self) -> bool {
        matches!(self.pending, Pending::Stem) && self.progress.queued.load(Ordering::Acquire)
    }

    fn gates(&self) -> impl Iterator<Item = Gate> {
        [self.waiting(), self.stop].into_iter().flatten()
    }
}

/// A timed play carries the decisions admission relied on. A gate can open
/// or a clock can start fading between publication and the next drain.
#[derive(Default)]
struct Plan {
    /// None leaves an ordinary ID's polyphony to the callback.
    fade: Option<Vec<u64>>,
    /// Shared by the group only where it can reach the physical voice limit.
    keep: Option<Arc<BTreeSet<u64>>>,
}

/// The producer chooses the clock and reserves the overlap before publishing
/// a group. The mixer receives the same play serials in the commands.
struct Admission {
    plays: Vec<Reservation>,
    serial: u64,
    /// A gate may precede its clock in the same command drain.
    expected: BTreeMap<u32, u64>,
}

/// Single producer. Resources returned by the callback are destroyed here.
pub struct Controller {
    queue: Option<Producer<Command>>,
    returned: Consumer<Spent>,
    outstanding: usize,
    admission: Admission,
    responses: usize,
    monitor: Arc<Monitor>,
    stats: [Option<(f32, bool)>; ROOMS],
    rooms: [Option<(Place, u32)>; ROOMS],
}

fn full() -> Fault {
    Fault::new("Audio command queue full").fix("Retry next frame")
}
fn busy() -> Fault {
    Fault::new("audio voices are still reserved by earlier commands")
        .fix("retry the whole group after the mixer advances")
}
fn closed() -> Fault {
    Fault::new("the audio mixer has closed").fix("create a new mixer and use its controller")
}
fn validate(p: Player) -> Result<()> {
    if p.bus >= BUSES
        || p.polyphony == 0
        || p.start_seconds.is_some_and(|t| !t.is_finite() || t < 0.)
        || !(0. ..=10.).contains(&p.after)
        || !p.pitch.is_finite()
        || p.pitch <= 0.
        || !valid_volume(p.volume_db)
        || !(0. ..=600.).contains(&p.glide)
        || !p.air.good()
        || p.at.is_some_and(|at| !valid_moment(at))
        || p.spatial.is_some_and(|s| {
            !s.position.is_finite()
                || !s.cutoff_hz.is_finite()
                || !s.filter_db.is_finite()
                || s.filter_db > 0.
                || !s.panning_strength.is_finite()
                || !s.max_distance.is_finite()
                || !s.unit_size.is_finite()
                || s.unit_size <= 0.
                || !valid_volume(s.max_db)
        })
    {
        return Err(Fault::new("Invalid audio player settings")
            .fix("check the bus, pitch, volume, position, air and start times of the player"));
    }
    Ok(())
}

fn validate_stop(at: Option<Moment>, fade: f32) -> Result<()> {
    if !(0. ..=600.).contains(&fade) || at.is_some_and(|at| !valid_moment(at)) {
        return Err(Fault::new("Invalid time to stop").fix("give a finite moment and a fade from 0 to 600 seconds"));
    }
    Ok(())
}

fn valid_moment(at: Moment) -> bool {
    at.seconds.is_finite() && at.seconds >= 0.
}

fn valid_volume(v: f32) -> bool {
    v <= 80.
}

impl Admission {
    fn collect(&mut self, retired: bool) {
        if retired {
            self.plays.retain(Reservation::present);
        }
        self.expected.retain(|_, clock| {
            self.plays.iter().any(|play| play.live() && play.gates().any(|gate| gate.clock == *clock))
        });
    }

    fn serial(&mut self) -> u64 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }

    fn identify(&mut self, voice: &mut Voice) {
        let expected = if voice.player.at.is_none() { self.expected.remove(&voice.player.id) } else { None };
        voice.serial = expected.unwrap_or_else(|| self.serial());
    }

    /// A previously queued play may still retire the clock we would choose.
    /// Once those commands have drained their actual survivors are known.
    fn settled(&self, outgoing: &[u32], clock: u64) -> bool {
        let overflow = self.plays.len() > VOICES;
        if !overflow && outgoing.is_empty() {
            return true;
        }
        !self.plays.iter().any(|p| {
            let id = p.progress.id;
            overflow && p.at_risk && (clock == p.serial || outgoing.contains(&id))
                || matches!(p.pending, Pending::Retrigger)
                    && outgoing.contains(&id)
                    && p.progress.queued.load(Ordering::Acquire)
        })
    }

    /// At a full drain at most `len - VOICES` of these earlier plays can
    /// be absent. An active play with more eligible predecessors is safe.
    /// A fade, even one that starts during render, can go before all of them.
    fn eviction(&mut self, pinned: Option<&BTreeSet<u64>>) {
        let len = self.plays.len();
        let mut earlier = 0;
        for play in &mut self.plays {
            if len == VOICES {
                play.at_risk = false;
            }
            if pinned.is_some_and(|set| set.contains(&play.serial)) {
                continue;
            }
            play.at_risk |= earlier <= len - VOICES || play.cancelled || play.may_fade;
            earlier += 1;
        }
    }

    fn timed(&self) -> bool {
        self.plays
            .iter()
            .any(|p| !p.empty && (p.stop.is_some() || p.waiting().is_some() || p.queued_stem()) && p.live())
    }

    fn retrigger(&mut self, voice: &mut Voice, pinned: Option<&BTreeSet<u64>>, timed_group: bool) -> Pending {
        let id = voice.player.id;
        let limit = voice.player.polyphony;
        // Count protected plays first. Give the other places to the newest
        // plays, including all earlier members of this group. Rendering can
        // only reduce these counts before the next drain.
        let fixed = pinned.map_or(0, |set| {
            self.plays.iter().filter(|p| p.progress.id == id && p.live() && set.contains(&p.serial)).count()
        });
        if let Some(pinned) = pinned
            && (timed_group || fixed != 0)
        {
            let free = limit - 1 - fixed;
            let mut fade = Vec::new();
            let eligible =
                self.plays.iter_mut().rev().filter(|p| p.progress.id == id && p.live() && !pinned.contains(&p.serial));
            for play in eligible.skip(free) {
                play.cancelled = true;
                fade.push(play.serial);
            }
            // A clock promised to an earlier gate can have a lower serial.
            fade.sort_unstable();
            voice.plan.fade = Some(fade);
            if timed_group && voice.start.is_none() {
                return Pending::Stem;
            }
        } else if limit == 1 {
            // Every earlier play of this ID is either gone or fading.
            for play in self.plays.iter_mut().filter(|p| p.progress.id == id) {
                play.cancelled = true;
            }
        } else if self.plays.iter().filter(|p| p.progress.id == id && p.live()).nth(limit - 1).is_some() {
            for play in self.plays.iter_mut().filter(|p| p.progress.id == id) {
                play.may_fade = true;
            }
            return Pending::Retrigger;
        }
        Pending::Ordinary
    }

    fn reserve(
        &mut self,
        voice: &mut Voice,
        start: Option<Gate>,
        pinned: Option<&Arc<BTreeSet<u64>>>,
        timed_group: bool,
    ) {
        voice.start = start;
        let pending = self.retrigger(voice, pinned.map(Arc::as_ref), timed_group);
        if self.plays.len() >= VOICES {
            voice.plan.keep = pinned.cloned();
            self.eviction(voice.plan.keep.as_deref());
        }
        self.plays.push(Reservation {
            progress: voice.handle.progress.clone(),
            serial: voice.serial,
            start,
            stop: None,
            empty: false,
            cancelled: false,
            pending,
            may_fade: false,
            at_risk: false,
        });
    }

    fn ordinary(&mut self, voices: &mut [Box<Voice>]) -> Result<()> {
        // Resolve each external clock once for the whole group. A new clock
        // in this group takes the place of any unpinned play with its ID.
        let mut clocks = BTreeMap::new();
        let has_gates = voices.iter().any(|voice| voice.player.at.is_some());
        for at in voices.iter().filter_map(|voice| voice.player.at) {
            if !voices.iter().any(|voice| voice.player.id == at.id && voice.player.at.is_none()) {
                let clock = *clocks.entry(at.id).or_insert_with(|| self.clock(at.id));
                if !self.settled(&[], clock) {
                    return Err(busy());
                }
            }
        }
        let timed = has_gates || self.timed();
        let pinned = if voices.len() > 1 || timed {
            let keep = self.overlap(None, &clocks, voices.iter().map(|voice| voice.player))?.ok_or_else(busy)?;
            timed.then(|| Arc::new(keep))
        } else {
            None
        };
        for (&id, clock) in &mut clocks {
            self.promise(id, clock);
        }
        // A clock may come after its dependants. Number the plays before
        // binding their gates, keeping submission order for mixing and eviction.
        for voice in &mut *voices {
            self.identify(voice);
            if has_gates && voice.player.at.is_none() {
                clocks.insert(voice.player.id, voice.serial);
            }
        }
        for voice in voices {
            let start = voice.player.at.map(|at| Gate { at, clock: clocks[&at.id] });
            self.reserve(voice, start, pinned.as_ref(), has_gates);
        }
        Ok(())
    }

    /// Pick a clock once, on the producer. If it is missing, a play that
    /// arrives later in this drain can still supply it. Without such a play
    /// the callback finds no matching serial and the moment is now.
    fn clock(&self, id: u32) -> u64 {
        // A fade frees a polyphony slot immediately, but its cursor keeps
        // advancing until the mixer actually returns the voice.
        let clock =
            self.plays.iter().rev().find(|play| {
                play.progress.id == id && play.progress.clock_ready.load(Ordering::Acquire) && play.present()
            });
        clock.map(|p| p.serial).or_else(|| self.expected.get(&id).copied()).unwrap_or(0)
    }

    /// Zero is an unbound clock during validation only. Rejected groups
    /// must not reserve a serial for a future play or change a stop.
    fn promise(&mut self, id: u32, clock: &mut u64) {
        if *clock == 0 {
            *clock = self.serial();
            self.expected.insert(id, *clock);
        }
    }

    fn stops<'a>(&self, ids: &'a [u32], when: Option<When>, fade: f32, replacing: bool) -> StopPlan<'a> {
        let gate = match when {
            Some(When::At(at)) => Some(Gate { at, clock: self.clock(at.id) }),
            _ => None,
        };
        let command = Stop { when, gate, fade, serial: 0, replacing };
        let mut at_start = BTreeSet::new();
        if gate.is_some() && !ids.is_empty() {
            for play in &self.plays {
                if ids.contains(&play.progress.id) && play.live() && play.waiting() == gate {
                    at_start.insert(play.serial);
                }
            }
        }
        StopPlan { ids, command, at_start }
    }

    fn reserve_stops(&mut self, stops: StopPlan<'_>) -> Stop {
        let mut stop = stops.command;
        if let Some(gate) = &mut stop.gate {
            self.promise(gate.at.id, &mut gate.clock);
        }
        stop.serial = self.serial();
        for play in &mut self.plays {
            if !play.cancelled && stops.ids.contains(&play.progress.id) {
                play.may_fade = true;
                play.stop = stop.gate;
                play.empty = stops.at_start.contains(&play.serial);
                if play.empty {
                    // Rendering can open this gate before the next drain.
                    // Publish the decision with the matching stop command.
                    play.progress.cancel_on.store(stop.serial, Ordering::Relaxed);
                }
                // Only a replacement claims the slot irrevocably. An ordinary
                // stop can still move, even if it coincides with the start.
                play.cancelled = stop.immediate() || play.empty && stop.replacing;
            }
        }
        stop
    }

    /// Count the overlap twice. The two groups must fit on their own. Other
    /// pending groups, including their clocks, may only delay this request.
    fn overlap(
        &self,
        stops: Option<&StopPlan<'_>>,
        clocks: &BTreeMap<u32, u64>,
        group: impl ExactSizeIterator<Item = Player>,
    ) -> Result<Option<BTreeSet<u64>>> {
        let stop = stops.map_or(&[][..], |s| s.ids);
        let at = stops.and_then(|s| s.command.gate);
        let mut old = BTreeMap::<u32, usize>::new();
        let mut pending = BTreeSet::new();
        let mut other = Vec::new();
        let mut fading = Vec::new();
        let mut fading_clocks = 0;
        let mut cancelled = BTreeSet::new();
        for play in &self.plays {
            let id = play.progress.id;
            let targeted = stop.contains(&id);
            let clock = clocks.get(&id) == Some(&play.serial);
            let cancel = targeted && (at.is_none() || stops.is_some_and(|s| s.at_start.contains(&play.serial)));
            let fading_out = cancel || play.fading();
            let present = play.present();
            // A matching stop already claimed its slot, even if rendering
            // finished the play while we were preparing the group.
            if cancel || targeted && fading_out && present {
                cancelled.insert(id);
            }
            if !present {
                continue;
            }
            if fading_out {
                // Fades release polyphony, but a clock still needs its own
                // mixer slot until the last gate using it opens.
                if clock {
                    // Protect it from the group's first eviction. It takes
                    // a physical slot but none of this ID's polyphony.
                    pending.insert(play.serial);
                    old.entry(id).or_default();
                    fading_clocks += 1;
                } else {
                    fading.push(play.serial);
                }
                continue;
            }
            // A stop applies to every play of an ID. A clock needs only one.
            if targeted || clock {
                *old.entry(id).or_default() += 1;
                pending.insert(play.serial);
            } else {
                other.push(play);
            }
            // An empty interval need not pin either the play or its clock.
            // A later stop can open it again if both are still here.
            if !targeted && play.empty {
                continue;
            }
            if play.queued_stem() {
                pending.insert(play.serial);
            }
            for gate in play.gates() {
                if at.is_some() && Some(gate) != at && (targeted || stop.contains(&gate.at.id)) {
                    return Ok(None);
                }
                pending.insert(play.serial);
                pending.insert(gate.clock);
            }
        }
        if let Some(gate) = at {
            // Validate the requested group size even if one of its players
            // happened to finish while the controller was preparing it.
            for id in stop.iter().filter(|id| !cancelled.contains(id)) {
                old.entry(*id).or_insert(1);
            }
            old.entry(gate.at.id).or_insert(1);
        }
        let required = old.values().sum::<usize>() + fading_clocks + group.len();
        if required > VOICES {
            return Err(Fault::new("both groups cannot play at the scheduled moment")
                .fix(format!("use at most {VOICES} voices across the two groups and their clock")));
        }
        let pinned_fades = fading.iter().filter(|serial| pending.contains(serial)).count();
        let mut pinned = BTreeMap::<u32, usize>::new();
        for play in other {
            if pending.contains(&play.serial) {
                *pinned.entry(play.progress.id).or_default() += 1;
            }
        }
        let mut available = required + pinned.values().sum::<usize>() + pinned_fades <= VOICES;
        let mut started = BTreeMap::new();
        for player in group {
            let id = &player.id;
            let needed = started.entry(*id).or_insert(0);
            *needed += 1;
            let shared = old.get(id).copied().unwrap_or_default();
            if *needed + shared > player.polyphony {
                return Err(Fault::new(format!("player {id} would stop before the scheduled moment"))
                    .fix("use separate player IDs or allow enough simultaneous voices for both groups"));
            }
            if *needed + shared + pinned.get(id).copied().unwrap_or_default() > player.polyphony {
                available = false;
            }
        }
        Ok(available.then_some(pending))
    }
}

impl Controller {
    /// How many more voices can fit without eviction. Queued, waiting and
    /// fading plays still count. This conservative estimate does not check
    /// command queue space or the polyphony of individual players.
    pub fn free_voices(&self) -> usize {
        VOICES.saturating_sub(self.admission.plays.iter().filter(|play| play.present()).count())
    }

    /// Reclaim voices and room effects returned by the mixer.
    pub fn collect(&mut self) {
        let mut retired = false;
        while let Ok(spent) = self.returned.pop() {
            match spent {
                Spent::Voice(voice) => {
                    retired = true;
                    drop(voice);
                }
                Spent::Room(unit) => self.responses -= usize::from(matches!(*unit, Unit::Response(_))),
            }
            self.outstanding -= 1;
        }
        self.admission.collect(retired);
    }
    fn channel(&mut self) -> Result<(&mut Producer<Command>, &mut Admission)> {
        let queue = self.queue.as_mut().filter(|q| !q.is_abandoned()).ok_or_else(closed)?;
        Ok((queue, &mut self.admission))
    }
    fn queue(&mut self) -> Result<&mut Producer<Command>> {
        Ok(self.channel()?.0)
    }
    /// A play or room that lost a race with the final drain must not keep
    /// its source or effect alive in an abandoned ring.
    fn published(&mut self) -> Result<()> {
        if !self.monitor.published() {
            self.queue = None;
            return Err(closed());
        }
        Ok(())
    }
    fn send(&mut self, cmd: Command) -> Result<()> {
        self.collect();
        self.queue()?.push(cmd).map_err(|_| full())
    }
    pub fn play(&mut self, player: Player, source: impl Into<Source>) -> Result<Playback> {
        let mut handles = self.play_together([(player, source.into())])?;
        Ok(handles.remove(0))
    }

    /// Publish all voices in one SPSC commit. Use for the four score stems.
    pub fn play_together(&mut self, group: impl IntoIterator<Item = (Player, Source)>) -> Result<Vec<Playback>> {
        self.collect();
        let available = COMMANDS - self.outstanding;
        self.queue()?;
        let mut handles = Vec::new();
        let mut commands = Vec::new();
        for (player, source) in group {
            validate(player)?;
            if commands.len() >= VOICES {
                return Err(Fault::new("the audio group exceeds mixer capacity")
                    .fix(format!("start at most {VOICES} players together")));
            }
            if commands.len() >= available {
                return Err(full());
            }
            let (command, handle) = Self::voice(player, source);
            commands.push(command);
            handles.push(handle);
        }
        if !commands.is_empty() {
            let (queue, admission) = self.channel()?;
            let chunk = queue.write_chunk_uninit(commands.len()).map_err(|_| full())?;
            admission.ordinary(&mut commands)?;
            // A final callback can consume and return the play even if
            // shutdown wins the publication check.
            chunk.fill_from_iter(commands.into_iter().map(Command::Play));
            self.outstanding += handles.len();
            self.published()?;
        }
        Ok(handles)
    }
    fn voice(player: Player, mut source: Source) -> (Box<Voice>, Playback) {
        let cursor = source.start(player.start_seconds);
        let air = player.air.for_mixer();
        let handle = Playback {
            progress: Arc::new(Progress {
                id: player.id,
                queued: AtomicBool::new(true),
                waiting: AtomicBool::new(player.at.is_some()),
                clock_ready: AtomicBool::new(player.at.is_none()),
                stopping: AtomicBool::new(false),
                cancel_on: AtomicU64::new(0),
                position: AtomicU64::new(cursor.position(source.rate).to_bits()),
            }),
            air: Arc::new(Shared::new(air)),
            duration: source.duration(),
        };
        let command = Box::new(Voice {
            player,
            source,
            handle: handle.clone(),
            cursor,
            gain: Ramp::default(),
            shelf: Filter::default(),
            muffle: Filter::default(),
            air,
            falloff: None,
            version: 0,
            filtered: false,
            sent: Ramp::default(),
            pitch: Pitch::new(air.pitch),
            delay: Delay(f64::from(player.after)),
            begin: 0,
            serial: 0,
            start: None,
            stop_clock: None,
            plan: Plan::default(),
            end: None,
            stopping: false,
            arrival_fade: false,
            paused: false,
            first: true,
        });
        (command, handle)
    }

    fn can_schedule(&mut self, stops: usize, plays: usize) -> Result<bool> {
        let count =
            stops.checked_add(plays).filter(|&total| total <= COMMANDS && plays <= VOICES).ok_or_else(|| {
                Fault::new("The audio transition exceeds mixer capacity")
                    .fix("reduce the number of voices or stops in the group")
            })?;
        self.collect();
        Ok(self.queue()?.slots() >= count && plays <= COMMANDS - self.outstanding)
    }

    /// Stop one group and start another at one moment in a single queue
    /// write. Every player inherits the given moment. On temporary pressure
    /// this returns no handles and leaves the group intact for the next frame.
    /// Until the moment arrives, both groups and their clock must fit in
    /// [VOICES] and within the polyphony of any ID they share. An invalid
    /// or oversized group or a closed mixer returns a fault.
    pub fn replace_together(
        &mut self,
        stop: &[u32],
        at: Option<Moment>,
        fade: f32,
        group: &mut Vec<(Player, Source)>,
    ) -> Result<Option<Vec<Playback>>> {
        validate_stop(at, fade)?;
        for (player, _) in group.iter() {
            validate(*player)?;
            if player.at.is_some() && player.at != at {
                return Err(
                    Fault::new("The players have different start times").fix("use one moment for the whole group")
                );
            }
        }
        if !self.can_schedule(stop.len(), group.len())? {
            return Ok(None);
        }
        let mut handles = Vec::with_capacity(group.len());
        if !stop.is_empty() || !group.is_empty() {
            let (queue, admission) = self.channel()?;
            let chunk = queue.write_chunk_uninit(stop.len() + group.len()).map_err(|_| full())?;
            let stops = admission.stops(stop, at.map(When::At), fade, true);
            let gate = stops.command.gate;
            if gate.is_some_and(|g| !admission.settled(stop, g.clock)) {
                return Ok(None);
            }
            let clocks = gate.into_iter().map(|g| (g.at.id, g.clock)).collect();
            let pinned = if group.is_empty() {
                None
            } else {
                let Some(keep) = admission.overlap(Some(&stops), &clocks, group.iter().map(|(p, _)| *p))? else {
                    return Ok(None);
                };
                (gate.is_some() || admission.timed()).then(|| Arc::new(keep))
            };
            let command = admission.reserve_stops(stops);
            let commands = stop.iter().map(|&id| Command::Stop(id, command));
            let plays = group.drain(..).map(|(player, source)| {
                let (mut voice, handle) = Self::voice(Player { at, ..player }, source);
                admission.identify(&mut voice);
                admission.reserve(&mut voice, command.gate, pinned.as_ref(), at.is_some());
                handles.push(handle);
                Command::Play(voice)
            });
            chunk.fill_from_iter(commands.chain(plays));
            self.outstanding += handles.len();
            self.published()?;
        }
        Ok(Some(handles))
    }
    pub fn update(&mut self, player: Player) -> Result<()> {
        validate(player)?;
        self.send(Command::Update(player))
    }
    pub fn pause(&mut self, id: u32, paused: bool) -> Result<()> {
        self.send(Command::Pause(id, paused))
    }
    pub fn stop(&mut self, id: u32) -> Result<()> {
        self.send_stops(&[id], None, 0.)
    }
    /// Begin fading this player's current voices `after` seconds from now.
    /// The countdown continues during pause, even for a sound yet to arrive.
    /// A later [`Self::stop`] overrides the delay. Both times are in seconds.
    pub fn stop_after(&mut self, id: u32, after: f32, fade: f32) -> Result<()> {
        if !(0. ..=10.).contains(&after) || !(0. ..=600.).contains(&fade) {
            return Err(Fault::new(format!("invalid stop time for player {id}"))
                .fix("use a delay from 0 to 10 seconds and a fade from 0 to 600 seconds"));
        }
        let when = Some(When::After(Delay(f64::from(after))));
        self.send_stops(&[id], when, fade)
    }

    /// Lets players fall silent within `fade` seconds, from a moment on. All of them at the same sample.
    pub fn stop_at(&mut self, ids: &[u32], at: Option<Moment>, fade: f32) -> Result<()> {
        validate_stop(at, fade)?;
        self.send_stops(ids, at.map(When::At), fade)
    }

    fn send_stops(&mut self, ids: &[u32], when: Option<When>, fade: f32) -> Result<()> {
        self.collect();
        let (queue, admission) = self.channel()?;
        if !ids.is_empty() {
            let chunk = queue.write_chunk_uninit(ids.len()).map_err(|_| full())?;
            let stops = admission.stops(ids, when, fade, false);
            if stops.command.gate.is_some_and(|g| !admission.settled(ids, g.clock)) {
                return Err(busy());
            }
            let command = admission.reserve_stops(stops);
            chunk.fill_from_iter(ids.iter().map(|&id| Command::Stop(id, command)));
        }
        Ok(())
    }
    /// What answers in one of the [`ROOMS`] slots: each play says with [`Air::rooms`] how much it sends
    /// there. Responses crossfade over 150 ms. Changes between networks fade
    /// out first. Repeating an accepted request leaves the current echo alone.
    pub fn room(&mut self, slot: usize, room: Option<Place>) -> Result<()> {
        if slot >= ROOMS {
            return Err(Fault::new(format!("there is no room {slot}")).fix(format!("use a slot below {ROOMS}")));
        }
        room.iter().try_for_each(Place::check)?;
        self.collect();
        let queue_full = self.queue()?.is_full();
        // The device can have changed. Then the delays have to be made for its rate.
        let rate = self.monitor.rate();
        let wanted = room.map(|room| (room, rate));
        if self.rooms[slot] == wanted {
            return Ok(());
        }
        if queue_full || wanted.is_some() && self.outstanding >= COMMANDS {
            return Err(full());
        }
        if matches!(wanted, Some((Place::Response(_), _))) && self.responses >= RESPONSES {
            return Err(Fault::new(format!("all {RESPONSES} room responses are in use"))
                .fix("keep the current room and retry next frame after mixing"));
        }
        // Keep the original request as the key. A fluctuation in load alone
        // must never start a second fade or change the reported length.
        let mut stats = None;
        let unit = wanted.as_ref().map(|(room, rate)| {
            let room = room.limited(self.load());
            if let Place::Response(response) = &room {
                stats = Some((response.seconds(), response.limited()));
            }
            Box::new(Unit::new(&room, *rate))
        });
        self.queue()?.push(Command::Room(slot, unit)).map_err(|_| full())?;
        self.outstanding += usize::from(wanted.is_some());
        self.responses += usize::from(stats.is_some());
        self.published()?;
        self.stats[slot] = stats;
        self.rooms[slot] = wanted;
        Ok(())
    }
    /// Seconds and load limit flag of the last accepted response in this
    /// slot. Empty slots, networks and unknown slots return `None`.
    pub fn response_stats(&self, slot: usize) -> Option<(f32, bool)> {
        self.stats.get(slot).copied().flatten()
    }

    /// Direction of a room's answer. Zero is all around, unit length is entirely from that direction.
    pub fn turn_room(&mut self, slot: usize, from: Vec3) -> Result<()> {
        if slot >= ROOMS {
            return Err(Fault::new(format!("there is no room {slot}")).fix(format!("use a slot below {ROOMS}")));
        }
        if !from.is_finite() || from.length() > 1.000001 {
            return Err(Fault::new("invalid direction of the room").fix("use a finite vector of length at most 1"));
        }
        self.send(Command::Turn(slot, from))
    }
    /// Begin a new, independent mono copy of the final output.
    pub fn tap(&mut self) -> Tap {
        self.monitor.tap()
    }
    /// Smoothed share of a device block spent mixing. Zero until a device
    /// callback runs. Silent and offline rendering never sample a clock.
    pub fn load(&self) -> f32 {
        self.monitor.load()
    }
    pub fn seek(&mut self, id: u32, seconds: f64) -> Result<()> {
        self.seek_together(&[id], seconds)
    }
    /// Commit all stem seeks at once, so a callback cannot split them.
    pub fn seek_together(&mut self, ids: &[u32], seconds: f64) -> Result<()> {
        if !seconds.is_finite() {
            return Err(Fault::new("Invalid playback time"));
        }
        self.collect();
        let queue = self.queue()?;
        if !ids.is_empty() {
            let chunk = queue.write_chunk_uninit(ids.len()).map_err(|_| full())?;
            chunk.fill_from_iter(ids.iter().map(|&id| Command::Seek(id, seconds.max(0.))));
        }
        Ok(())
    }
    pub fn listener(&mut self, listener: Listener) -> Result<()> {
        if !listener.position.is_finite() || listener.basis.rows.iter().any(|v| !v.is_finite()) {
            return Err(Fault::new("Invalid listener transform"));
        }
        self.send(Command::Listen(listener))
    }
    pub fn bus(&mut self, index: usize, bus: Bus) -> Result<()> {
        if index >= BUSES
            || bus.send >= index.max(1)
            || !valid_volume(bus.volume_db)
            || bus
                .filter
                .is_some_and(|f| !(1..=4).contains(&f.stages) || !f.cutoff_hz.is_finite() || !f.resonance.is_finite())
            || bus.duck.iter().flatten().any(|duck| !duck.good(index))
        {
            return Err(Fault::new("Invalid audio bus or cyclic send"));
        }
        self.send(Command::Bus(index, bus))
    }
}

#[derive(Clone, Copy, Default)]
struct Ramp {
    value: Frame,
    target: Frame,
    step: Frame,
    left: usize,
}
impl Ramp {
    fn to(&mut self, target: Frame) {
        self.within(target, BLOCK);
    }
    fn within(&mut self, target: Frame, frames: usize) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.retime(frames.max(BLOCK));
    }
    /// Continue from the audible value without restarting the minimum ramp.
    fn retime(&mut self, frames: usize) {
        self.left = frames.max(1);
        self.step = std::array::from_fn(|i| (self.target[i] - self.value[i]) / self.left as f32);
    }
    /// At its end at once.
    fn jump(&mut self) {
        self.value = self.target;
        self.left = 0;
    }
    fn silent(&self) -> bool {
        self.left == 0 && self.value == [0.; 2]
    }
    #[inline]
    fn scale(&mut self, frame: &mut Frame) {
        let gain = self.next();
        frame[0] *= gain[0];
        frame[1] *= gain[1];
    }
    #[inline]
    fn send(&mut self, frame: Frame, one: &mut f32, other: &mut f32) {
        let middle = 0.5 * (frame[0] + frame[1]);
        let sent = self.next();
        *one += middle * sent[0];
        *other += middle * sent[1];
    }
    #[inline]
    fn next(&mut self) -> Frame {
        let value = self.value;
        if self.left != 0 {
            self.left -= 1;
            self.value[0] += self.step[0];
            self.value[1] += self.step[1];
            if self.left == 0 {
                self.value = self.target;
            }
        }
        value
    }
}
/// What all voices of a block share.
#[derive(Clone, Copy)]
struct Around {
    rate: u32,
    listener: Listener,
    /// What the bus of the voice lets through. A place answers what it lets through, and no more.
    bus: f32,
}

struct Voice {
    player: Player,
    source: Source,
    handle: Playback,
    cursor: Cursor,
    gain: Ramp,
    shelf: Filter,
    /// What a wall leaves. It is only in the way of voices that ever had one.
    muffle: Filter,
    /// Last complete value, retained while a writer is busy.
    air: Air,
    falloff: Option<Falloff>,
    version: u64,
    filtered: bool,
    sent: Ramp,
    pitch: Pitch,
    delay: Delay,
    /// Where in the block it begins, while it waits for its moment.
    begin: usize,
    /// The serial identifies one play even when several share a player ID.
    serial: u64,
    /// Retain the original gate after it opens. A stop already on its way
    /// may have seen the play waiting on this exact clock.
    start: Option<Gate>,
    stop_clock: Option<u64>,
    /// Returned with the voice for destruction on the controller.
    plan: Plan,
    /// When it stops, how fast, and where in the block that is.
    end: Option<(When, f32, usize)>,
    stopping: bool,
    /// Only a fade begun by stop_after can be cut short by a forced stop.
    arrival_fade: bool,
    paused: bool,
    first: bool,
}
impl Voice {
    fn stop(&mut self, when: Option<When>, frames: usize) {
        // A volume glide or an earlier stop may already be heading to zero.
        // In that case the new command did not start the fade.
        let arrival_fade = matches!(when, Some(When::After(_))) && self.gain.target != [0.; 2];
        self.stopping = true;
        self.handle.progress.stopping.store(true, Ordering::Release);
        self.handle.progress.waiting.store(false, Ordering::Release);
        self.end = None;
        self.start = None;
        self.stop_clock = None;
        for ramp in [&mut self.gain, &mut self.sent] {
            if self.arrival_fade && ramp.left > frames.max(BLOCK) {
                ramp.retime(frames.max(BLOCK));
            } else {
                ramp.within([0.; 2], frames);
            }
        }
        self.arrival_fade |= arrival_fade;
    }
    fn finish(&self) {
        self.source.stop();
        self.handle.progress.position.store(u64::MAX, Ordering::Relaxed);
    }
    /// The whole block, with a beginning or an end somewhere in it.
    fn run(&mut self, output: &mut [Frame], sent: [&mut [f32]; ROOMS], around: Around, scratch: &mut [Frame]) -> bool {
        let n = output.len();
        let end = self.end.map_or(n, |(.., end)| end.min(n));
        if self.stopping && self.gain.left == 0 {
            return false;
        }
        // A gated or paused voice cannot discover EOF by reading samples.
        // A started voice still needs to play its gap fade and cubic tail.
        let waiting = self.first || self.player.at.is_some() || self.paused && self.gain.left == 0;
        if waiting && self.source.live_drained() {
            return false;
        }
        let mut from = self.begin;
        if from < n {
            if self.player.at.take().is_some() {
                self.handle.progress.waiting.store(false, Ordering::Release);
            }
            self.begin = 0;
            if self.paused && self.first {
                return end == n;
            }
            from += self.delay.take(n - from, around.rate);
        }
        // A stop may arrive before the start gate opens, or during the
        // propagation delay. It must not be lost on the next scheduling pass.
        if self.first && from >= end {
            return end == n;
        }
        let [one, other] = sent;
        if end > from {
            let rooms = [&mut one[from..end], &mut other[from..end]];
            if !self.mix(&mut output[from..end], rooms, around, scratch) {
                return false;
            }
        }
        if end < n
            && let Some((when, fade, _)) = self.end.take()
        {
            if self.first {
                return false;
            }
            self.stop(Some(when), (fade * around.rate as f32) as usize);
            return self.mix(&mut output[end..], [&mut one[end..], &mut other[end..]], around, scratch);
        }
        true
    }
    fn mix(&mut self, output: &mut [Frame], sent: [&mut [f32]; ROOMS], around: Around, scratch: &mut [Frame]) -> bool {
        let Around { rate, listener, bus } = around;
        if self.paused && self.gain.left == 0 {
            return !self.stopping;
        }
        let p = self.player;
        let air = self.air;
        if !self.stopping && !self.paused {
            let frames = (p.glide * rate as f32) as usize;
            let volume = db_to_linear(p.volume_db);
            let (mut gain, near) = if let Some(mut spatial) = p.spatial {
                if let Some(falloff) = self.falloff {
                    spatial.unit_size = falloff.unit_size;
                    spatial.max_distance = falloff.max_distance;
                    spatial.max_db = falloff.max_db;
                }
                if let Some(from) = air.from {
                    spatial.position = from;
                }
                let (gain, shelf) = spatial.gains(listener, p.volume_db);
                self.shelf.configure(Coeff::shelf(rate, spatial.cutoff_hz, shelf), BLOCK as u32);
                // An echo comes from everywhere, so it falls more slowly with the distance.
                (gain, (gain[0].hypot(gain[1]) * volume).sqrt())
            } else {
                ([volume; 2], volume)
            };
            if air.gain != 1. || air.rooms != [0.; ROOMS] {
                gain = [gain[0] * air.gain, gain[1] * air.gain];
                self.sent.within(air.rooms.map(|room| room * near * air.gain * bus), frames);
            } else {
                self.sent.within([0.; 2], frames);
            }
            self.gain.within(gain, frames);
        }
        if self.first {
            // Preserve the attack. Godot seeds volume with the first target,
            // but starts the high shelf during its 64 silent lookahead frames.
            self.first = false;
            self.gain.jump();
            self.sent.jump();
            self.muffle.configure(air.filter(rate), 0);
            if p.spatial.is_some() {
                for _ in 0..64 {
                    self.shelf.process([0.; 2]);
                }
            }
        }
        // A room send also kept the old filter running at unity. The next wall
        // needs those last samples, even if the send has since stopped.
        self.filtered |= air.cutoff_hz != f32::INFINITY || air.rooms != [0.; ROOMS];
        if self.filtered {
            self.muffle.configure(air.filter(rate), BLOCK as u32);
        }
        // A pause or stop can shorten a block. Advance the source only
        // as far as the gain will run, including the last frame of a fade.
        let n = if self.stopping || self.paused { self.gain.left.min(output.len()) } else { output.len() };
        let frames = self.read(&mut scratch[..n], rate);
        let samples = &mut scratch[..frames];
        let sending = !self.sent.silent() || self.sent.target != [0.; 2];
        if self.filtered && p.spatial.is_some() && sending {
            self.mix_spatial_sends(samples, sent);
        } else {
            if self.filtered {
                self.muffle.apply(samples);
            }
            if sending {
                let [one, other] = sent;
                for ((&frame, one), other) in samples.iter().zip(one).zip(other) {
                    self.sent.send(frame, one, other);
                }
            }
            for frame in samples.iter_mut() {
                self.gain.scale(frame);
            }
            if p.spatial.is_some() {
                self.shelf.apply(samples);
            }
        }
        for (out, frame) in output.iter_mut().zip(samples) {
            out[0] += frame[0];
            out[1] += frame[1];
        }
        if frames < n {
            return false;
        }
        if self.paused && self.gain.left == 0 {
            self.begin_live(true);
            if self.source.live_drained() {
                return false;
            }
        }
        self.handle.progress.position.store(self.cursor.position(self.source.rate).to_bits(), Ordering::Relaxed);
        !(self.stopping && self.gain.left == 0)
    }

    /// The rooms hear the sound after the wall and before panning. In one
    /// loop the two filters can work on successive frames at the same time.
    /// Keeping the loop separate lets the compiler hold the previous outputs
    /// and both gain ramps in registers.
    #[inline(never)]
    fn mix_spatial_sends(&mut self, samples: &mut [Frame], sent: [&mut [f32]; ROOMS]) {
        let [one, other] = sent;
        let (mut sends, mut gain) = (self.sent, self.gain);
        for ((frame, one), other) in samples.iter_mut().zip(one).zip(other) {
            let mut value = self.muffle.process(*frame);
            sends.send(value, one, other);
            gain.scale(&mut value);
            let [left, right] = self.shelf.process(value);
            frame[0] = left;
            frame[1] = right;
        }
        (self.sent, self.gain) = (sends, gain);
    }

    fn read(&mut self, output: &mut [Frame], rate: u32) -> usize {
        let source = self.source.rate;
        let pitch = self.player.pitch;
        let live = self.source.is_live();
        if !live && self.pitch.left == 0 {
            let step = Cursor::step(source, pitch * self.pitch.current(), rate);
            if self.cursor.clip_block(&self.source, output, step) {
                return output.len();
            }
            return Self::fill(output, || self.cursor.sample(&mut self.source, step));
        }
        Self::fill(output, || {
            let ratio = pitch * self.pitch.next();
            let step =
                if live { self.cursor.live_step(source, ratio, rate) } else { Cursor::step(source, ratio, rate) };
            self.cursor.sample(&mut self.source, step)
        })
    }

    fn fill(output: &mut [Frame], mut sample: impl FnMut() -> Option<Frame>) -> usize {
        for (i, frame) in output.iter_mut().enumerate() {
            let Some(value) = sample() else { return i };
            *frame = value;
        }
        output.len()
    }
}

struct Channel {
    bus: Bus,
    gain: Ramp,
    filters: [Filter; 4],
    frames: [Frame; BLOCK],
    /// Level of the other bus, and how much is left of this one.
    ducks: [[f32; 2]; 2],
}
impl Default for Channel {
    fn default() -> Self {
        Self {
            bus: Bus::default(),
            gain: Ramp { value: [1.; 2], target: [1.; 2], ..Ramp::default() },
            filters: Default::default(),
            frames: [[0.; 2]; BLOCK],
            ducks: [[0., 1.]; 2],
        }
    }
}
impl Channel {
    fn process(&mut self, n: usize, rate: u32) {
        let stages = if let Some(filter) = self.bus.filter {
            let coeff = Coeff::low(rate, filter);
            for f in &mut self.filters[..filter.stages as usize] {
                f.configure(coeff, 0);
            }
            filter.stages as usize
        } else {
            0
        };
        for frame in &mut self.frames[..n] {
            for f in &mut self.filters[..stages] {
                *frame = f.process(*frame);
            }
            let gain = self.gain.next()[0];
            frame[0] *= gain;
            frame[1] *= gain;
        }
    }
    /// Gives way to `other`, which is done with this block.
    fn duck(&mut self, which: usize, duck: Duck, other: &[Frame], rate: u32) {
        let near = |seconds: f32| 1. - (-1. / (seconds * rate as f32)).exp();
        let (falls, attack, release) = (1. - near(0.1), near(duck.attack), near(duck.release));
        let (high, depth) = (db_to_linear(duck.threshold_db), db_to_linear(duck.depth_db));
        let [mut level, mut gain] = self.ducks[which];
        for (frame, other) in self.frames.iter_mut().zip(other) {
            level = other[0].abs().max(other[1].abs()).max(level * falls);
            let much = (level / high * 2. - 1.).clamp(0., 1.);
            let target = 1. - much * (1. - depth);
            gain += (target - gain) * if target < gain { attack } else { release };
            frame[0] *= gain;
            frame[1] *= gain;
        }
        // So that silence ends as nothing, and not as numbers that a processor is slow with.
        self.ducks[which] = [if level < 1e-9 { 0. } else { level }, gain];
    }
}

pub struct Mixer {
    pub(crate) rate: u32,
    listener: Listener,
    queue: Consumer<Command>,
    returned: Producer<Spent>,
    monitor: Arc<Monitor>,
    // Moving ownership through the queues must never move or free sample buffers.
    #[allow(clippy::vec_box)]
    voices: Vec<Box<Voice>>,
    buses: Vec<Channel>,
    rooms: Box<[Slot; ROOMS]>,
    /// What the whole is turned down by, as long as it is louder than a loudspeaker can be.
    held: f32,
}
/// Seconds in which most of that comes back.
const RECOVERS: f32 = 0.2;

impl Mixer {
    pub fn new(rate: u32) -> (Controller, Self) {
        let (tx, queue) = RingBuffer::new(COMMANDS);
        let (returned, rx) = RingBuffer::new(COMMANDS);
        let rate = rate.max(1);
        let monitor = Arc::new(Monitor::new(rate));
        (
            Controller {
                queue: Some(tx),
                returned: rx,
                outstanding: 0,
                admission: Admission { plays: Vec::with_capacity(COMMANDS), serial: 0, expected: BTreeMap::new() },
                responses: 0,
                monitor: monitor.clone(),
                rooms: Default::default(),
                stats: [None; ROOMS],
            },
            Self {
                rate,
                monitor,
                listener: Listener::default(),
                queue,
                returned,
                voices: Vec::with_capacity(VOICES),
                buses: (0..BUSES).map(|_| Channel::default()).collect(),
                rooms: Box::default(),
                held: 1.,
            },
        )
    }
    pub fn rate(&self) -> u32 {
        self.rate
    }
    fn retire(&mut self, index: usize) {
        let voice = self.voices.remove(index);
        self.return_voice(voice);
    }
    fn return_voice(&mut self, voice: Box<Voice>) {
        voice.finish();
        voice.handle.progress.queued.store(false, Ordering::Release);
        // Every play reserves one return slot until the controller reclaims it.
        assert!(self.returned.push(Spent::Voice(voice)).is_ok());
    }
    fn give_back(&mut self, unit: Option<Box<Unit>>) {
        if let Some(unit) = unit {
            assert!(self.returned.push(Spent::Room(unit)).is_ok());
        }
    }
    fn apply(&mut self, command: Command) {
        match command {
            Command::Play(voice) => {
                let p = voice.player;
                let same = self.voices.iter_mut().filter(|v| v.player.id == p.id && !v.stopping);
                if let Some(fade) = &voice.plan.fade {
                    if !fade.is_empty() {
                        for v in same {
                            if fade.binary_search(&v.serial).is_ok() {
                                v.stop(None, BLOCK);
                            }
                        }
                    }
                } else {
                    // Unrelated gates do not affect ordinary oldest-first
                    // polyphony. A natural end may have freed a place.
                    for v in same.rev().skip(p.polyphony - 1) {
                        v.stop(None, BLOCK);
                    }
                }
                if self.voices.len() == VOICES {
                    let keep = voice.plan.keep.as_ref();
                    let eligible = |v: &Voice| keep.is_none_or(|set| !set.contains(&v.serial));
                    let oldest = self
                        .voices
                        .iter()
                        .position(|v| v.stopping && eligible(v))
                        .or_else(|| self.voices.iter().position(|v| eligible(v)))
                        .expect("admission reserved a slot for every group member");
                    self.retire(oldest);
                }
                voice.handle.progress.queued.store(false, Ordering::Release);
                self.voices.push(voice);
            }
            Command::Listen(l) => self.listener = l,
            Command::Bus(index, bus) => {
                let channel = &mut self.buses[index];
                channel.bus = bus;
                channel.gain.to([if bus.mute { 0. } else { db_to_linear(bus.volume_db) }; 2]);
            }
            Command::Update(p) => {
                for v in &mut self.voices {
                    if v.player.id == p.id && !v.stopping {
                        v.player = Player { at: v.player.at, after: v.player.after, ..p };
                    }
                }
            }
            Command::Pause(id, paused) => {
                for v in &mut self.voices {
                    if v.player.id == id && !v.stopping {
                        if v.paused && !paused {
                            // Include input queued after the last paused block.
                            v.begin_live(true);
                        }
                        v.paused = paused;
                        if paused {
                            // Consume one fade block before freezing the transport.
                            v.gain.to([0.; 2]);
                            v.sent.to([0.; 2]);
                            // A play resumes from zero even when paused before
                            // its first block. Only a travel delay keeps the attack.
                            if v.player.after == 0. {
                                v.first = false;
                            }
                        }
                    }
                }
            }
            Command::Stop(id, stop) => {
                for v in self.voices.iter_mut().filter(|v| v.player.id == id) {
                    let cancel_on = v.handle.progress.cancel_on.load(Ordering::Relaxed);
                    if stop.immediate() || stop.replacing && cancel_on == stop.serial {
                        v.stop(stop.when, (stop.fade * self.rate as f32) as usize);
                    } else if !v.stopping {
                        // A matching ordinary stop can be moved until the gate
                        // opens. If rendering opened it during publication, the
                        // stop is due now, even on a short looping clock.
                        // Several queued stops can match that gate. The marker
                        // names the last one published while still waiting.
                        let empty = stop.gate.is_some() && stop.gate == v.start && stop.serial <= cancel_on;
                        v.stop_clock =
                            if empty && v.player.at.is_none() { None } else { stop.gate.map(|gate| gate.clock) };
                        v.end = stop.when.map(|when| (when, stop.fade, 0));
                    }
                }
            }
            Command::Turn(slot, from) => self.rooms[slot].from = from,
            Command::Room(slot, unit) => {
                let spent = self.rooms[slot].enter(unit);
                self.give_back(spent);
            }
            Command::Seek(id, t) => {
                for v in &mut self.voices {
                    if v.player.id == id && !v.stopping {
                        v.cursor.seek(&mut v.source, t);
                    }
                }
            }
        }
    }
    fn commands(&mut self) {
        for _ in 0..self.queue.slots() {
            if let Ok(cmd) = self.queue.pop() {
                self.apply(cmd);
            }
        }
    }
    /// Only stop_after fades follow the device clock. Convert the remaining
    /// time before applying commands already expressed at the new rate.
    fn sync_rate(&mut self) {
        let old = self.monitor.rate();
        if old == self.rate {
            return;
        }
        self.monitor.set_rate(self.rate);
        for voice in self.voices.iter_mut().filter(|v| v.arrival_fade) {
            for ramp in [&mut voice.gain, &mut voice.sent] {
                if ramp.left != 0 {
                    let remaining = ramp.left as f64 * f64::from(self.rate) / f64::from(old);
                    ramp.retime(remaining.round() as usize);
                }
            }
        }
    }
    pub(crate) fn offline(&mut self, output: &mut [Frame]) {
        self.sync_rate();
        // 128 frames at the highest supported ratio fit the decode ring.
        for block in output.chunks_mut(OFFLINE_BLOCK) {
            self.schedule(block.len());
            for voice in &mut self.voices {
                voice.prefetch(block.len(), self.rate);
            }
            self.render(block);
        }
    }
    /// Bounded callback work. All queues, voices, filters and bus storage
    /// are provisioned off this thread, including places to return dead voices.
    pub fn mix(&mut self, output: &mut [Frame]) {
        self.sync_rate();
        for block in output.chunks_mut(BLOCK) {
            self.schedule(block.len());
            self.render(block);
        }
    }

    pub(crate) fn measured(&self, frames: usize, seconds: f32) {
        self.monitor.measure(frames, seconds);
    }

    /// Capture one pitch per voice before either prefetch or moment prediction.
    fn schedule(&mut self, n: usize) {
        self.commands();
        for voice in &mut self.voices {
            voice.listen();
        }
        for index in 0..self.voices.len() {
            let voice = &self.voices[index];
            if voice.player.at.is_none() && voice.end.is_none() {
                continue;
            }
            let until = |at: Moment, clock| {
                self.voices.iter().find(|v| Some(v.serial) == clock).map_or(0, |v| v.until(at, n, self.rate))
            };
            let begin = voice.player.at.map_or(0, |at| until(at, voice.start.map(|gate| gate.clock)));
            let end = voice.end.map(|(mut when, fade, _)| {
                let end = match &mut when {
                    When::At(at) => until(*at, voice.stop_clock),
                    When::After(delay) => delay.take(n, self.rate),
                };
                (when, fade, end)
            });
            let voice = &mut self.voices[index];
            (voice.begin, voice.end) = (begin, end);
            // Even a fade that begins in this block keeps advancing the
            // cursor. A stop at or before the attack leaves no clock.
            if voice.player.at.is_some() && begin < n && end.is_none_or(|(.., end)| end > begin) {
                voice.handle.progress.clock_ready.store(true, Ordering::Release);
            }
        }
    }

    fn render(&mut self, block: &mut [Frame]) {
        let n = block.len();
        for place in self.rooms.iter_mut() {
            place.input[..n].fill(0.);
        }
        for channel in &mut self.buses {
            channel.frames[..n].fill([0.; 2]);
        }
        let mut through = [1.; BUSES];
        for i in 1..BUSES {
            through[i] = self.buses[i].gain.target[0] * through[self.buses[i].bus.send];
        }
        let mut index = 0;
        while index < self.voices.len() {
            let voice = &mut self.voices[index];
            let dest = &mut self.buses[voice.player.bus].frames[..n];
            let [one, other] = &mut *self.rooms;
            let around = Around { rate: self.rate, listener: self.listener, bus: through[voice.player.bus] };
            // The master replaces the whole output below. Until then each
            // voice can use it for the samples it feeds to the buses and rooms.
            if voice.run(dest, [&mut one.input[..n], &mut other.input[..n]], around, block) {
                index += 1;
            } else {
                self.retire(index);
            }
        }
        for i in (1..BUSES).rev() {
            let (lower, upper) = self.buses.split_at_mut(i);
            let (bus, higher) = upper.split_first_mut().expect("there are buses above the first");
            bus.process(n, self.rate);
            for (which, duck) in bus.bus.duck.into_iter().enumerate() {
                if let Some(duck) = duck {
                    bus.duck(which, duck, &higher[duck.by - i - 1].frames[..n], self.rate);
                }
            }
            let dest = &mut lower[bus.bus.send];
            for (x, y) in dest.frames[..n].iter_mut().zip(bus.frames.iter()) {
                x[0] += y[0];
                x[1] += y[1];
            }
        }
        for slot in 0..ROOMS {
            self.rooms[slot].answer(&mut self.buses[0].frames[..n], self.listener, self.rate, &mut self.returned);
        }
        self.buses[0].process(n, self.rate);
        block.copy_from_slice(&self.buses[0].frames[..n]);
        self.hold(block);
        self.monitor.write(block);
    }
    /// Many loud sounds at once go over 1, where a device cuts them off with a crackle. Then everything together is turned
    /// down for a moment, before the first sample that would be too loud. What stays below 1 is not touched.
    fn hold(&mut self, block: &mut [Frame]) {
        let loud = |frame: &Frame| frame[0].abs().max(frame[1].abs());
        let peak = block.iter().map(loud).fold(0., f32::max);
        if self.held == 1. && peak <= 1. || !peak.is_finite() {
            return;
        }
        let (old, n) = (self.held, block.len());
        let back = 1. - (1. - old) * (-(n as f32) / (RECOVERS * self.rate as f32)).exp();
        let new = if back > 0.9999 { 1. } else { back }.min(1. / peak.max(1e-9));
        // Up over the whole block, but down in time.
        let over = || block.iter().position(|frame| loud(frame) * old > 1.).unwrap_or(n);
        let way = if new < old { over() } else { n };
        for (i, frame) in block.iter_mut().enumerate() {
            let gain = if i < way { old + (new - old) * (i as f32 / way as f32) } else { new };
            *frame = frame.map(|value| (value * gain).clamp(-1., 1.));
        }
        self.held = new;
    }
}

impl Drop for Mixer {
    fn drop(&mut self) {
        self.monitor.disconnect();
        for voice in &self.voices {
            voice.finish();
        }
        // The controller can outlive its mixer, even with pending plays.
        for _ in 0..self.queue.slots() {
            if let Ok(Command::Play(voice)) = self.queue.pop() {
                voice.finish();
            }
        }
    }
}
