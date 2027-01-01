//! Which way each walker wants to go, without a thought about the others.
use super::lead::{FULL, Lead, Part, SOON};
use super::{Event, Happened};
use crate::walker::from_map;
use crate::{Goal, Ground, NoPath, Path, Stop, Stuck, Walker, WalkerState, flat};
use agentengine_core::{Vec2, Vec3, jobs};
use agentengine_world::Entity;
use std::collections::BTreeMap;

/// A walker while it is out of the world.
pub(super) struct Member {
    pub entity: Entity,
    /// Its number among all who can be in the way.
    pub body: usize,
    pub walker: Walker,
    /// Its place before and after this tick.
    pub at: Vec3,
    pub to: Vec3,
    /// The velocity that it would have if it was alone, seen from above.
    pub wish: Vec2,
    /// What it wanted in the last tick.
    pub wanted: Vec2,
    /// It is on a link, where the ground does not matter and nobody is in the way.
    pub crossing: bool,
    /// Where it looks, or zero.
    pub heading: Vec3,
    /// What its group wants of it.
    pub lead: Option<Lead>,
}

/// After so many seconds without a path it looks for one again.
pub(super) const RETRY: f32 = 1.;
/// How long it takes to believe that a walker is held up, in seconds.
const PACE: f64 = 0.5;
/// Whoever is so near to the place nearest to its goal is there, in metres.
const NEARLY: f64 = 0.05;
/// Who stands so far from the edge of an entity without ground is there, in metres, besides its own radius and reach.
pub(super) const BESIDE: f64 = 1.;
/// Nobody sees whether somebody stands so far beside a place, in metres.
const NEAT: f32 = 0.15;
/// So many ticks pass between two looks at whether the way is still free.
const LOOK: u32 = 8;
/// After so many seconds without getting nearer, being one step beside a corner is being there.
const TURNS_BACK: f32 = 0.5;

impl Member {
    pub fn new(entity: Entity, body: usize, walker: Walker, at: Vec3) -> Self {
        let wanted = flat(if walker.memory.flat { from_map(walker.wanted) } else { walker.wanted });
        let (wish, heading) = (Vec2::ZERO, Vec3::ZERO);
        Self { entity, body, walker, at, to: at, wish, wanted, crossing: false, heading, lead: None }
    }
    fn is_crossing(&self) -> bool {
        matches!(self.walker.state, WalkerState::Link { waiting: false, .. })
    }
    fn tell(&self, happened: Happened, events: &mut Vec<Event>) {
        events.push(Event { entity: self.entity, happened });
    }
    fn give_up(&mut self, why: Stuck, events: &mut Vec<Event>) {
        if self.walker.state != WalkerState::Stuck(why) {
            self.walker.state = WalkerState::Stuck(why);
            self.tell(Happened::Stuck(why), events);
        }
    }
    pub fn is(&self, part: Part) -> bool {
        self.lead.is_some_and(|lead| lead.part == part)
    }
    /// Forget the way.
    fn lose(&mut self) {
        self.walker.memory.stops.clear();
        self.walker.memory.next = 0;
    }

