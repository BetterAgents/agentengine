//! The X,Z grid belongs to the map index. An empty live world still has a whole grid to show.
#[cfg(all(test, not(feature = "packaged")))]
mod tests;

use super::{Align, Camera, Canvas, Eye, Fonts, caption, fonts};
use agentengine_core::{Color, Rect2, Tick, Vec2, Vec3};
use agentengine_scene::{Anchor, Cell, Map};
use agentengine_world::Entity;
use std::collections::BTreeMap;

const AWAY: Color = Color::hex(0xafc5dcff);
const LIVE: Color = Color::hex(0x51efadff);
const ARRIVING: Color = Color::hex(0xffc55bff);
const LEAVING: Color = Color::hex(0xff7d82ff);
const HELD: Color = Color::hex(0xd6a1ffff);
const ANCHOR: Color = Color::hex(0x56e3ffff);
const DARK: Color = Color::hex(0x0c1624ff);

fn square(cell: &Cell, side: f64) -> Option<Rect2> {
    let Cell::Grid(x, z) = *cell else { return None };
    let corner = |n| (f64::from(n) * side) as f32;
    Some(Rect2::new(Vec2::new(corner(x), corner(z)), Vec2::splat(side as f32)))
}

/// A door belongs to the place it leads to, even when its entity lives in a different cell.
fn markers(map: &Map) -> impl Iterator<Item = (Entity, Vec3, Option<&Cell>)> {
    let world = &map.world;
    let anchors = world.all::<Anchor>().map(|(id, _)| (id, world.global(id).origin, None));
    let doors = map.cells().flat_map(move |place| {
        map.entrances(place).filter_map(move |door| {
            let position = world.contains(door).then(|| world.global(door).origin);
            Some((door, position?, Some(place)))
        })
    });
    anchors.chain(doors).filter(|(_, at, _)| at.is_finite())
}

pub(super) fn above(map: &Map, aspect: f64) -> Eye {
    let squares = map.cells().filter_map(|cell| square(cell, map.cell_size()));
    let mut grid = squares.reduce(Rect2::merge).unwrap_or_default();
    // An anchor outside the grid can explain why every cell is away.
    for (_, at, _) in markers(map) {
        grid = grid.expand(Vec2::new(at.x, at.z));
    }
    let middle = grid.get_center();
    let at = Vec3::new(middle.x, 0., middle.y);
    // Leave room for the key and for the caption of a sheet.
    let height = (grid.size.y() / 0.82).max(grid.size.x() / (aspect * 0.92)).max(0.01);
    let distance = height.max(1000.);
    let lens = Camera { far: (distance * 2.) as f32, ..Camera::ortho(height as f32) };
    Eye::looking(at + Vec3::UP * distance, at, lens)
}

#[derive(Clone, Copy)]
struct State {
    live: bool,
    leaving: Option<Tick>,
    arriving: Option<Tick>,
    holds: u32,
}

impl State {
    fn ink(self) -> Color {
        match (self.leaving, self.arriving, self.live) {
            (Some(_), ..) => LEAVING,
            (_, Some(_), _) => ARRIVING,
            (_, _, true) => LIVE,
            _ => AWAY,
        }
    }

    fn label(self, mut name: String) -> String {
        if let Some(tick) = self.leaving {
            name.push_str(&format!("  out t{}", tick.0));
        }
        if let Some(tick) = self.arriving {
            name.push_str(&format!("  in t{}", tick.0));
        }
        if self.holds > 0 {
            name.push_str(&format!("  held {}", self.holds));
        }
        name
    }
}

/// Labels are in pixels, including in an enlarged part. Give markers and changing cells
/// room first. On a dense grid leave some addresses out instead of printing over them.
struct Labels<'a> {
    canvas: &'a mut Canvas,
    fonts: &'a mut Fonts,
    area: Rect2,
    size: f32,
    taken: Vec<Rect2>,
}

