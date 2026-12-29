//! One batch per picture. Starts and running voices enter the same three passes.
//! Only the game thread touches this cache. Nothing belongs to the simulation.
use super::doors::Choice;
use super::obstacles::Obstacles;
use super::{Doors, Finder, Route};
use crate::game::{Place, Sound};
use crate::sound::far::{Mesh, Trail};
use crate::sound::gaps::Gaps;
use crate::sound::motion::Motion;
use crate::sound::rays::Rays;
use crate::sound::space::{ABOVE, ASIDE, Box3, Measured, solid};
use crate::sound::{Around, Ear, EchoMode, Hearing, SoundSource};
use agentengine_audio::Air;
use agentengine_core::{Aabb, Vec3};
use agentengine_reflect::Wall;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::borrow::Cow;
use std::cell::RefCell;

/// Lazily allocated in a session, also usable by the offline speaker.
pub type Shared = RefCell<Option<Box<Paths>>>;

/// A player has an explicit head and a private set of paths. The two sets
/// can share one allowance without sharing their results or their clocks.
#[derive(Clone, Copy)]
pub(in crate::sound) enum Listener {
    Scene,
    #[cfg(feature = "voice")]
    SharedScene,
    #[cfg(feature = "voice")]
    Player(Vec3, bool),
}

/// Results are kept for inspect and the overlay. A game without a loudspeaker
/// computes the same paths once when asked.
#[derive(Default)]
pub struct Paths {
    pub doors: Doors,
    pub(in crate::sound) mesh: Mesh,
    tracks: Vec<Track>,
    picture: u64,
    next: usize,
    check: usize,
    owner: usize,
    gap: usize,
    gap_turn: u8,
    pub(in crate::sound) head: Option<(Vec3, bool)>,
    pub(in crate::sound) ear: Ear,
    pub(in crate::sound) hearing: Option<Hearing>,
    sources: u64,
    poses: u64,
    preview: Vec<(Entity, Place)>,
    pub(in crate::sound) landings: Vec<(Entity, Place, Option<f32>)>,
    obstacles: Obstacles,
    layout: u64,
    pub current: bool,
    pub rays: u32,
    pub echo_rays: u32,
    pub measured: Option<Measured>,
    #[cfg(test)]
    pub factor: Option<f32>,
}

/// The wall and apparent source of one voice. `route` describes the geometry of
/// this picture, `air` follows it over the same 90 ms as the old wall.
#[derive(Default)]
pub struct Track {
    /// The number of a delayed play, whose sound can leave its source.
    play: Option<u32>,
    by: Option<Entity>,
    place: Place,
    follows: bool,
    range: Option<f32>,
    at: Vec3,
    reach: f32,
    direct: Option<Direct>,
    marked: bool,
    proven: bool,
    choice: Choice,
    gaps: Gaps,
    trail: Trail,
    /// Whether the route comes from the walking mesh.
    pub via_mesh: bool,
    /// Whether somebody still looks for a way, so that the wall is not the last word.
    pub waits: bool,
    pub wall: f32,
    pub route: Option<Route>,
    pub air: Air,
    level: f32,
    delta: Vec3,
    started: bool,
}

#[derive(Clone, Copy)]
struct Direct {
    ear: Vec3,
    at: Vec3,
    picture: u64,
    wall: Option<Wall>,
}

fn poses(around: &Around) -> u64 {
    around.world.map_or(0, |world| match around.ear {
        Ear::Flat { .. } => world.version::<Transform2>(),
        _ => world.version::<Transform>(),
    })
}

impl Paths {
    /// The answer for this source in the last picture, if it was in range.
    pub fn get(&self, sound: &Sound) -> Option<&Track> {
        self.tracks.iter().find(|track| track.matches(sound))
    }

    /// The same for a play. The answers have the order of the question, so the
    /// next one is nearly always at `next`.
    pub(in crate::sound) fn get_play(&self, sound: &Sound, play: Option<u32>, next: &mut usize) -> Option<&Track> {
        let fits = |track: &Track| track.play == play && track.matches(sound);
        if !self.tracks.get(*next).is_some_and(fits) {
            *next = self.tracks.iter().position(fits)?;
        }
        *next += 1;
        self.tracks.get(*next - 1)
    }

    #[cfg(feature = "voice")]
    pub(in crate::sound) fn forget(&mut self, by: Option<Entity>) {
        self.tracks.retain(|track| track.by != by);
    }

    /// Reparenting doesn't write a transform. Include even the sources that
    /// were out of range, since they have no track to compare against.
    pub fn remember_places(&mut self, places: impl Iterator<Item = (Entity, Place)>) {
        self.preview.clear();
        self.preview.extend(places);
    }