    /// Look at the goal, and whether a new path is needed.
    fn look(&mut self, goal: Option<(Vec3, f32)>, ground: &dyn Ground, seconds: f64, events: &mut Vec<Event>) {
        let version = ground.version();
        if self.is_crossing() {
            // A crossing already begun is committed. Discard every step after its landing.
            let memory = &mut self.walker.memory;
            if ground.is_streamed() && memory.version != version {
                memory.stops.truncate(memory.next as usize + 2);
            }
            return;
        }
        let Some(wanted) = self.walker.goal.filter(|_| !self.is(Part::Rests)) else {
            self.lose();
            self.walker.state = WalkerState::Idle;
            (self.walker.memory.goal, self.walker.memory.near) = (None, None);
            self.walker.memory.queued = 0;
            return;
        };
        let Some((goal, _)) = goal else {
            self.lose();
            (self.walker.memory.queued, self.walker.memory.near) = (0, None);
            self.give_up(Stuck::GoalGone, events);
            return;
        };
        let straight = self.lead.and_then(|lead| lead.clear);
        if let (Some(to), true) = (straight, self.is(Part::Marches)) {
            let Walker { memory, state, .. } = &mut self.walker;
            (memory.goal, memory.planned, memory.version) = (Some(wanted), to, version);
            (memory.queued, memory.near, memory.next) = (0, None, 0);
            memory.stops = vec![Stop { at: to, link: None }];
            if !matches!(state, WalkerState::Moving | WalkerState::Stuck(Stuck::Blocked)) {
                *state = WalkerState::Moving;
                (memory.stalled, memory.nearest, memory.pace) = (0., None, 1.);
            }
            return;
        }
        let far = self.far(goal);
        let is_fixed = !matches!(wanted, Goal::Entity(_)) || self.is(Part::Ends);
        let memory = &mut self.walker.memory;
        let begin = memory.goal != Some(wanted) || self.walker.state == WalkerState::Idle;
        // A goal that is far away can move more before that matters.
        let slack = if is_fixed { 0. } else { 0.1 + far * 0.1 };
        let moved = memory.planned.distance_to(goal) > slack;
        let again = match self.walker.state {
            // It stays until it is pushed away, or until the goal goes on.
            WalkerState::Arrived => {
                // In a row it steps back by itself.
                let row = self.lead.filter(|lead| lead.clear.is_some()).map_or(0., |lead| lead.gap as f32 * 2.);
                far > f64::from(memory.hold + row.max(self.walker.radius.max(0.2) * 1.5))
            }
            WalkerState::Stuck(Stuck::NoPath(_) | Stuck::GoalGone) => {
                memory.stalled += seconds as f32;
                memory.stalled >= RETRY || memory.version != version || moved && memory.near.is_some()
            }
            _ => moved || memory.version != version,
        };
        // A queued search can wait several ticks. Do not enter a link or follow
        // a corner from an older set of tiles in the meantime.
        let stale = ground.is_streamed() && memory.version != version && !memory.stops.is_empty();
        if begin || again && (stale || self.walker.state == WalkerState::Arrived) {
            self.lose();
            // Remember which link was waiting until the new path can confirm it.
            if begin || !matches!(self.walker.state, WalkerState::Link { waiting: true, .. }) {
                self.walker.state = WalkerState::Planning;
            }
            let memory = &mut self.walker.memory;
            (memory.goal, memory.queued) = (Some(wanted), memory.queued.max(1));
            (memory.stalled, memory.nearest, memory.pace, memory.near) = (0., None, 1., None);
        } else if again {
            memory.queued = memory.queued.max(1);
        }
        if let (Some(to), true) = (straight, self.walker.memory.queued > 0) {
            let stops = [self.at, to].map(|at| Stop { at, link: None }).to_vec();
            self.take(Ok(Path { stops }), None, goal, ground, events);
        }
    }

    fn far(&self, point: Vec3) -> f64 {
        flat(self.at).distance_to(flat(point))
    }

    /// Take the way to the goal, or the one to the place nearest to it if there is none.
    fn take(
        &mut self,
        path: Result<Path, NoPath>,
        near: Option<Path>,
        goal: Vec3,
        ground: &dyn Ground,
        events: &mut Vec<Event>,
    ) {
        let version = ground.version();
        let (mut path, mut near) = (path, near);
        if path == Err(NoPath::NoGoal)
            && matches!(self.walker.goal, Some(Goal::Entity(_)))
            && let Some(end) = near.as_ref().and_then(|path| path.stops.last())
            && flat(end.at).distance_to(flat(goal)) < BESIDE + f64::from(self.walker.radius + self.walker.reach)
            && (end.at.y - goal.y).abs() < self.walker.height.max(0.5) * 1.5
        {
            // Nobody can stand in a house or a rock, so beside it is there.
            path = near.take().ok_or(NoPath::NoGoal);
        }
        if let (Err(why), Some(end)) = (&path, near.as_ref().and_then(|path| path.stops.last())) {
            // It stands there already, or beside others who do.
            let hold = if matches!(self.walker.state, WalkerState::Stuck(Stuck::NoPath(_)))
                && self.walker.memory.near.is_some()
            {
                self.walker.memory.hold + self.walker.radius.max(0.2) * 1.5
            } else {
                0.1
            };
            self.walker.memory.near = Some(*why);
            if self.far(end.at) <= f64::from(hold) {
                let memory = &mut self.walker.memory;
                (memory.queued, memory.planned, memory.version, memory.stalled) = (0, goal, version, 0.);
                if *why == NoPath::Unloaded {
                    return self.halt(end.at, *why, events);
                }
                self.lose();
                return self.give_up(Stuck::NoPath(*why), events);
            }
        } else {
            self.walker.memory.near = None;
        }
        let path = path.or_else(|why| near.ok_or(why));
        let memory = &mut self.walker.memory;
        if memory.planned != goal || memory.version != version {
            memory.nearest = None;
        }
        (memory.queued, memory.planned, memory.version) = (0, goal, version);
        match path {
            Ok(path) => {
                // A newly arrived link can begin exactly where the walker was waiting.
                let on_link = ground.is_streamed() && path.stops.first().is_some_and(|stop| stop.link.is_some());
                memory.next = u32::from(path.stops.len() > 1 && !on_link);
                memory.stops = path.stops;
                if ground.is_streamed()
                    && let WalkerState::Link { name, waiting: true } = &self.walker.state
                    && memory.stops.get(memory.next as usize).and_then(|stop| stop.link.as_ref()) == Some(name)
                {
                    return;
                }
                // One who is held up by others stays so with a new path.
                if self.walker.state != WalkerState::Stuck(Stuck::Blocked) {
                    if matches!(self.walker.state, WalkerState::Stuck(_)) {
                        (self.walker.memory.stalled, self.walker.memory.pace) = (0., 1.);
                    }
                    self.walker.state = self.walker.on_the_way();
                }
            }
            Err(why) => {
                memory.stalled = 0.;
                self.lose();
                self.give_up(Stuck::NoPath(why), events);
            }
        }
    }
}

