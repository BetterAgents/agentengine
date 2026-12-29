//! The way of each sound to the ear, as `inspect` tells it. It reads what the speaker has found.
use super::Marks;
use crate::any::AnyGame;
use crate::game::Place;
use crate::library::Library;
use crate::session::Session;
use crate::sound::{Ear, Sounding, place_of};
use agentengine_core::{Color, Vec2, Vec3};

const STRAIGHT: Color = Color::rgb(0.45, 0.95, 0.4);
const AROUND: Color = Color::rgb(1., 0.85, 0.25);
const WALL: Color = Color::rgb(1., 0.4, 0.3);
const SILENT: Color = Color::rgb(0.72, 0.74, 0.78);

/// `own` is the view of the player, where a cross at the eye would only be in the way.
pub(crate) fn draw(session: &Session<dyn AnyGame>, camera: Ear, own: bool, library: &Library, marks: &mut Marks) {
    let loudness = session.preferences().loudness();
    let (metre, (ear, mut all)) = session
        .heard_from(camera, |around| (around.metre(), session.now.sounds(around, session.tick, library, loudness)));
    let Some(ear) = ear else { return };
    if !(own && matches!(camera, Ear::Space(eye) if eye.origin == ear)) {
        for way in [Vec3::RIGHT, Vec3::UP, Vec3::BACK].map(|way| way * f64::from(0.4 * metre)) {
            marks.line(ear - way, ear + way, Color::WHITE);
        }
        marks.label(ear, "ear", Color::WHITE);
    }
    // The later ones cover the earlier ones.
    all.sort_by_key(|sound| sound.silent.is_none());
    let mut doors = Vec::new();
    for sound in &all {
        let Some(at) = point(sound.place) else { continue };
        let ink = ink(sound);
        marks.label(at, label(sound), ink);
        if sound.silent.is_some() || sound.pending || sound.heard.distance.is_none() {
            continue;
        }
        if let Some(route) = &sound.route {
            route.points().windows(2).for_each(|ends| marks.line(ends[0], ends[1], ink));
            for door in route.via.into_iter().flatten().filter(|door| !doors.contains(door)).collect::<Vec<_>>() {
                doors.push(door);
                let world = session.world().filter(|world| world.contains(door));
                if let Some((world, at)) = world.and_then(|world| Some((world, point(place_of(world, door))?))) {
                    marks.label(at, world.label(door), AROUND);
                }
            }
        } else {
            // What is late comes from where it was.
            let from = sound.moving.as_ref().filter(|moving| moving.late > 0.).map_or(at, |moving| moving.place);
            marks.line(ear, from, ink);
        }
    }
}

fn point(place: Place) -> Option<Vec3> {
    match place {
        Place::At(at) => Some(at),
        Place::Flat(at) => Some(Vec3::new(at.x, at.y, 0.)),
        Place::Everywhere => None,
    }
}

fn ink(sound: &Sounding) -> Color {
    if sound.silent.is_some() || sound.pending {
        SILENT
    } else if sound.route.is_some() {
        AROUND
    } else if sound.wall > 0.02 {
        WALL
    } else {
        STRAIGHT
    }
}

fn label(sound: &Sounding) -> String {
    let who = if sound.by.is_empty() || sound.by == sound.name {
        sound.name.clone()
    } else {
        format!("{}: {}", sound.by, sound.name)
    };
    if sound.far {
        return format!("{who}, too far");
    }
    if let Some(why) = &sound.silent {
        return format!("{who}, silent: {why}");
    }
    if sound.pending {
        return format!("{who}, waits for a ray");
    }
    let mut label = format!("{who} {:.0} dB", (20. * sound.loud.log10()).round() + 0.);
    if let Some(route) = sound.route.as_ref().filter(|route| route.open < 0.995) {
        label += &format!(", {:.0} % open", route.open * 100.);
    }
    if let Some(moving) = sound.moving.as_ref().filter(|moving| moving.late >= 0.001) {
        label += &format!(", {:.0} ms late", moving.late * 1000.);
    }
    label
}

pub(crate) fn legend(corner: Vec2, width: f32, unit: f32, mut label: impl FnMut(&str, Vec2, f32, Color)) {
    let size = (13. * unit).min(width / 36.).clamp(6., 20.);
    let entries = [("Straight", STRAIGHT), ("Door or gap", AROUND), ("Through a wall", WALL), ("Not heard", SILENT)];
    for (i, (text, ink)) in entries.into_iter().enumerate() {
        label(text, corner + Vec2::new(size * 8. * (0.6 + i as f32), size * 2.), size, ink);
    }
}