    /// Can inspection use the last picture's answers without another ray?
    pub fn fresh(&self, around: &Around, places: impl Iterator<Item = (Entity, Place)>) -> bool {
        let spent = std::cell::Cell::new(0);
        let ask = Rays::limited(around, &spent, 0);
        self.current
            && self.layout == self.doors.generation()
            && self.hearing == around.hearing()
            && self.ear == around.ear
            && self.head == around.head()
            && self.sources == around.world.map_or(0, World::version::<SoundSource>)
            && self.poses == poses(around)
            && places.eq(self.preview.iter().copied())
            && self.doors.matches(&ask, &around.rooms())
            && self.mesh.fresh(&ask)
            && self.obstacles.matches(&ask)
    }

    /// Validate the graph even for a game that never plays to a device.
    pub fn prepare(&mut self, ask: &Rays, rooms: &[Box3]) {
        if !self.doors.same_space(ask) {
            self.obstacles = Obstacles::default();
            self.invalidate();
        }
        if self.doors.refresh(ask, rooms) {
            self.current = false;
        }
    }

    fn invalidate(&mut self) {
        for track in &mut self.tracks {
            track.direct = None;
            track.choice = Choice::default();
            track.gaps = Gaps::default();
            track.trail = Trail::default();
            track.route = None;
        }
    }

    /// Cover the straight lines, the largest unmarked detour, the ways over
    /// the mesh and the marks in range. A cached gap may still be a quarter
    /// metre from the new endpoints.
    fn area(&self, ask: &Rays, ear: Vec3, range: f32, echo: bool) -> Aabb {
        let mut area = Aabb::new(ear, Vec3::ZERO);
        let mut trails = None;
        if !self.tracks.is_empty() {
            for track in &self.tracks {
                area = area.expand(track.at);
                trails = trails.into_iter().chain(track.trail.area()).reduce(Aabb::merge);
            }
            let margin = ASIDE[ASIDE.len() - 1].max(ABOVE[ABOVE.len() - 1]) + 0.25;
            area = area.grow(margin * f64::from(ask.metre));
        }
        if let Some(trails) = trails {
            area = area.merge(trails);
        }
        self.doors.area(area, ear, range, echo)
    }

    fn walls(&mut self, ask: &Rays, ear: Vec3, range: f32, echo: bool) {
        if !ask.physics || self.tracks.is_empty() && !echo {
            return;
        }
        let area = self.area(ask, ear, range, echo);
        let changes = self.obstacles.changes(ask, area);
        if changes.is_empty() {
            return;
        }
        self.doors.invalidate(&changes);
        for track in &mut self.tracks {
            if let Some(old) = track.direct
                && changes.iter().any(|bounds| bounds.intersects_segment(old.ear, old.at).is_some())
            {
                track.direct = None;
            }
            track.gaps.invalidate(&changes);
            track.trail.invalidate(&changes);
        }
    }