/// A search looks at about so many places. It only tells about how much there is to do.
const USUAL: u32 = 100;
/// At most so many run side by side, before it is known whether there is work left for all of them.
const AHEAD: usize = 32;
/// Fewer searches than these are done as soon by one thread.
const FEW: usize = 8;

/// A search for several walkers ends after about so many places if there are others, and who has no way by then waits for
/// the next tick. So a long way or one that is not there keeps no thread busy for a whole tick while the others wait.
const PART: u32 = 4_000;

/// One search for a path: for one walker, or for all who go to the same place if the ground finds their ways at once.
struct Search {
    members: Vec<usize>,
    goal: Vec3,
}

/// What a search has found for one walker.
struct Found {
    path: Result<Path, NoPath>,
    /// There is none, so it looked for a way to the nearest place too.
    further: bool,
    /// There was no work left for that, so the walker stays in the queue.
    later: bool,
    near: Option<Path>,
    /// How many places it looked at for the one and for the other.
    work: [u32; 2],
}

impl Search {
    /// Everybody in the queue, by the first who goes to each place.
    fn all(members: &[Member], goals: &[Option<(Vec3, f32)>], queue: &[usize], ground: &dyn Ground) -> Vec<Self> {
        let mut groups: Vec<Self> = Vec::new();
        let mut known: BTreeMap<[u32; 3], Vec<usize>> = BTreeMap::new();
        for i in queue {
            let Some((goal, _)) = goals[*i] else { continue };
            let same = known.entry([goal.x, goal.y, goal.z].map(f32::to_bits)).or_default();
            let costs = |group: usize| &members[groups[group].members[0]].walker.costs;
            if let Some(group) = same.iter().copied().find(|group| *costs(*group) == members[*i].walker.costs) {
                groups[group].members.push(*i);
            } else {
                same.push(groups.len());
                groups.push(Self { members: vec![*i], goal });
            }
        }
        let mut all = Vec::with_capacity(queue.len());
        for mut group in groups {
            let part = ground.shares(group.members.len()).max(1);
            if part > 1 && part < group.members.len() {
                near_together(&mut group.members, members, part);
            }
            all.extend(group.members.chunks(part).map(|part| Self { members: part.to_vec(), goal: group.goal }));
        }
        all
    }