impl Labels<'_> {
    fn width(&mut self, text: &str) -> f32 {
        self.fonts.get_string_size(fonts::TEXT, text, Align::Left, -1., self.size as u16).map_or(0., |s| s.x)
    }

    fn key(&mut self, map: &Map, detail: &str, ink: Color) {
        let size = self.size;
        let strip = Rect2::new(self.area.position, Vec2::new(self.area.size.x, size * 2.));
        self.canvas.draw_rect(strip, DARK.with_alpha(0.92), true, -1., false);
        self.taken.push(strip);
        let mut at = strip.position + Vec2::new(size, size * 1.35);
        for (ink, text) in [
            (AWAY, "away"),
            (LIVE, "live"),
            (ARRIVING, "arriving"),
            (LEAVING, "leaving"),
            (HELD, "held"),
            (ANCHOR, "● anchor"),
            (Color::WHITE, "□ door"),
        ] {
            self.canvas.draw_string(fonts::TEXT, at, text, Align::Left, -1., size as u16, ink);
            at.x += self.width(text) + size;
        }
        let title = format!("{}    tick {}    {} m / cell", map.name(), map.tick().0, map.cell_size());
        let mut edge = strip.end().x - size;
        for (text, ink) in [(detail, ink), (title.as_str(), Color::WHITE)] {
            let x = edge - self.width(text);
            if x >= at.x && !text.is_empty() {
                let base = Vec2::new(x, at.y);
                self.canvas.draw_string(fonts::TEXT, base, text, Align::Left, -1., size as u16, ink);
                edge = x - size * 2.;
            }
        }
    }

    fn put(&mut self, mut at: Vec2, text: &str, color: Color) -> bool {
        let size = Vec2::new(self.width(text) + self.size, self.size * 1.5);
        if size.x > self.area.size.x {
            return false;
        }
        // A small cell can lie closer to an edge than half its name.
        at.x = at.x.max(self.area.position.x + size.x * 0.5).min(self.area.end().x - size.x * 0.5);
        let rect = Rect2::new(at - size * 0.5, size);
        if !self.area.encloses(rect) || self.taken.iter().any(|other| other.intersects(rect)) {
            return false;
        }
        self.taken.push(rect.grow(1.));
        caption(self.canvas, self.fonts, text, Vec2::new(at.x, rect.end().y), self.size, color, Align::Center);
        true
    }

    fn marker(&mut self, at: Vec2, text: &str, door: Option<State>) {
        let r = self.size * 0.45;
        let rect = Rect2::new(at - Vec2::splat(r), Vec2::splat(r * 2.));
        self.taken.push(rect.grow(2.));
        let color = if let Some(state) = door {
            self.canvas.draw_rect(rect.grow(2.), DARK, true, -1., false);
            self.canvas.draw_rect(rect, if state.holds > 0 { HELD } else { Color::WHITE }, true, -1., false);
            self.canvas.draw_rect(rect.grow(-2.), state.ink(), true, -1., false);
            Color::WHITE
        } else {
            self.canvas.draw_circle(at, r + 2., DARK, true, -1., true);
            self.canvas.draw_circle(at, r, ANCHOR, true, -1., true);
            ANCHOR
        };
        let offset = Vec2::new(0., self.size * 1.6);
        if !self.put(at - offset, text, color) {
            self.put(at + offset, text, color);
        }
    }
}

