//! Pictures that a game paints while it runs, for the things in its scene: [`Frame::paint`] and [`Frame::pixels`].
//!
//! Each picture of the game says anew what is on them, so equal states look equal. Only what has changed is drawn again.
use crate::frame::{Flat, Painter2, fonts, rounded, write};
use crate::{Frame, portrait};
use agentengine_canvas::{Align, Canvas, Draw, Font, Image};
use agentengine_core::{Color, Fault, Rect2, Vec2, jobs};
use agentengine_reflect::closest;
use agentengine_render::Texture;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

pub(crate) mod press;

/// How the name of one begins where a material asks for it.
pub(crate) const PREFIX: &str = "paint:";
/// Pixels of a side, which every card can draw.
const WIDEST: u32 = 4096;
/// In place of one that nobody has painted, as for a missing file.
pub(crate) const MISSING: Color = Color::rgb(1., 0., 0.8);

/// A picture in the scene while it is painted, see [`Frame::paint`]. It has the short methods of a [`Frame`].
pub struct Page<'a> {
    /// For everything that the short methods do not do.
    pub canvas: Canvas,
    /// In pixels. The upper left corner is zero, x goes right and y down.
    pub size: Vec2,
    images: Vec<String>,
    split: usize,
    measure: &'a dyn Fn(Font, &str, f32) -> f32,
}

impl Page<'_> {
    /// `at` is the upper left corner of the line, and `size` its height.
    pub fn text(&mut self, text: &str, at: Vec2, size: f32, color: Color) {
        self.write(fonts::TEXT, text, at, size, color, Align::Left);
    }
    /// `at` is the upper middle.
    pub fn text_centered(&mut self, text: &str, at: Vec2, size: f32, color: Color) {
        self.write(fonts::TEXT, text, at, size, color, Align::Center);
    }
    /// `at` is the upper right corner.
    pub fn text_right(&mut self, text: &str, at: Vec2, size: f32, color: Color) {
        self.write(fonts::TEXT, text, at, size, color, Align::Right);
    }
    /// A text of one line in any font, such as `fonts::TITLE`. `at` is on its upper edge.
    pub fn write(&mut self, font: Font, text: &str, at: Vec2, size: f32, color: Color, align: Align) {
        write(&mut self.canvas, font, text, at, size, color, align);
    }
    /// How wide a text of this size is.
    pub fn text_width(&self, text: &str, size: f32) -> f32 {
        self.width_of(fonts::TEXT, text, size)
    }
    pub fn rect(&mut self, rect: Rect2, color: Color) {
        self.canvas.draw_rect(rect, color, true, -1., false);
    }
    /// With round corners.
    pub fn rounded(&mut self, rect: Rect2, radius: f32, color: Color) {
        rounded(&mut self.canvas, rect, radius, color);
    }
    pub fn circle(&mut self, center: Vec2, radius: f32, color: Color) {
        self.canvas.draw_circle(center, radius, color, true, -1., true);
    }
    pub fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Color) {
        self.canvas.draw_line(from, to, color, width, true);
    }
    /// A picture below `assets`.
    pub fn image(&mut self, file: &str, rect: Rect2, tint: Color) {
        self.canvas.draw_texture_rect(&Image::new(file, 1, 1), rect, false, tint, false);
        self.images.push(file.into());
    }
    /// The same as [`text_width`](Self::text_width) for any font.
    pub fn width_of(&self, font: Font, text: &str, size: f32) -> f32 {
        (self.measure)(font, text, size)
    }
    /// Draw in metres, as on a map: `center` is in the middle, and `height` metres fit from the lower to the upper edge.
    /// Y is up.
    pub fn flat(&mut self, center: Vec2, height: f64) -> Painter2<'_> {
        let flat = Flat::new(center, height, self.size);
        Painter2 { canvas: &mut self.canvas, images: &mut self.images, split: &mut self.split, flat }
    }
}

/// What is on one of them.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Content {
    Canvas(Canvas),
    /// RGBA, row by row.
    Pixels(Arc<[u8]>),
    Plain(Color),
}

/// One that the game has painted for this picture.
pub(crate) struct Paint {
    name: String,
    size: [u32; 2],
    content: Content,
    images: Vec<String>,
}