    /// It knows nothing of other searches, so it can run beside them.
    fn run(&self, members: &[Member], ground: &dyn Ground, most: u32) -> Vec<Found> {
        let costs = &members[self.members[0]].walker.costs;
        let (mut found, mut work) = (Vec::with_capacity(self.members.len()), 0);
        while found.len() < self.members.len() && (work < most || found.is_empty()) {
            let rest = &self.members[found.len()..];
            let paths = match self.members[..] {
                [i] => {
                    let mut own = 0;
                    let path = ground.find_path(members[i].at, self.goal, members[i].walker.radius, costs, &mut own);
                    vec![(path, own)]
                }
                _ => {
                    let starts: Vec<_> = rest.iter().map(|i| (members[*i].at, members[*i].walker.radius)).collect();
                    ground.find_paths(&starts, self.goal, costs, most - work)
                }
            };
            if paths.is_empty() {
                break; // A ground of somebody else can be wrong.
            }
            let last = self.members[(found.len() + paths.len()).min(self.members.len()) - 1];
            for (i, (mut path, own)) in rest.iter().zip(paths) {
                work += own;
                let member = &members[*i];
                let (before, mut near) = (work, None);
                let streamed = ground.is_streamed();
                // Whoever is sent to a house or a rock means its edge.
                let beside = |why: &NoPath| match member.walker.goal {
                    Some(Goal::Entity(_)) if member.lead.is_none() => {
                        *why == NoPath::NoGoal || member.walker.memory.side.is_some()
                    }
                    _ => false,
                };
                let goes = |why: &NoPath| *why != NoPath::NoStart && (member.walker.approach || beside(why));
                let further = path.as_ref().is_err_and(|why| streamed || goes(why));
                // The first one always gets an answer, and so does the one whose search has just ended.
                let later = further && work >= most && !found.is_empty() && *i != last;
                if let Err(why) = path
                    && further
                    && !later
                {
                    if streamed {
                        near = ground.frontier(member.at, self.goal, why, costs, &mut work);
                    }
                    if near.is_some() {
                        path = Err(NoPath::Unloaded);
                    } else if goes(&why) {
                        near = ground.find_nearest(member.at, self.goal, member.walker.radius, costs, &mut work);
                    }
                }
                found.push(Found { path, further, later, near, work: [own, work - before] });
            }
        }
        found
    }
}

/// Put those who are near each other into the same part of a group, in fields of a loose board. Who has waited longer
/// still comes first.
fn near_together(group: &mut [usize], members: &[Member], part: usize) {
    for same in group.chunk_by_mut(|a, b| members[*a].walker.memory.queued == members[*b].walker.memory.queued) {
        let strip = part * (same.len() / part).isqrt().max(1);
        same.sort_by(|a, b| members[*a].at.x.total_cmp(&members[*b].at.x));
        for strip in same.chunks_mut(strip) {
            strip.sort_by(|a, b| members[*a].at.z.total_cmp(&members[*b].at.z));
        }
    }
}

/// Find paths for those who need one, for as long as there is work left. Who has waited longest is first. Several
/// threads search ahead, and what they found counts in the order of the queue. So the threads change nothing.
pub(super) fn plan(
    members: &mut [Member],
    goals: &[Option<(Vec3, f32)>],
    ground: &dyn Ground,
    seconds: f64,
    most: u32,
    team: Option<&jobs::Team>,
    events: &mut Vec<Event>,
) {
    let mut queue = Vec::new();
    for (i, member) in members.iter_mut().enumerate() {
        member.look(goals[i], ground, seconds, events);
        let queued = &mut member.walker.memory.queued;
        if *queued > 0 {
            queue.push((u32::MAX - *queued, i));
            *queued += 1;
        }
    }
    if queue.is_empty() {
        return;
    }
    queue.sort_unstable();
    let queue: Vec<usize> = queue.into_iter().map(|(_, i)| i).collect();
    let all = Search::all(members, goals, &queue, ground);
    // A place takes about as long as one and a half units.
    let size = most.min(queue.len() as u32 * USUAL) as usize * 3 / 2;
    let mut search = |threads| search(&all, members, ground, most, threads, events);
    match team {
        Some(team) => team.together(|| search(jobs::threads())),
        None if queue.len() < FEW => search(1),
        None => jobs::together(size, || search(jobs::threads())),
    }
}

/// Search for one after the other in this order. With several threads a few are searched for at the same time, about as
/// many as there is work left for. What is too much is thrown away.
fn search(
    all: &[Search],
    members: &mut [Member],
    ground: &dyn Ground,
    most: u32,
    threads: usize,
    events: &mut Vec<Event>,
) {
    let (mut work, mut done, mut left) = (0u32, 0u32, all);
    let part = PART.max(most / all.len().max(1) as u32);
    // One search in each tick, or nobody would ever get anywhere.
    while !left.is_empty() && (work < most || done == 0) {
        let ahead = match threads {
            1 => 1,
            // Nobody knows yet how long one takes.
            _ if done == 0 => ((most / USUAL) as usize / left[0].members.len()).min(threads),
            _ => ((most - work) as usize * (all.len() - left.len())).div_ceil(work.max(1) as usize),
        };
        let (now, later) = left.split_at(ahead.clamp(1, AHEAD).min(left.len()));
        left = later;
        let run = |search: &Search| search.run(members, ground, (most - work).min(part));
        let found = if threads > 1 { jobs::map(now, run) } else { now.iter().map(run).collect() };
        for (search, found) in now.iter().zip(found) {
            if work >= most && done > 0 {
                return;
            }
            for (i, found) in search.members.iter().zip(found) {
                // A way that was found along with the one before is taken in any case.
                if work >= most && done > 0 && found.work != [0, 0] {
                    continue;
                }
                work = work.saturating_add(found.work[0]);
                if found.later || found.further && work >= most && done > 0 {
                    continue; // It stays in the queue.
                }
                work = work.saturating_add(found.work[1]);
                done += 1;
                members[*i].take(found.path, found.near, search.goal, ground, events);
            }
        }
    }
}

