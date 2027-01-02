//! What the player did, so that the same ticks can be computed again: all of a time for the critic, and of a game that
//! runs always the last ones, see `last.rs`.
use crate::controls::Controls;
use crate::game::Game;
use crate::host::Host;
use crate::session::Session;
use agentengine_core::{Result, Tick};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// So many ticks of a game that runs can be seen again: half a minute, and a little for whoever asks late.
pub const KEPT: usize = 34 * Tick::RATE as usize;
/// The least from one copy of a running game to the next. A copy needs as much memory as the world, and ticks are
/// computed again quickly.
const APART: usize = 10 * Tick::RATE as usize;
/// The most, for a game so large that a copy of it takes long.
const FAR: usize = 60 * Tick::RATE as usize;
/// So many times as long as a copy takes the game goes on before the next.
const REST: u32 = 1000;
/// So many copies of a running game at most, and only as many as can be made in this time. So they need little memory.
const COPIES: usize = 8;
const ALL: Duration = Duration::from_millis(100);
/// While somebody changes the game all the time, such as with a slider, one part in so many goes into copies.
const SHARE: u32 = 20;

/// Everything that was waiting for a tick. Without mods this still holds just controls and commands.
#[derive(Clone)]
pub struct Hands<G: Game> {
    pub controls: Controls,
    pub commands: Vec<G::Command>,
    /// What mods did in this tick, once it has been computed. It is shared with every copy of these hands.
    #[cfg(feature = "mods")]
    pub mods: Option<crate::mods::code::Slot>,
}

impl<G: Game> Hands<G> {
    pub fn before(session: &Session<G>) -> Self {
        Self {
            controls: session.controls.clone(),
            commands: session.waiting().to_vec(),
            #[cfg(feature = "mods")]
            mods: session.state.mods_next(),
        }
    }

    /// Supply the inputs again, including when a trace has left one of them out.
    pub fn give(self, session: &mut Session<G>) {
        session.take_over(self.controls, self.commands);
        #[cfg(feature = "mods")]
        session.state.mods_give(self.mods);
    }
}

/// From a state on: what the hands did before each tick.
struct Run<G: Game> {
    start: Session<G>,
    /// Somebody has changed the state here. It does not come from the run before.
    changed: bool,
    /// So many ticks before this run are lost.
    lost: usize,
    hands: Vec<Hands<G>>,
}

/// Ticks that follow each other, and nobody has changed the state between them.
#[cfg(not(feature = "packaged"))]
pub struct Stretch<'a, G: Game> {
    pub start: &'a Session<G>,
    /// So many ticks before it are lost.
    pub lost: usize,
    pub hands: Vec<&'a Hands<G>>,
    /// The copies that were made on the way, each with the number of hands before it.
    pub copies: Vec<(usize, &'a Session<G>)>,
}
#[cfg(not(feature = "packaged"))]
impl<G: Game> Stretch<'_, G> {
    /// The first and the last. `None` before the first.
    pub fn ticks(&self) -> Option<[u64; 2]> {
        let start = self.start.tick.0;
        (!self.hands.is_empty()).then(|| [start + 1, start + self.hands.len() as u64])
    }
}

pub struct Tape<G: Game> {
    runs: VecDeque<Run<G>>,
    /// How often the state had been changed by somebody else when the last run began.
    edits: u32,
    /// Only so many of the last ticks are wanted.
    least: Option<usize>,
    budget: Budget,
    /// So many ticks have passed since somebody has changed the state, and nobody could compute them again.
    lost: usize,
}

/// Where a replay is.
#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub tick: u64,
    /// The first tick after somebody has changed the state, or the very first.
    pub first: bool,
    /// How many ticks of the tape are still to come.
    pub left: usize,
    /// The last tick of its run.
    pub ends: bool,
}