impl Frame<'_> {
    /// Paint a picture for the scene, such as a radar, a clock or a name on a door. A material shows it with
    /// `texture = "paint:radar"`, and `mesh.screen` is a good shape for it. `size` is in pixels.
    ///
    /// Call it in every picture, also when nothing is new: only what has changed is drawn again. The page is clear at
    /// first, so begin with a [`rect`](Page::rect) over all of it.
    ///
    /// ```
    /// # use agentengine_game::prelude::*;
    /// # fn draw(frame: &mut Frame, coins: u32) {
    /// frame.paint("counter", [256, 128], |page: &mut Page| {
    ///     page.rect(Rect2::new(Vec2::ZERO, page.size), Color::hex(0x06140cff));
    ///     page.text_centered(&format!("{coins}"), Vec2::new(128., 20.), 80., Color::WHITE);
    /// });
    /// # }
    /// ```
    pub fn paint(&mut self, name: &str, size: [u32; 2], draw: impl FnOnce(&mut Page)) {
        let Some(name) = self.paper(name, size) else { return };
        let measure = |font: Font, text: &str, size: f32| self.width_of(font, text, size);
        let whole = Vec2::new(size[0] as f32, size[1] as f32);
        let mut page = Page { canvas: Canvas::default(), size: whole, images: Vec::new(), split: 0, measure: &measure };
        draw(&mut page);
        let canvas = page.canvas;
        let mut images: Vec<String> = Vec::new();
        for command in &canvas.commands {
            images.extend(if let Draw::Image { image, .. } = command { Some(image.path.to_string()) } else { None });
        }
        if let Some(image) = images.iter().find(|image| is_drawn(image)) {
            self.faults.push(
                Fault::new(format!("`{PREFIX}{name}` shows `{image}`, which is drawn in the same moment"))
                    .fix("show files on it, and what is alive beside it on a mesh of its own"),
            );
        }
        images.retain(|image| !is_drawn(image));
        self.paints.push(Paint { name, size, content: Content::Canvas(canvas), images });
    }

    /// The same from a color for each pixel, for noise, maps of heights and fields. `color` gets x to the right and y
    /// down. It is asked again only when `key` is another one: give everything that it depends on, such as
    /// `(self.seed, self.level)`.
    pub fn pixels(&mut self, name: &str, size: [u32; 2], key: impl Hash, color: impl Fn(u32, u32) -> Color + Sync) {
        let Some(name) = self.paper(name, size) else { return };
        let mut hasher = DefaultHasher::new();
        (size, key).hash(&mut hasher);
        let key = hasher.finish();
        let known = self.library.papers().pixels(&name, key);
        let pixels = known.unwrap_or_else(|| {
            let rows: Vec<u32> = (0..size[1]).collect();
            let row = |y: &u32| (0..size[0]).flat_map(|x| color(x, *y).to_rgba32().to_be_bytes()).collect::<Vec<u8>>();
            let made: Arc<[u8]> = jobs::map(&rows, row).concat().into();
            self.library.papers().keep(&name, key, made.clone());
            made
        });
        self.paints.push(Paint { name, size, content: Content::Pixels(pixels), images: Vec::new() });
    }

    /// The name without its prefix, if something can be painted so.
    fn paper(&mut self, name: &str, size: [u32; 2]) -> Option<String> {
        let name = name.strip_prefix(PREFIX).unwrap_or(name);
        if size.iter().any(|side| !(1..=WIDEST).contains(side)) {
            self.faults.push(
                Fault::new(format!("`{PREFIX}{name}` cannot be {} x {} pixels", size[0], size[1]))
                    .fix(format!("give it 1 to {WIDEST} pixels on each side")),
            );
            // So nobody says besides that it was not painted.
            let (name, content) = (name.to_owned(), Content::Plain(MISSING));
            self.paints.retain(|paint| paint.name != name);
            self.paints.push(Paint { name, size: [1; 2], content, images: Vec::new() });
            return None;
        }
        if let Some(at) = self.paints.iter().position(|paint| paint.name == name) {
            self.paints.remove(at);
            self.faults.push(
                Fault::new(format!("`{PREFIX}{name}` is painted twice in one picture, and only the last is shown"))
                    .fix("give each its own name, or paint it once with everything that is on it"),
            );
        }
        Some(name.to_owned())
    }
}

/// Whether an image is made by the picture itself, so that a page cannot have it.
fn is_drawn(image: &str) -> bool {
    image.starts_with(PREFIX) || portrait::is_alive(image)
}

/// A page on its way to the card.
pub struct Sheet {
    pub(crate) name: String,
    /// What the materials have.
    pub(crate) texture: Texture,
    pub(crate) content: Content,
    /// The canvas or the interface show it too.
    pub(crate) on_canvas: bool,
}

#[derive(Default)]
struct Known {
    /// Who holds on to it shows it: the materials, and for a while the renderer.
    page: Weak<[u32; 2]>,
    /// As long as it is painted.
    own: Option<Arc<[u32; 2]>>,
    pixels: Option<(u64, Arc<[u8]>)>,
}

impl Known {
    fn is_used(&self) -> bool {
        self.page.strong_count() > usize::from(self.own.is_some())
    }
    fn texture(&self) -> Option<Texture> {
        self.page.upgrade().map(Texture::Page)
    }
}