/// Who is on a link: where it leads to, where they are and how wide.
type Busy = BTreeMap<String, Vec<(Vec3, Vec3, f32)>>;

/// Go on along the paths.
pub(super) fn follow(
    members: &mut [Member],
    goals: &[Option<(Vec3, f32)>],
    ground: &dyn Ground,
    seconds: f64,
    events: &mut Vec<Event>,
) {
    let mut busy = Busy::new();
    for member in members.iter().filter(|member| member.is_crossing()) {
        if let ([_, end, ..], WalkerState::Link { name, .. }) = (member.walker.ahead(), &member.walker.state) {
            busy.entry(name.clone()).or_default().push((end.at, member.at, member.walker.radius));
        }
    }
    for (i, member) in members.iter_mut().enumerate() {
        member.go_on(goals[i], ground, seconds, i as u32, &mut busy, events);
        member.breathe(seconds);
    }
    settle(members, goals, events);
}

impl Member {
    fn go_on(
        &mut self,
        goal: Option<(Vec3, f32)>,
        ground: &dyn Ground,
        seconds: f64,
        number: u32,
        busy: &mut Busy,
        events: &mut Vec<Event>,
    ) {
        if self.is_crossing() {
            return self.cross(seconds, events);
        }
        // Who was pushed a little out of a row goes back into it.
        if self.walker.state == WalkerState::Arrived
            && let Some(Lead { part: Part::Ends, clear: Some(place), speed, .. }) = self.lead
            && self.walker.memory.hold <= NEAT
            && self.far(place) > f64::from(NEAT)
        {
            self.wish = (flat(place - self.at) / SOON).limit_length(speed * 0.5);
            return;
        }
        if self.walker.memory.stops.is_empty() || self.walker.state == WalkerState::Arrived {
            if ground.is_streamed() && self.walker.memory.queued > 0 {
                self.wanted = Vec2::ZERO;
                self.walker.memory.velocity = Vec3::ZERO;
            }
            return;
        }
        self.walker.memory.ticks = self.walker.memory.ticks.wrapping_add(1);
        let mut looks = self.walker.memory.ticks.wrapping_add(number).is_multiple_of(LOOK);
        let own = f64::from(self.walker.speed);
        let (speed, radius) = (self.lead.map_or(own, |lead| lead.speed), self.walker.radius);
        if let Some(Lead { march: Some(wish), left, .. }) = self.lead {
            self.wish = wish;
            return self.watch(wish.length(), left, seconds, events);
        }
        let step = speed * seconds;
        // Turn to the next corner as soon as nothing is in between.
        while let [here, next, ..] = self.walker.ahead()
            && here.link.is_none()
        {
            let far = self.far(here.at);
            // Who comes past a corner a little beside it, and cannot see the next one from there, would turn back for ever.
            let near = far <= 0.02 || self.walker.memory.stalled > TURNS_BACK && far <= step;
            looks |= far < f64::from(radius) * 2. + speed * 0.25;
            if !near && !(looks && self.can_skip(here.at, next.at, ground)) {
                break;
            }
            self.walker.memory.next += 1;
        }
        let [here, rest @ ..] = self.walker.ahead() else { return };
        let (target, link, last) = (here.at, here.link.clone(), rest.is_empty());
        let end = rest.first().map(|stop| stop.at);
        let mut target = target;
        if let (Some(end), None, true) = (end, &link, looks && ground.is_flat()) {
            // The path goes through the middle of cells. Cut the corner if there is room.
            let cuts = [0.5, 0.25, 0.125].map(|part| target.lerp(end, part));
            target = cuts.into_iter().find(|cut| self.can_skip(target, *cut, ground)).unwrap_or(target);
        }
        let mut far = self.far(target);
        if looks && far > step && !ground.is_clear(self.at, target, radius) {
            // It was pushed away from its path, or something is in the way that was not there before.
            self.walker.memory.queued = self.walker.memory.queued.max(1);
        }
        let mut slow = f64::INFINITY;
        if let (Some(name), Some(end)) = (link, end) {
            let found = ground.link(&name);
            let waits = found.is_some_and(|link| link.wait);
            if far <= (f64::from(radius) * 0.5).max(step) {
                let waited = matches!(self.walker.state, WalkerState::Link { .. });
                if waits && !(waited && self.walker.memory.cross) {
                    if !waited {
                        self.walker.state = WalkerState::Link { name: name.clone(), waiting: true };
                        self.tell(Happened::WaitsAtLink(name), events);
                    }
                    (self.walker.memory.cross, self.walker.memory.stalled) = (false, 0.);
                    return;
                }
                // One after the other, and not from both ends at once.
                let on_it = busy.entry(name.clone()).or_default();
                let free = on_it
                    .iter()
                    .all(|(to, at, other)| *to == end && at.distance_to(self.at) > f64::from(radius + other));
                if free {
                    on_it.push((end, self.at, radius));
                    self.walker.memory.cross = false;
                    self.walker.state = WalkerState::Link { name: name.clone(), waiting: false };
                    self.tell(Happened::TookLink(name), events);
                    return self.cross(seconds, events);
                }
                far = 0.;
            } else if matches!(self.walker.state, WalkerState::Link { .. }) {
                // Others have pushed it away.
                self.walker.state = self.walker.on_the_way();
            }
            if waits {
                slow = far;
            }
        } else if last {
            // Whoever follows somebody stops in front of them.
            let edge = goal.filter(|_| matches!(self.walker.goal, Some(Goal::Entity(_))) && self.lead.is_none());
            let room = edge.map_or(0., |(_, other)| f64::from(other + radius));
            let left = if room > 0. { self.far(edge.map_or(target, |edge| edge.0)) - room } else { far };
            let high = self.walker.height.max(0.5);
            // In a row everybody looks for the exact place.
            let reach = if self.lead.is_some() { self.walker.reach.min(0.1) } else { self.walker.reach };
            slow = left - f64::from(reach) * 0.5;
            // The ground ends before the edge if it is made for somebody wider.
            let beside = edge.is_some() && far <= NEARLY;
            if edge.is_some() {
                slow = slow.min(far);
            }
            let full = |lead: Lead| {
                let patience = if lead.full { FULL } else { FULL + self.walker.patience };
                self.walker.memory.stalled > patience && left < lead.gap * 2.5
            };
            if self.is(Part::Marches) {
                slow = f64::INFINITY;
            } else if self.is(Part::Ends) && self.lead.is_some_and(full) {
                return self.arrive(goal, events);
            } else if let Some(why) = self.walker.memory.near {
                // Near enough to the goal itself is near enough here too, although it cannot get to it.
                let left = goal.map_or(far, |(at, other)| {
                    self.far(at) - f64::from(other) - f64::from(edge.map_or(0., |_| radius))
                });
                let there = left <= f64::from(self.walker.reach)
                    && goal.is_some_and(|goal| (self.at.y - goal.0.y).abs() <= high);
                if far <= NEARLY || there {
                    return self.halt(target, why, events);
                }
                slow = far;
            } else if (beside || left <= f64::from(reach).max(0.01)) && (self.at.y - target.y).abs() <= high {
                return self.arrive(goal, events);
            }
        }
        self.walker.memory.cross = false;
        // Fast enough, but not so fast that it cannot stop in time.
        let brake = (1.6 * f64::from(self.walker.acceleration) * slow.max(0.)).sqrt().min(slow.max(0.) / seconds);
        let way = flat(target - self.at);
        let wish = speed.min(brake);
        self.wish = if far > 1e-4 { way * (wish / far) } else { Vec2::ZERO };
        self.watch(wish, 0., seconds, events);
    }