/// How much time may go into copies.
struct Budget {
    /// How long one takes.
    cost: Duration,
    credit: Duration,
    looked: Instant,
}
impl Budget {
    fn new() -> Self {
        Self { cost: Duration::ZERO, credit: ALL, looked: Instant::now() }
    }
    /// Whether there is enough for one.
    fn allows(&mut self, now: Instant) -> bool {
        let earned = now.duration_since(std::mem::replace(&mut self.looked, now)) / SHARE;
        self.credit = (self.credit + earned).min(ALL.max(self.cost));
        self.credit >= self.cost
    }
    fn spend(&mut self, cost: Duration) {
        self.credit = self.credit.saturating_sub(cost);
        // Once in a while the computer has something else to do.
        self.cost = if self.cost.is_zero() { cost } else { cost.min(self.cost * 2) };
    }
    /// How many ticks from one copy to the next. A large game is copied seldom.
    fn apart(&self) -> usize {
        (((self.cost * REST).as_secs_f64() / Tick::DT) as usize).clamp(APART, FAR)
    }
    fn copies(&self) -> usize {
        (ALL.as_micros() / self.cost.as_micros().max(1)).clamp(3, COPIES as u128) as usize
    }
}

impl<G: Game> Tape<G> {
    /// One that keeps everything.
    pub fn new() -> Self {
        Self { runs: VecDeque::new(), edits: 0, least: None, budget: Budget::new(), lost: 0 }
    }
    /// One that forgets what is long ago.
    pub fn of_the_last() -> Self {
        Self { least: Some(KEPT), ..Self::new() }
    }
    #[cfg(all(test, feature = "mods", not(feature = "packaged")))]
    pub(crate) fn simulate_copy_cost(&mut self, cost: Duration) {
        self.budget = Budget::new();
        self.budget.spend(cost);
    }

