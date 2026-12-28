//! One batch per picture. Starts and running voices enter the same three passes.
//! Only the game thread touches this cache. Nothing belongs to the simulation.
use super::{Doors, Finder, Route};
use crate::game::{Place, Sound};
use crate::sound::far::Mesh;
use crate::sound::gaps::Gaps;
use crate::sound::rays::Rays;
use crate::sound::space::{Box3, Measured, solid};
use crate::sound::{Around, Ear, EchoMode, Hearing};
use agentengine_audio::Air;
use agentengine_core::Vec3;
use agentengine_reflect::Wall;
use agentengine_world::{Entity, Transform, Transform2, World};
use std::cell::RefCell;

/// Lazily allocated in a session, also usable by the offline speaker.
pub type Shared = RefCell<Option<Box<Paths>>>;

/// Results are kept for inspect and the overlay. A game without a loudspeaker
/// computes the same paths once when asked.
#[derive(Default)]
pub struct Paths {
    pub doors: Doors,
    mesh: Mesh,
    tracks: Vec<Track>,
    picture: u64,
    next: usize,
    gap: usize,
    head: Option<(Vec3, bool)>,
    shapes: u64,
    poses: u64,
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
    by: Option<Entity>,
    place: Place,
    range: Option<f32>,
    at: Vec3,
    reach: f32,
    direct: Option<Direct>,
    marked: bool,
    gaps: Gaps,
    pub wall: f32,
    pub route: Option<Route>,
    pub air: Air,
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

fn versions(world: Option<&World>, flat: bool) -> (u64, u64) {
    let Some(world) = world else { return (0, 0) };
    #[cfg(feature = "physics-flat")]
    if flat {
        return (world.version::<agentengine_physics::Collider2>(), world.version::<Transform2>());
    }
    #[cfg(feature = "physics")]
    if !flat {
        return (world.version::<agentengine_physics::Collider>(), world.version::<Transform>());
    }
    (0, if flat { world.version::<Transform2>() } else { world.version::<Transform>() })
}

impl Paths {
    /// The answer for this source in the last picture, if it was in range.
    pub fn get(&self, sound: &Sound) -> Option<&Track> {
        self.tracks.iter().find(|track| track.matches(sound))
    }

    /// Can inspection use the last picture's answers without another ray?
    pub fn fresh(&self, around: &Around) -> bool {
        self.current
            && self.layout == self.doors.generation()
            && self.head == around.head()
            && (self.shapes, self.poses) == versions(around.world, matches!(around.ear, Ear::Flat { .. }))
    }

    /// Validate the graph even for a game that never plays to a device.
    pub fn prepare(&mut self, ask: &Rays, rooms: &[Box3]) {
        if self.doors.refresh(ask, rooms) {
            self.current = false;
            self.invalidate();
        }
    }

    fn invalidate(&mut self) {
        for track in &mut self.tracks {
            track.direct = None;
            track.gaps = Gaps::default();
            track.route = None;
        }
    }