    /// Whether it can go straight to `next` instead of first to `corner`, and that does not cost more.
    fn can_skip(&self, corner: Vec3, next: Vec3, ground: &dyn Ground) -> bool {
        let price = |from: Vec3, to: Vec3| ground.straight(from, to, self.walker.radius, &self.walker.costs);
        let Some(direct) = price(self.at, next) else { return false };
        let around = || Some(price(self.at, corner)? + price(corner, next)?);
        around().is_none_or(|around| direct <= around * 1.0001)
    }

    /// Notice when it does not get ahead. Behind its way, so much more follows.
    fn watch(&mut self, wish: f64, more: f64, seconds: f64, events: &mut Vec<Event>) {
        // Who waits for the others of its group does not want to get ahead.
        let waits = self.is(Part::Marches) && wish < f64::from(self.walker.speed) * 0.35;
        let in_group = self.is(Part::Marches);
        let walker = &mut self.walker;
        let moved = walker.memory.seen.map_or(Vec2::ZERO, |seen| flat(self.at - seen)) / seconds;
        let ahead = if wish > 0. { moved.dot(self.wish) / (wish * wish) } else { 0. };
        let weight = (seconds / PACE).min(1.) as f32;
        walker.memory.pace += (ahead.clamp(-1., 1.) as f32 - walker.memory.pace) * weight;
        // Back and forth is not nearer.
        let mut left = more as f32;
        walker.ahead().iter().fold(self.at, |from, stop| {
            left += flat(from).distance_to(flat(stop.at)) as f32;
            stop.at
        });
        if waits || walker.memory.nearest.is_none_or(|nearest| left < nearest - walker.radius * 0.5) {
            (walker.memory.nearest, walker.memory.stalled) = (Some(left), 0.);
            if walker.state == WalkerState::Stuck(Stuck::Blocked) {
                walker.state = walker.on_the_way();
            }
        } else {
            walker.memory.stalled += seconds as f32;
            // In a group one waits for the others, and goes through a gate after them.
            if walker.memory.stalled > walker.patience * if in_group { 3. } else { 1. } {
                self.give_up(Stuck::Blocked, events);
            }
        }
    }