pub(super) fn draw(
    map: &Map,
    eye: &Eye,
    canvas: &mut Canvas,
    fonts: &mut Fonts,
    pixels: Vec2,
    area: Rect2,
    unit: f32,
    overview: bool,
) {
    // A held cell can be on its way out with another arrival booked already.
    let leaving: BTreeMap<_, _> = map.pending().filter(|b| b.last && !b.arriving).map(|b| (&b.cell, b.tick)).collect();
    let state = |cell: &Cell| {
        let live = map.is_live(cell);
        let leaving = leaving.get(cell).copied();
        let arriving = map.arrival(cell).filter(|_| !live || leaving.is_some());
        State { live, leaving, arriving, holds: map.holds(cell) }
    };
    let size = (14. * unit).max(10.).min(area.size.x / 32.).round().max(6.);
    let project = |at| eye.project(at, pixels).filter(|p| p.is_finite() && area.has_point(*p));
    let ground = |p: Vec2| Vec3::new(p.x, 0., p.y);
    // Shared edges and subpixel cells need the most informative color on top.
    let mut grid: Vec<_> =
        map.cells().filter_map(|cell| Some((cell, square(cell, map.cell_size())?, state(cell)))).collect();
    grid.sort_by_key(|&(_, _, s)| (s.holds > 0, s.leaving.is_some() || s.arriving.is_some(), s.live));
    let mut addresses = Vec::new();
    if overview {
        canvas.draw_rect(area, DARK.with_alpha(0.6), true, -1., false);
    }
    for (cell, tile, state) in grid {
        let ink = state.ink();
        let (a, b) = (tile.position, tile.end());
        let positions = if overview {
            let Some(at) = eye.project(ground(a), pixels) else { continue };
            let Some(end) = eye.project(ground(b), pixels) else { continue };
            let rect = Rect2::new(at, end - at);
            let visible = area.intersection(rect);
            if !visible.has_area() {
                continue;
            }
            let side = rect.size.x;
            if side < 7. {
                // Isolated cells at the ends of a large gap must still be visible.
                let dot = Rect2::new(rect.get_center() - Vec2::splat(2.), Vec2::splat(4.));
                canvas.draw_rect(dot, if state.holds > 0 { HELD } else { ink }, true, -1., false);
            } else {
                canvas.draw_rect(rect, ink.with_alpha(if ink == AWAY { 0.12 } else { 0.35 }), true, -1., false);
                canvas.draw_rect(rect.grow(-1.), ink, false, unit.max(1.), false);
                if state.holds > 0 {
                    canvas.draw_rect(rect.grow(-3.), HELD, false, 3. * unit, false);
                }
            }
            // Even a crop that misses the cell's centre needs its address.
            let center = visible.get_center();
            let offset = Vec2::new(0., visible.size.y * 0.5 - size);
            let room = offset.y > size;
            [Some(center), room.then_some(center - offset), room.then_some(center + offset)]
        } else {
            let points = [a, Vec2::new(b.x, a.y), b, Vec2::new(a.x, b.y), a];
            for edge in points.windows(2) {
                if let Some((p, q)) = eye.project_line(ground(edge[0]), ground(edge[1]), pixels)
                    && area.intersects(Rect2::new(p, q - p).abs().grow(2.))
                {
                    let rim = if state.holds > 0 { HELD } else { DARK.with_alpha(0.65) };
                    canvas.draw_line(p, q, rim, 4. * unit, true);
                    canvas.draw_line(p, q, ink, 1.6 * unit, true);
                }
            }
            [0.5, 0.2, 0.8].map(|fraction| project(ground(a.lerp(b, fraction))))
        };
        if positions.iter().any(Option::is_some) {
            addresses.push((positions, cell, state));
        }
    }
    let mut labels = Labels { canvas, fonts, area, size, taken: Vec::new() };
    if overview {
        labels.key(map, "+X →    +Z ↓", Color::WHITE);
    } else if let Some(cell) = map.at(eye.place.origin) {
        // The eye can be inside a cell whose centre and edges are all out of sight.
        let state = state(&cell);
        labels.key(map, &state.label(format!("eye  {cell}")), state.ink());
    } else {
        labels.key(map, "", Color::WHITE);
    }
    for (id, at, place) in markers(map) {
        let Some(at) = project(if overview { Vec3::new(at.x, 0., at.z) } else { at }) else { continue };
        let mut text = map.world.label(id);
        if let Some(Cell::Place(name)) = place {
            text = format!("{text} / {name}");
        }
        let door = place.map(state);
        if let Some(state) = door {
            text = state.label(text);
        }
        labels.marker(at, &text, door);
    }
    for (positions, cell, state) in addresses.into_iter().rev() {
        let text = cell.to_string();
        let detail = state.label(text.clone());
        let mut put = |text: &str| positions.iter().flatten().any(|&at| labels.put(at, text, state.ink()));
        if !put(&detail) && detail != text {
            put(&text);
        }
    }
}