/// What a library knows of them.
#[derive(Default)]
pub(crate) struct Papers {
    all: BTreeMap<String, Known>,
    version: u32,
}

impl Papers {
    /// Another one when materials have to ask again for their textures, because one has another size.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Files have changed, and materials ask again anyway.
    pub fn clear(&mut self) {
        self.all.clear();
    }

    /// For a material.
    pub fn texture(&mut self, name: &str) -> Texture {
        let known = self.all.entry(name.to_owned()).or_default();
        known.texture().unwrap_or_else(|| {
            let page = Arc::new([1; 2]);
            known.page = Arc::downgrade(&page);
            Texture::Page(page)
        })
    }

    fn pixels(&self, name: &str, key: u64) -> Option<Arc<[u8]>> {
        self.all.get(name)?.pixels.as_ref().filter(|(own, _)| *own == key).map(|(_, pixels)| pixels.clone())
    }
    fn keep(&mut self, name: &str, key: u64, pixels: Arc<[u8]>) {
        self.all.entry(name.to_owned()).or_default().pixels = Some((key, pixels));
    }

    /// Take over how large they are, before the materials ask, and forget what is neither painted nor asked for.
    pub fn lay(&mut self, paints: &[Paint]) {
        for paint in paints {
            let known = self.all.entry(paint.name.clone()).or_default();
            known.own = known.page.upgrade().filter(|page| **page == paint.size).or_else(|| {
                self.version += u32::from(known.is_used());
                let page = Arc::new(paint.size);
                known.page = Arc::downgrade(&page);
                Some(page)
            });
        }
        if self.all.len() > paints.len() {
            let painted: BTreeSet<&str> = paints.iter().map(|paint| paint.name.as_str()).collect();
            self.all.retain(|name, known| {
                if !painted.contains(name.as_str()) {
                    known.own = None;
                }
                known.page.strong_count() > 0
            });
        }
    }

    /// All that somebody shows. `on_canvas` are the names there, and `plain` is for those that nobody has painted.
    pub fn sheets(&self, paints: Vec<Paint>, on_canvas: &BTreeSet<String>, plain: Color) -> Vec<Sheet> {
        let mut painted: BTreeMap<String, Content> = BTreeMap::new();
        painted.extend(paints.into_iter().map(|paint| (paint.name, paint.content)));
        let shown = self.all.iter().filter(|(name, known)| known.is_used() || on_canvas.contains(*name));
        let sheet = |(name, known): (&String, &Known)| {
            Some(Sheet {
                name: name.clone(),
                texture: known.texture()?,
                content: painted.remove(name).unwrap_or(Content::Plain(plain)),
                on_canvas: on_canvas.contains(name),
            })
        };
        shown.filter_map(sheet).collect()
    }
}

/// The files that the pages show which somebody sees.
pub(crate) fn files<'a>(
    paints: &'a [Paint],
    library: &crate::library::Library,
    on_canvas: &BTreeSet<String>,
) -> Vec<&'a String> {
    let papers = library.papers();
    let is_shown = |name: &String| on_canvas.contains(name) || papers.all.get(name).is_some_and(Known::is_used);
    paints.iter().filter(|paint| is_shown(&paint.name)).flat_map(|paint| &paint.images).collect()
}

/// What is wrong with those that are seen and that nobody has painted. `of` names who has a texture in the scene.
pub(crate) fn unpainted(
    paints: &[Paint],
    library: &crate::library::Library,
    on_canvas: &BTreeSet<String>,
    of: impl Fn(&str, &Texture) -> Option<String>,
) -> Vec<Fault> {
    let is_painted = |name: &str| paints.iter().any(|paint| paint.name == name);
    let fault = |name: &str, who: &str| {
        let near = closest(name, paints.iter().map(|paint| paint.name.as_str()));
        let call = format!("call `frame.paint(\"{name}\", [640, 360], |page| ..)` in every `draw`");
        let fix = if near.is_empty() { call } else { format!("{near}, or {call}") };
        Fault::new(format!("{who} shows `{PREFIX}{name}`, which `draw` has not painted in this picture")).fix(fix)
    };
    // Whoever looks for them asks the library too.
    let used: Vec<(String, Texture)> = {
        let papers = library.papers();
        let used = papers.all.iter().filter(|(name, known)| known.is_used() && !is_painted(name));
        used.filter_map(|(name, known)| Some((name.clone(), known.texture()?))).collect()
    };
    let used = used.iter().filter_map(|(name, texture)| Some(fault(name, &format!("`{}`", of(name, texture)?))));
    let drawn = on_canvas.iter().filter(|name| !is_painted(name)).map(|name| fault(name, "the canvas"));
    used.chain(drawn).collect()
}

#[cfg(test)]
mod tests;