    /// Nobody should be held up for ever where there is no room to get past each other. After a few seconds in such a
    /// place, people turn sideways.
    fn breathe(&mut self, seconds: f64) {
        let between = self.is(Part::Ends);
        let Walker { state, memory, .. } = &mut self.walker;
        if *state == WalkerState::Stuck(Stuck::Blocked) && memory.cramped || between && memory.stalled > FULL {
            memory.slim = (memory.slim + seconds as f32 / 4.).min(1.);
        } else if !memory.squeezes {
            memory.slim = (memory.slim - seconds as f32).max(0.);
        }
    }

    fn arrive(&mut self, goal: Option<(Vec3, f32)>, events: &mut Vec<Event>) {
        self.walker.memory.hold = goal.map_or(0., |(goal, _)| self.far(goal) as f32);
        self.walker.memory.queued = 0;
        self.lose();
        self.walker.state = WalkerState::Arrived;
        self.tell(Happened::Arrived, events);
    }

    /// Wait at the place nearest to the goal, or beside others who do.
    fn halt(&mut self, place: Vec3, why: NoPath, events: &mut Vec<Event>) {
        self.walker.memory.hold = self.far(place) as f32;
        (self.walker.memory.queued, self.walker.memory.stalled) = (0, 0.);
        self.lose();
        if why == NoPath::Unloaded {
            self.walker.state = WalkerState::Approaching(why);
        } else {
            self.give_up(Stuck::NoPath(why), events);
        }
    }

    /// Go straight to the other end of a link.
    fn cross(&mut self, seconds: f64, events: &mut Vec<Event>) {
        let step = f64::from(self.walker.speed) * seconds;
        let Some(end) = self.walker.ahead().get(1).map(|stop| stop.at) else {
            self.walker.state = self.walker.on_the_way();
            return;
        };
        self.crossing = true;
        let way = end - self.at;
        let far = way.length();
        self.walker.wanted = if far > 0. { way * (step.min(far) / far / seconds) } else { Vec3::ZERO };
        let near = if self.walker.moves { step } else { step.max(f64::from(self.walker.radius) * 0.5) };
        if self.walker.moves {
            self.to = if far <= step { end } else { self.at + way * (step / far) };
        }
        if far <= near {
            let on = self.walker.on_the_way();
            if let WalkerState::Link { name, .. } = std::mem::replace(&mut self.walker.state, on) {
                self.tell(Happened::LeftLink(name), events);
            }
            self.walker.memory.next += 1;
            (self.walker.memory.stalled, self.walker.memory.nearest, self.walker.memory.pace) = (0., None, 1.);
        }
    }
}