    /// Ask about all starts and updates together. A glide of one gives the
    /// instantaneous answer for inspection without a speaker.
    pub fn work<'a>(&mut self, ask: &Rays, rooms: &[Box3], sounds: impl Iterator<Item = &'a Sound>, glide: f32) {
        self.work_plays(ask, rooms, sounds.map(|sound| (sound, None, None)), glide, Listener::Scene);
    }

    /// The same for plays. The last value is for one that is still on its way:
    /// the place that its first sample left, wherever the source is by now.
    pub(in crate::sound) fn work_plays<'a>(
        &mut self,
        ask: &Rays,
        rooms: &[Box3],
        sounds: impl Iterator<Item = (&'a Sound, Option<u32>, Option<Place>)>,
        glide: f32,
        listener: Listener,
    ) {
        let around = ask.around;
        let pending = self.tracks.iter().any(|track| track.direct.is_some() && track.wall > 0.);
        self.prepare(ask, rooms);
        // With one ray and two listeners, a refresh due on an even
        // picture must still run for the listener served on odd pictures.
        if matches!(listener, Listener::Scene) || ask.remaining() != 0 {
            self.picture = self.picture.wrapping_add(1);
        }
        let (head, scene) = match listener {
            #[cfg(feature = "voice")]
            Listener::Player(ear, flat) => (Some((ear, flat)), false),
            _ => (around.head(), true),
        };
        self.head = head;
        let Some((ear, flat)) = self.head.filter(|(ear, _)| ear.is_finite()) else {
            self.tracks.clear();
            self.current = false;
            return;
        };
        self.poses = poses(around);
        self.sources = around.world.map_or(0, World::version::<SoundSource>);
        self.ear = around.ear;
        self.hearing = around.hearing();
        self.echo_rays = 0;
        self.current = true;

        // Preserve progress when a voice ends or another is inserted before it.
        // A reused entity slot has a different generation.
        let mut count = 0;
        let mut range = 0f32;
        for (sound, play, from) in sounds {
            let heard = match from {
                None => Motion::sounding(around, sound, self.head),
                Some(from) if from == sound.place => Cow::Borrowed(sound),
                Some(from) => Cow::Owned(Motion::elsewhere(sound, from)),
            };
            let Some(source) = around.ear.spatial(&heard) else { continue };
            let at = source.position;
            let far = match around.ear {
                Ear::Flat { height, .. } => sound.range.unwrap_or(height * 1.5),
                _ => source.max_distance,
            };
            let reach = far / ask.metre;
            // The camera controls the mixer's distance falloff. A separate
            // hearing.ear changes the walls and rooms, not that falloff.
            if !reach.is_finite() || reach <= 0. || !at.is_finite() || around.ear.hears(&heard).loud <= 0. {
                continue;
            }
            let rest = &self.tracks[count..];
            let exact = rest.iter().position(|old| old.play == play && (play.is_some() || old.matches(sound)));
            let previous = exact.or_else(|| {
                if play.is_none() && sound.follows && sound.by.is_some() {
                    rest.iter().position(|old| {
                        old.play.is_none() && old.follows && sound.by == old.by && old.range == sound.range
                    })
                } else {
                    None
                }
            });
            if let Some(offset) = previous {
                self.tracks.swap(count, count + offset);
            } else {
                self.tracks.push(Track::default());
                let last = self.tracks.len() - 1;
                self.tracks.swap(count, last);
            }
            let track = &mut self.tracks[count];
            track.play = play;
            // Nothing has to glide before somebody hears it.
            track.started &= from.is_none();
            (track.by, track.place, track.range) = (sound.by, sound.place, sound.range);
            track.follows = sound.follows;
            (track.at, track.reach) = (at, reach);
            range = range.max(reach);
            count += 1;
        }
        self.tracks.truncate(count);
        let echo = scene && self.hearing.is_some_and(|h| h.echo == EchoMode::Scene);
        self.walls(ask, ear, range, echo);

        // 1. Renew every due straight line first when there is room. If a
        // moving listener would spend the entire allowance on renewals every
        // picture, keep a share for the searches already under way.
        let available = ask.remaining();
        let interval = (count as u32).div_ceil(available.max(1)).saturating_add(1).max(3);
        let far = 0.25 * f64::from(ask.metre);
        let due = |track: &Track, defer: bool| {
            track.direct.is_none_or(|old| {
                if self.picture.saturating_sub(old.picture) >= u64::from(interval) {
                    return true;
                }
                if defer && old.wall.is_some() {
                    return old.at.distance_to(track.at) >= far || old.ear.distance_to(ear) >= far;
                }
                old.at != track.at || old.ear != ear
            })
        };
        // A recent blocked line can wait after a small move. Give those rays
        // to the other voices first, especially to lines that were clear.
        let defer = pending
            && count >= available as usize
            && self.tracks.iter().filter(|t| due(t, false)).count() >= available as usize;
        let limit = match available {
            all if !defer || self.tracks.iter().filter(|t| due(t, true)).count() <= all as usize => all,
            1 => u32::from(self.picture.is_multiple_of(3)),
            all => all.div_ceil(3),
        };
        let direct = ask.share(limit);
        let mut next = self.next;
        for n in 0..count {
            let index = (self.next + n) % count;
            let track = &mut self.tracks[index];
            if !due(track, defer) {
                continue;
            }
            let old = track.direct;
            if let Ok(wall) = direct.try_wall_between(ear, track.at) {
                let wall = wall.filter(|w| {
                    w.parts() && w.unit.is_finite() && w.unit > 0. && w.near.is_finite() && w.far.is_finite()
                });
                track.direct = Some(Direct { ear, at: track.at, picture: self.picture, wall });
                next = index + 1;
            } else if old.is_some_and(|p| {
                // Scene paths need exact endpoints for a clear line.
                // A moving player can retain the last level between turns,
                // but direct_at still requires a ray at the new endpoints.
                (scene || self.hearing.is_none_or(|h| h.rays == 0))
                    && p.wall.is_none()
                    && (p.at != track.at || p.ear != ear)
                    || p.at.distance_to(track.at) >= far
                    || p.ear.distance_to(ear) >= far
            }) {
                // Glide towards the conservative wall. Only a new voice may
                // jump straight to its first answer.
                track.direct = None;
                track.gaps = Gaps::default();
            }
        }
        self.next = next;

        // 2. One graph and one set of probes for every door on any of the ways.
        let blocked = !ask.physics || self.tracks.iter().any(|track| track.direct.is_some_and(|d| d.wall.is_some()));
        if blocked || echo {
            self.doors.start(ear, range, echo);
        }
        let mut unmarked = false;
        for track in &mut self.tracks {
            let wall = track.direct.and_then(|d| d.wall);
            track.marked = (wall.is_some() || !ask.physics) && self.doors.want(track.at);
            track.proven = track.route.is_some_and(|route| route.via[0].is_some());
            track.wall = wall.map_or_else(
                || if track.direct.is_none() || track.marked && !ask.physics { 1. } else { 0. },
                |wall| solid(wall, ear.distance_to(track.at) as f32),
            );
            if track.wall == 0. {
                track.gaps = Gaps::default();
                track.trail = Trail::default();
            } else if !track.marked
                && let Some(wall) = wall
            {
                track.gaps.behind(wall, ear, track.at, flat);
                unmarked |= track.gaps.needs_checks(ear, track.at);
            }
        }
        let mut owner = None;
        if blocked || echo {
            // Pick the voice before its entrance. Otherwise two rotations
            // of the same period can keep giving it the same blocked way.
            let probes = self.doors.allowance(ask.remaining(), self.picture, || {
                let index = (0..count).map(|i| (self.owner + i) % count).find(|&i| self.tracks[i].marked)?;
                let track = &self.tracks[index];
                owner = Some(index);
                Some((track.at, track.choice.turn))
            });
            self.doors.measure(&ask.share(probes), self.picture);
        }
        self.layout = self.doors.generation();

        // Prove the approach to each door before spending anything on gaps.
        // A failed or deferred proof leaves the wall in place. Exact shared
        // legs stay available even when the allowance runs out.
        let left = ask.remaining();
        // With few rays, a fraction of a turn can keep a
        // changing approach from ever finishing. Share entire turns instead.
        // Count contention, since straight lines and probes have their own
        // refresh periods and can use all the rays on intervening pictures.
        let reserve = if unmarked && left > 0 && left - left.div_ceil(4) < self.doors.approach() {
            self.gap_turn = (self.gap_turn + 1) % 4;
            if self.gap_turn == 0 { left } else { 0 }
        } else if unmarked {
            left.div_ceil(4)
        } else {
            0
        };
        let allowance = left - reserve;
        let legs = ask.share(allowance);
        // A turn spent entirely on probes or gaps has not given the
        // approach a chance. Even a blocked approach yields after one.
        if let Some(index) = owner
            && legs.remaining() > 0
        {
            let choice = &mut self.tracks[index].choice;
            choice.turn = choice.turn.wrapping_add(1);
            self.owner = index + 1;
            self.check = index;
        }
        let mut check = self.check;
        let mut limited = None;
        // A newly measured entrance may be affordable only next picture.
        // Recheck the previously established ones first during that handover.
        let keep = blocked && self.doors.keep_proven && !unmarked;
        for n in 0..if keep { count * 2 } else { count } {
            let index = (self.check + n) % count;
            let track = &mut self.tracks[index];
            if keep && track.proven != (n < count) {
                continue;
            }
            let before = legs.remaining();
            track.route = if track.marked {
                let route = self.doors.for_voice(&legs, allowance, ear, track.at, track.reach, &mut track.choice);
                if self.doors.limited() {
                    limited.get_or_insert(index + 1);
                }
                route
            } else {
                None
            };
            if legs.remaining() < before {
                // A voice that got only the tail of another's turn gets
                // first use of the next one. Never hold a whole turn twice.
                check = if before < allowance && legs.remaining() == 0 && track.route.is_none() {
                    index
                } else {
                    index + 1
                };
            }
        }
        // Alternatives can use up the work allowance without spending rays.
        self.check = limited.unwrap_or(check);
        if echo {
            self.doors.listen(&legs, ear);
        }

        // 3. The unmarked edges, then the walking mesh. A search stopped in
        // mid-leg continues next picture, starting with the next waiting sound.
        let mut next = self.gap;
        self.mesh = Mesh::default();
        // A known way over the mesh needs only its two ends. Check them
        // before new searches can use up the rays.
        for track in &mut self.tracks {
            if track.route.is_none() && track.trail.is_open() {
                self.mesh.route(ask, &mut track.trail, ear, track.at, track.reach);
            }
        }
        for n in 0..count {
            let index = (self.gap + n) % count;
            let track = &mut self.tracks[index];
            let mut path = track.route.take();
            track.via_mesh = false;
            let mut asked = false;
            // Spend only spare approach rays on the precise edge of a
            // shutter. All voices have had their ordinary turn by now.
            if track.marked && ask.physics {
                self.doors.refine(&legs, &track.choice, ear, track.at, track.reach, &mut path);
            }
            if path.is_none()
                && (!track.marked || self.doors.measured(track.at) && legs.remaining() > 0)
                && let Some(wall) = track.direct.and_then(|d| d.wall)
            {
                if track.marked {
                    track.gaps.behind(wall, ear, track.at, flat);
                }
                let (before, searches) = (ask.remaining(), self.mesh.searches);
                path = track.gaps.routes(&ask.share(96), ear, track.at, track.reach);
                let closed = |way: &Route| track.marked && self.doors.crosses_closed(track.at, way);
                let shut = path.as_ref().is_some_and(closed);
                if shut || path.is_none() && (track.gaps.failed() || track.trail.is_open()) {
                    asked = true;
                    path = self.mesh.route(ask, &mut track.trail, ear, track.at, track.reach);
                    path = path.filter(|way| !closed(way));
                    track.via_mesh = path.is_some();
                }
                if ask.remaining() < before || self.mesh.searches > searches {
                    next = index + 1;
                }
            }
            #[cfg(test)]
            if let (Some(route), Some(factor)) = (&mut path, self.factor) {
                (route.loss, route.treble) = super::loss(route.detour, route.open, factor);
            }
            track.waits = path.is_none()
                && ask.physics
                && (track.direct.is_none()
                    || track.marked && (!self.doors.measured(track.at) || legs.remaining() == 0)
                    || track.gaps.needs_checks(ear, track.at)
                    || asked && self.mesh.waits(&track.trail));
            track.route = path.map(|way| way.and_wall(track.wall, ask.metre));
            track.follow(glide);
        }
        self.gap = next;
        if self.mesh.searches > 0 {
            // A new way can reach outside the old box. Record those walls
            // now, so that one removed before the next picture is seen.
            let area = self.area(ask, ear, range, echo);
            self.obstacles.changes(ask, area);
        }
        self.rays = ask.spent.get();
    }
}