    /// Ask about all starts and updates together. A glide of one gives the
    /// instantaneous answer for inspection without a speaker.
    pub fn work<'a>(&mut self, ask: &Rays, rooms: &[Box3], sounds: impl Iterator<Item = &'a Sound>, glide: f32) {
        let around = ask.around;
        self.prepare(ask, rooms);
        self.picture = self.picture.wrapping_add(1);
        self.head = around.head();
        let Some((ear, flat)) = self.head.filter(|(ear, _)| ear.is_finite()) else {
            self.tracks.clear();
            return;
        };
        let (shapes, poses) = versions(around.world, flat);
        let moved = self.poses != poses;
        if shapes != self.shapes {
            self.doors.invalidate();
            self.invalidate();
        }
        (self.shapes, self.poses) = (shapes, poses);
        self.current = true;

        // Preserve progress when a voice ends or another is inserted before it.
        // A reused entity slot has a different generation.
        let mut count = 0;
        let mut range = 0f32;
        for sound in sounds {
            let Some(source) = around.ear.spatial(sound) else { continue };
            let at = source.position;
            let far = match around.ear {
                Ear::Flat { height, .. } => sound.range.unwrap_or(height * 1.5),
                _ => source.max_distance,
            };
            let reach = far / ask.metre;
            if !reach.is_finite()
                || reach <= 0.
                || !at.is_finite()
                || ear.distance_to(at) >= f64::from(far)
                || around.ear.hears(sound).loud <= 0.01
            {
                continue;
            }
            if let Some(offset) = self.tracks[count..].iter().position(|old| {
                old.matches(sound) || sound.by.is_some() && sound.by == old.by && old.range == sound.range
            }) {
                self.tracks.swap(count, count + offset);
            } else {
                self.tracks.push(Track::default());
                let last = self.tracks.len() - 1;
                self.tracks.swap(count, last);
            }
            let track = &mut self.tracks[count];
            (track.by, track.place, track.range) = (sound.by, sound.place, sound.range);
            (track.at, track.reach) = (at, reach);
            range = range.max(reach);
            count += 1;
        }
        self.tracks.truncate(count);

        // 1. All straight lines first. Spread renewals out when there are
        // more voices than rays, leaving time for the interrupted searches.
        let interval = (count as u32).div_ceil(ask.remaining().max(1)).saturating_add(1).max(3);
        let check_motion = moved && ask.remaining() as usize >= count + 5;
        let mut next = self.next;
        for n in 0..count {
            let index = (self.next + n) % count;
            let track = &mut self.tracks[index];
            let old = track.direct;
            let due = old.is_none_or(|old| {
                check_motion
                    || old.at != track.at
                    || old.ear != ear
                    || self.picture.saturating_sub(old.picture) >= u64::from(interval)
            });
            if !due {
                continue;
            }
            if let Ok(wall) = ask.try_wall_between(ear, track.at) {
                let wall = wall.filter(|w| {
                    w.parts() && w.unit.is_finite() && w.unit > 0. && w.near.is_finite() && w.far.is_finite()
                });
                track.direct = Some(Direct { ear, at: track.at, picture: self.picture, wall });
                next = index + 1;
            } else if old.is_some_and(|p| {
                let far = 0.25 * f64::from(ask.metre);
                p.at.distance_to(track.at) >= far || p.ear.distance_to(ear) >= far
            }) {
                track.direct = None;
                track.gaps = Gaps::default();
                track.started = false;
            }
        }
        self.next = next;

        // 2. One graph and one set of probes for every door on any of the ways.
        let echo = around.hearing().is_some_and(|h| h.echo == EchoMode::Scene);
        let blocked = !ask.physics || self.tracks.iter().any(|track| track.direct.is_some_and(|d| d.wall.is_some()));
        if blocked || echo {
            self.doors.start(ear, range, echo);
        }
        for track in &mut self.tracks {
            let wall = track.direct.and_then(|d| d.wall);
            track.marked = (wall.is_some() || !ask.physics) && self.doors.want(track.at);
            track.wall = wall.map_or_else(
                || if track.marked && !ask.physics { 1. } else { 0. },
                |wall| solid(wall, ear.distance_to(track.at) as f32),
            );
            if track.wall == 0. {
                track.gaps = Gaps::default();
            }
        }
        if blocked || echo {
            self.doors.measure(ask, self.picture);
        }
        self.layout = self.doors.generation();

        // 3. The unmarked edges, then the walking mesh. A search stopped in
        // mid-leg continues next picture, starting with the next waiting sound.
        let mut next = self.gap;
        let mut far = 0;
        for n in 0..count {
            let index = (self.gap + n) % count;
            let track = &mut self.tracks[index];
            let mut path = if track.marked { self.doors.routes(ask, ear, track.at, track.reach) } else { None };
            if path.is_none()
                && let Some(wall) = track.direct.and_then(|d| d.wall)
            {
                track.gaps.behind(wall, ear, track.at, flat, moved);
                let before = ask.remaining();
                path = track.gaps.routes(&ask.share(96), ear, track.at, track.reach);
                if path.is_none() && track.gaps.failed() && ask.remaining() > 0 && far < 2 {
                    far += 1;
                    next = index + 1;
                    path = self.mesh.routes(ask, ear, track.at, track.reach);
                }
                if ask.remaining() < before {
                    next = index + 1;
                }
            }
            #[cfg(test)]
            if let (Some(route), Some(factor)) = (&mut path, self.factor) {
                route.loss = super::loss(route.detour, route.open, factor);
            }
            track.route = path.map(|way| way.and_wall(track.wall, ask.metre));
            track.follow(glide);
        }
        self.gap = next;
        self.rays = ask.spent.get();
    }
}

impl Track {
    fn matches(&self, sound: &Sound) -> bool {
        self.by == sound.by && self.place == sound.place && self.range == sound.range
    }

    fn follow(&mut self, glide: f32) {
        let goal = self.route.as_ref().map_or_else(|| Air::behind(self.wall), Route::air);
        let offset = goal.from.map_or(Vec3::ZERO, |from| from - self.at);
        if !self.started || glide >= 1. {
            self.started = true;
            self.delta = offset;
            self.air = goal;
            return;
        }
        self.delta = self.delta.lerp(offset, f64::from(glide));
        if self.delta.length_squared() < 1e-10 && goal.from.is_none() {
            self.delta = Vec3::ZERO;
        }
        self.air.from = (self.delta != Vec3::ZERO).then_some(self.at + self.delta);
        self.air.gain += (goal.gain - self.air.gain) * glide;
        // Interpolate reciprocal cutoff so an open path (infinity) is finite here.
        let current = self.air.cutoff_hz.recip();
        let filtered = current + (goal.cutoff_hz.recip() - current) * glide;
        self.air.cutoff_hz = if filtered < 1e-8 { f32::INFINITY } else { filtered.recip() };
        if (goal.gain - self.air.gain).abs() < 1e-5 && (goal.cutoff_hz.recip() - filtered).abs() < 1e-8 {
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