    /// Somebody needs so many of the last ticks, or as many as usual.
    pub fn needs(&mut self, ticks: usize) {
        self.least = self.least.map(|_| ticks.max(KEPT));
    }
    /// Before each tick. It costs a copy of the game only when somebody has changed that, or now and then if it forgets,
    /// and else nearly nothing.
    pub fn before(&mut self, session: &Session<G>) {
        if session.broken.is_some() {
            return;
        }
        let changed = self.runs.is_empty() || self.edits != session.edits;
        let far = self.least.is_some() && self.runs.back().is_some_and(|run| run.hands.len() >= self.budget.apart());
        let began = Instant::now();
        let may = (changed || far) && (self.least.is_none() || self.budget.allows(began));
        if changed && !may {
            self.lost += 1;
            return;
        }
        if may {
            let Ok(start) = session.copy() else { return };
            self.budget.spend(began.elapsed());
            self.edits = session.edits;
            let lost = std::mem::take(&mut self.lost);
            self.runs.push_back(Run { start, changed, lost, hands: Vec::new() });
            self.forget();
        }
        if let Some(run) = self.runs.back_mut() {
            run.hands.push(Hands::before(session));
        }
    }
    fn forget(&mut self) {
        let Some(least) = self.least else { return };
        let mut all = self.len();
        while all - self.runs[0].hands.len() >= least && self.runs.len() > 1 {
            all -= self.runs.pop_front().map_or(0, |run| run.hands.len());
        }
        let most = self.budget.copies();
        while self.runs.len() > most {
            let last = self.runs.len() - 1;
            let long = |i: usize| self.runs[i].hands.len();
            // What goes on from the run before can also be computed from there.
            if let Some(i) = (1..last).filter(|i| !self.runs[*i].changed).min_by_key(|i| long(i - 1) + long(*i)) {
                let hands = self.runs.remove(i).map(|run| run.hands).unwrap_or_default();
                self.runs[i - 1].hands.extend(hands);
            } else if let Some(i) = (0..last).min_by_key(|i| long(*i)) {
                let lost = self.runs.remove(i).map_or(0, |run| run.lost + run.hands.len());
                self.runs[i].lost += lost;
                self.runs[i].changed = true;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.runs.iter().map(|run| run.hands.len()).sum()
    }
    /// The first and the last tick. A saved game that is loaded goes back to its own.
    pub fn ticks(&self) -> Option<[u64; 2]> {
        let first = self.runs.iter().map(|run| run.start.tick.0 + 1).min()?;
        let last = self.runs.iter().map(|run| run.start.tick.0 + run.hands.len() as u64).max()?;
        Some([first.min(last), last])
    }
    /// The game before each of its runs.
    pub fn starts(&self) -> impl Iterator<Item = &Session<G>> {
        self.runs.iter().map(|run| &run.start)
    }
    /// Each time from a state that somebody has changed, with all that the hands did from there on.
    #[cfg(not(feature = "packaged"))]
    pub fn stretches(&self) -> Vec<Stretch<'_, G>> {
        let mut all: Vec<Stretch<'_, G>> = Vec::new();
        for run in &self.runs {
            match all.last_mut().filter(|_| !run.changed) {
                Some(last) => {
                    last.copies.push((last.hands.len(), &run.start));
                    last.hands.extend(&run.hands);
                }
                None => {
                    let hands = run.hands.iter().collect();
                    all.push(Stretch { start: &run.start, lost: run.lost, hands, copies: Vec::new() });
                }
            }
        }
        all
    }
    /// The hands of all ticks, for who wants to know what was pressed.
    pub fn hands(&self) -> impl Iterator<Item = &Hands<G>> {
        self.runs.iter().flat_map(|run| &run.hands)
    }
    /// The run in which so many ticks are still to come, and how many come after its start.
    fn run_of(&self, ticks: usize) -> (usize, usize) {
        let mut left = self.len();
        for (i, run) in self.runs.iter().enumerate() {
            if left - run.hands.len() < ticks {
                return (i, left);
            }
            left -= run.hands.len();
        }
        (self.runs.len(), 0)
    }
    /// Where somebody has changed the state within the last ticks: the tick before, that after, and how many are lost
    /// between them.
    pub fn changes(&self, ticks: usize) -> Vec<(u64, u64, usize)> {
        let (first, _) = self.run_of(ticks);
        let pairs = self.runs.iter().zip(self.runs.iter().skip(1)).skip(first);
        let ends = |run: &Run<G>| run.start.tick.0 + run.hands.len() as u64;
        pairs.filter(|(_, run)| run.changed).map(|(old, run)| (ends(old), run.start.tick.0, run.lost)).collect()
    }
    /// How many of the very last ticks nobody can compute again.
    pub fn lost(&self) -> usize {
        self.lost
    }
    /// Whether nobody has touched the game since the last tick.
    pub fn is_up_to(&self, session: &Session<G>) -> bool {
        self.edits == session.edits && session.broken.is_none()
    }
    /// These ticks were those of a recording. Its commands become those of the hands, so that nothing of it is left and
    /// whoever goes back to one of them plays on.
    #[cfg(not(feature = "packaged"))]
    pub fn take_from_recording(&mut self, commands: impl Fn(Tick) -> Vec<G::Command>) {
        for run in &mut self.runs {
            run.start.set_free();
            for (i, hands) in run.hands.iter_mut().enumerate() {
                hands.controls.given = true;
                hands.commands = commands(Tick(run.start.tick.0 + 1 + i as u64));
            }
        }
    }
    /// How many of the last ticks nobody has interrupted, up to `most`. Those can be recorded.
    #[cfg(not(feature = "packaged"))]
    pub fn unbroken(&self, live: &Session<G>, most: usize) -> usize {
        if !self.is_up_to(live) || self.lost() > 0 {
            return 0;
        }
        let mut all = 0;
        for run in self.runs.iter().rev() {
            all += run.hands.len();
            if run.changed {
                break;
            }
        }
        all.min(most)
    }
    /// Take the inputs and the state at either end of one uninterrupted stretch. The work that can
    /// take time, including comparing the states and hashing each tick, runs on another thread.
    #[cfg(not(feature = "packaged"))]
    pub fn record_last<F>(
        &self,
        live: &Session<G>,
        ticks: usize,
        go_on: F,
    ) -> Result<impl FnOnce() -> Result<agentengine_sim::Replay> + Send + use<G, F>>
    where
        F: Fn() -> Result<()> + Send + 'static,
    {
        let record = self.record_and_keep(live, ticks, 0, go_on)?;
        Ok(move || record().map(|(replay, _)| replay))
    }
    /// The same, and with the recording comes the state as it was so many ticks ago.
    #[cfg(not(feature = "packaged"))]
    pub fn record_and_keep<F>(
        &self,
        live: &Session<G>,
        ticks: usize,
        ago: usize,
        go_on: F,
    ) -> Result<impl FnOnce() -> Result<(agentengine_sim::Replay, Vec<u8>)> + Send + use<G, F>>
    where
        F: Fn() -> Result<()> + Send + 'static,
    {
        use agentengine_core::Fault;
        if !self.is_up_to(live) || self.lost() > 0 || !self.changes(ticks).is_empty() {
            return Err(Fault::new("a `set`, `load`, tuning or changed scene files interrupted the last ticks")
                .fix("play five seconds without changing the state from outside"));
        }
        let (first, mut left) = self.run_of(ticks);
        let start = &self.runs.get(first).ok_or_else(|| Fault::new("these ticks are gone"))?.start;
        let (common, start) = (start.base().common(), start.moment());
        let runs = self.runs.iter().skip(first);
        let ends = runs.clone().skip(1).map(|run| &run.start).chain([live]);
        let mut parts = Vec::new();
        for (run, end) in runs.zip(ends) {
            // Only owned copies can leave this thread. A large one may use up the time by itself.
            go_on()?;
            let hands = run.hands.clone();
            go_on()?;
            parts.push((hands, end.tick, end.state.game.clone()));
        }
        let tables = crate::tuning::apart();
        let reason = crate::recording::own_reason(&live.base().library.own_models());
        Ok(move || {
            go_on()?;
            crate::tuning::go_on_with(tables);
            let base = crate::base::Base::with(common);
            #[cfg(feature = "mods")]
            let _tables = base.tables();
            let mut copy = Session::around(start.game.clone(), base, crate::game::Settings::of::<G>())?;
            copy.back_to(&start)?;
            copy.files = crate::files::Files::none();
            // Catch a panic here, without leaving a crash recording for the live game.
            copy.loud = true;
            let mut hashes = Vec::with_capacity(ticks + 1);
            let mut then = Vec::new();
            for (hands, tick, end) in parts {
                for hand in hands {
                    go_on()?;
                    if left == ticks {
                        copy.record()?;
                        hashes.push((copy.tick, copy.hash()));
                    }
                    if left == ago {
                        then = copy.save();
                    }
                    hand.give(&mut copy);
                    copy.step();
                    if left <= ticks {
                        hashes.push((copy.tick, copy.hash()));
                    }
                    left -= 1;
                }
                go_on()?;
                if copy.tick != tick || copy.hash() != agentengine_reflect::state_hash(&end) {
                    if let Some(reason) = reason {
                        return Err(reason);
                    }
                    return Err(Fault::new(format!(
                        "the old build no longer reaches the recorded state at tick {}",
                        tick.0
                    ))
                    .fix("check for changed files or tables and play these seconds anew"));
                }
            }
            let mut replay = copy.finish()?;
            replay.hashes = hashes;
            replay.verify()?;
            Ok((replay, then))
        })
    }

    /// The game goes on from before the last ticks.
    pub fn cut(&mut self, ticks: usize, session: &Session<G>) {
        let (run, left) = self.run_of(ticks);
        self.runs.truncate(run + 1);
        if let Some(run) = self.runs.back_mut() {
            run.hands.truncate(left - ticks);
        }
        (self.edits, self.lost) = (session.edits, 0);
        // The files used by the resumed game can differ from the ones at the start of the run.
        // Keep the old run for playback and force a new starting copy at the next tick.
        #[cfg(feature = "mods")]
        if self.runs.back().is_some_and(|run| !run.start.base().same_recording_files(session.base())) {
            self.edits = session.edits.wrapping_sub(1);
        }
    }
}

impl<G: Game> Host<G> {
    /// Compute the ticks of a tape once more, and look after each of them. The session of the host is the one of the
    /// replay meanwhile, and nobody sends anything to it. `visit` ends it with `false`.
    pub(crate) fn replay(
        &mut self,
        tape: &Tape<G>,
        visit: &mut dyn FnMut(&mut Self, Moment) -> Result<bool>,
    ) -> Result<()> {
        self.replay_last(tape, tape.len(), &mut |_| Ok(()), visit).map(drop)
    }