impl Track {
    #[cfg(all(feature = "voice", not(feature = "packaged")))]
    pub(in crate::sound) fn direct_at(&self, ear: Vec3, at: Vec3) -> bool {
        self.wall == 0.
            && self.route.is_none()
            && self.direct.is_some_and(|d| d.wall.is_none() && d.ear == ear && d.at == at)
    }

    fn matches(&self, sound: &Sound) -> bool {
        self.by == sound.by && self.place == sound.place && self.range == sound.range && self.follows == sound.follows
    }

    fn follow(&mut self, glide: f32) {
        let goal = self.route.as_ref().map_or_else(|| Air::behind(self.wall), Route::air);
        let offset = goal.from.map_or(Vec3::ZERO, |from| from - self.at);
        if !self.started || glide >= 1. {
            self.started = true;
            self.delta = offset;
            self.air = goal;
            self.level = goal.gain;
            return;
        }
        self.delta = self.delta.lerp(offset, f64::from(glide));
        if self.delta.length_squared() < 1e-10 && goal.from.is_none() {
            self.delta = Vec3::ZERO;
        }
        self.air.from = (self.delta != Vec3::ZERO).then_some(self.at + self.delta);
        if self.direct.is_none() {
            // Keep the conservative response to a deferred straight check.
            self.air.gain += (goal.gain - self.air.gain) * glide;
            self.level = self.air.gain;
        } else {
            // A slit can go from almost sealed to a direct line in one
            // step. Follow the level in dB with two 90 ms poles so a
            // change of path starts and ends smoothly in either direction.
            self.level *= (goal.gain / self.level).powf(glide);
            self.air.gain *= (self.level / self.air.gain).powf(glide);
        }
        // Interpolate reciprocal cutoff so an open path (infinity) is finite here.
        let current = self.air.cutoff_hz.recip();
        let filtered = current + (goal.cutoff_hz.recip() - current) * glide;
        self.air.cutoff_hz = if filtered < 1e-8 { f32::INFINITY } else { filtered.recip() };
        if (goal.gain - self.air.gain).abs() < 1e-5
            && (goal.gain - self.level).abs() < 1e-5
            && (goal.cutoff_hz.recip() - filtered).abs() < 1e-8
        {
            self.level = goal.gain;
            self.air.gain = goal.gain;
            self.air.cutoff_hz = goal.cutoff_hz;
        }
    }
}

impl Hearing {
    pub(crate) fn routes(self) -> bool {
        self.walls && self.doors
    }
}