/// Not everybody can stand on the same point. Who touches somebody that has arrived there, and gets no nearer, has
/// arrived too.
fn settle(members: &mut [Member], goals: &[Option<(Vec3, f32)>], events: &mut Vec<Event>) {
    settle_near(members, goals, events);
    let key = |goal: Vec3| goal.to_array().map(f32::to_bits);
    let is_last = |member: &Member| member.walker.ahead().len() == 1 && member.walker.ahead()[0].link.is_none();
    // Who is there, and how much ground they need around each goal.
    let mut there = Vec::new();
    let mut areas: BTreeMap<[u32; 3], f64> = BTreeMap::new();
    for (i, member) in members.iter().enumerate() {
        if let (WalkerState::Arrived, Some((goal, room))) = (&member.walker.state, goals[i]) {
            there.push((i, goal));
            *areas.entry(key(goal)).or_insert(f64::from(room * room)) +=
                f64::from(member.walker.radius * member.walker.radius);
        }
    }
    if there.is_empty() {
        return;
    }
    for i in 0..members.len() {
        let member = &members[i];
        let Some((goal, _)) = goals[i].filter(|_| !member.is(Part::Marches)) else { continue };
        // Who is held up at the last corner by those who stand around it gets no nearer either.
        let waits = || {
            let is_corner = matches!(member.walker.ahead(), [Stop { link: None, .. }, _]);
            member.walker.state == WalkerState::Stuck(Stuck::Blocked) && is_corner
        };
        if !matches!(member.walker.state, WalkerState::Moving | WalkerState::Stuck(Stuck::Blocked))
            || !is_last(member) && !waits()
        {
            continue;
        }
        let radius = f64::from(member.walker.radius);
        // The radius of the crowd, if it stands as close as circles usually do.
        let area = areas.get(&key(goal)).copied().unwrap_or(0.) + radius * radius;
        let (crowd, far) = ((area / 0.7).sqrt() + radius * 0.35, member.far(goal));
        // In a narrow place they cannot stand around the goal.
        let held = member.walker.memory.pace < 0.3 && (far < crowd * 1.5 || member.walker.memory.stalled > 1.5);
        let slack = if far <= crowd { 1.3 } else { 1.15 };
        if !held && far > crowd {
            continue;
        }
        let touches = there.iter().any(|(other, its)| {
            let other = &members[*other];
            let both = radius + f64::from(other.walker.radius);
            // Two goals that are nearer than that are as good as one, and so are two sides of a house.
            member.far(other.at) < both * slack
                && (flat(goal).distance_to(flat(*its)) < both || same_house(member, other))
                && (member.at.y - other.at.y).abs() < member.walker.height
        });
        if touches {
            members[i].arrive(goals[i], events);
            members[i].wish = Vec2::ZERO;
        }
    }
}

fn same_house(one: &Member, other: &Member) -> bool {
    one.walker.memory.side.is_some() && one.walker.goal == other.walker.goal
}

/// The same for those who can only get near their goal.
fn settle_near(members: &mut [Member], goals: &[Option<(Vec3, f32)>], events: &mut Vec<Event>) {
    let stands = |member: &Member| {
        matches!(member.walker.state, WalkerState::Stuck(Stuck::NoPath(_))) && member.walker.memory.near.is_some()
            || member.walker.state == WalkerState::Approaching(NoPath::Unloaded) && member.walker.ahead().is_empty()
    };
    let there: Vec<_> =
        (0..members.len()).filter(|i| stands(&members[*i])).filter_map(|i| Some((i, goals[i]?.0))).collect();
    for i in 0..if there.is_empty() { 0 } else { members.len() } {
        let member = &members[i];
        let ([last], Some((goal, _)), Some(why)) = (member.walker.ahead(), goals[i], member.walker.memory.near) else {
            continue;
        };
        if member.walker.memory.pace > 0.3 {
            continue;
        }
        let touches = there.iter().any(|(other, its)| {
            let other = &members[*other];
            let both = f64::from(member.walker.radius + other.walker.radius);
            member.far(other.at) < both * 1.3
                && (flat(goal).distance_to(flat(*its)) < both || same_house(member, other))
                && (member.at.y - other.at.y).abs() < member.walker.height
        });
        if touches {
            let last = last.at;
            members[i].halt(last, why, events);
            members[i].wish = Vec2::ZERO;
        }
    }
}