    /// The same for the last ticks. `begin` comes before the first of them, and what `visit` sees before that is only on
    /// the way there. Returns the first tick from which on the game went another way than it did.
    pub(crate) fn replay_last(
        &mut self,
        tape: &Tape<G>,
        ticks: usize,
        begin: &mut dyn FnMut(&mut Self) -> Result<()>,
        visit: &mut dyn FnMut(&mut Self, Moment) -> Result<bool>,
    ) -> Result<Option<u64>> {
        let (edges, menu) = (self.size, std::mem::take(&mut self.menu));
        let (first, mut left) = tape.run_of(ticks);
        let mut astray = None;
        let done = self.look_only(|host| {
            for (at, run) in tape.runs.iter().enumerate().skip(first) {
                let mut session = run.start.copy()?;
                std::mem::swap(&mut session, &mut host.session);
                #[cfg(feature = "mods")]
                let original = host.composer.select(&host.session.base().library);
                let mut played = Ok(true);
                for (i, hand) in run.hands.iter().enumerate() {
                    if left == ticks {
                        played = begin(host).map(|()| true);
                        if played.is_err() {
                            break;
                        }
                    }
                    left -= 1;
                    hand.clone().give(&mut host.session);
                    host.session.step();
                    if host.session.broken.is_some() {
                        break;
                    }
                    let ends = i + 1 == run.hands.len();
                    let moment = Moment { tick: host.session.tick.0, first: i == 0 && run.changed, left, ends };
                    if ends && astray.is_none() {
                        let next = tape.runs.get(at + 1).filter(|next| !next.changed).map(|next| &next.start);
                        let live = (at + 1 == tape.runs.len() && tape.is_up_to(&session)).then_some(&session);
                        let same = next.or(live).is_none_or(|next| next.hash() == host.session.hash());
                        astray = (!same).then_some(run.start.tick.0);
                    }
                    played = visit(host, moment);
                    if !matches!(played, Ok(true)) {
                        break;
                    }
                }
                #[cfg(feature = "mods")]
                if let Some(original) = original {
                    host.composer = original;
                }
                std::mem::swap(&mut session, &mut host.session);
                if !played? {
                    break;
                }
            }
            Ok(astray)
        });
        (self.size, self.menu) = (edges, menu);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_take_a_small_part_of_the_time() {
        // Somebody drags a slider for ten seconds.
        for (cost, least, most) in [(1, 590, 600), (10, 50, 70), (40, 12, 17), (200, 2, 5)] {
            let (mut budget, mut made, cost) = (Budget::new(), 0, Duration::from_millis(cost));
            let start = budget.looked;
            for tick in 1..=600 {
                if budget.allows(start + Duration::from_secs(tick) / Tick::RATE) {
                    budget.spend(cost);
                    made += 1;
                }
            }
            assert!((least..=most).contains(&made), "{made} of {cost:?}");
            assert!((3..=8).contains(&budget.copies()) && (APART..=FAR).contains(&budget.apart()));
        }
        // One that took long by chance does not count for long.
        let mut budget = Budget::new();
        [3, 90, 3].into_iter().for_each(|cost| budget.spend(Duration::from_millis(cost)));
        assert_eq!((budget.cost, budget.copies(), budget.apart()), (Duration::from_millis(3), 8, 600));
    }
}
