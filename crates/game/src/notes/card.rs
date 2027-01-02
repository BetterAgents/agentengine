//! The card on which the player writes what is wrong, and the marks of what is meant. It describes, and does nothing.
use crate::tune::theme;
use agentengine_core::{Color, Rect2, Vec2};
use agentengine_ui::{Align, Anchor, Theme, Ui};

/// For somebody without a keyboard, and for whoever is quicker with the mouse.
pub const WORDS: [&str; 8] =
    ["too fast", "too slow", "too hard", "too easy", "looks wrong", "sounds wrong", "stuck", "unclear"];

/// What the player wants now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Keep,
    /// The same, and an empty card goes away.
    End,
    Drop,
    /// The card goes to the other edge, because it covers something.
    Turn,
}

/// What is on it, and what came of it.
#[derive(Default)]
pub struct Page {
    pub text: String,
    /// In pixels of the picture.
    pub at: Vec2,
    /// What is there, in words.
    pub name: String,
    /// What the pointer is on now, with its place.
    pub over: Option<(String, Rect2)>,
    /// Where a stick has moved the point, which no pointer shows.
    pub aim: Option<Vec2>,
    pub is_above: bool,
    /// They hold a gamepad.
    pub pad: bool,
    /// Words are there and somebody wants to drop them. That takes a second press.
    pub sure: bool,
    /// The field wants the keys back after a click on the picture.
    pub to_field: bool,
    pub todo: Option<Do>,
    /// Why it could not be kept.
    pub fault: String,
}

/// As the panel of `tune`, with larger letters: the player sits further away than whoever makes the game.
pub fn larger() -> Theme {
    let mut theme = theme();
    theme.text.caption = 12.5;
    theme.text.body = 14.5;
    theme.space.control = 32.;
    theme
}

impl Page {
    pub fn describe(&mut self, ui: &mut Ui, scale: f32) {
        let window = ui.size();
        let accent = ui.theme().colors.accent;
        if let Some((name, rect)) = &self.over {
            corners(ui, name, rect, scale);
        }
        let at = self.at * f64::from(1. / scale);
        target(ui, at, accent);
        if let Some(aim) = self.aim {
            cross(ui, aim * f64::from(1. / scale));
        }
        let width = (window.x - 20.).min(620.);
        let low = window.y < 400.;
        ui.anchor(if self.is_above { Anchor::Top } else { Anchor::Bottom }).id("note");
        ui.width(width).max_height(window.y - 20.).padding(if low { 8 } else { 12 }).gap(8).panel(|ui| {
            ui.id("head").gap(8).align(Align::Center).row(|ui| {
                ui.strong().label("What is wrong here?");
                let hint = match (&self.name, self.pad) {
                    (name, _) if !name.is_empty() => format!("at {name}"),
                    (_, true) => "left stick and right trigger: point at it".into(),
                    _ => "click what you mean".into(),
                };
                ui.grow(1).id("at").caption(hint);
                let (name, tip) =
                    if self.is_above { ("Down", "To the lower edge") } else { ("Up", "To the upper edge") };
                ui.quiet().height(26).padding_xy(8, 0).no_focus().tip(tip).id("side");
                if ui.button(name).clicked() {
                    self.todo = Some(Do::Turn);
                }
            });
            if !self.pad {
                ui.autofocus();
            }
            let before = self.text.clone();
            let field = ui.id("text").placeholder("say it in your words").text_field("", &mut self.text);
            if field.changed() && self.text != before {
                (self.sure, self.fault) = (false, String::new());
            }
            if field.submitted() {
                self.todo = Some(Do::Keep);
            }
            if std::mem::take(&mut self.to_field) {
                ui.focus("note/text");
            }
            if !low || self.pad {
                ui.id("words").gap(4).wrap().row(|ui| {
                    for (i, word) in WORDS.into_iter().enumerate() {
                        let is_there = self.text.contains(word);
                        ui.height(28).padding_xy(9, 0).selected(is_there);
                        if i == 0 && self.pad {
                            ui.autofocus();
                        }
                        if ui.button(word).clicked() {
                            turn(&mut self.text, word);
                            (self.sure, self.to_field) = (false, !self.pad);
                        }
                    }
                });
            }
            if !self.fault.is_empty() {
                ui.color(agentengine_ui::Tone::Bad).id("fault").paragraph(&self.fault);
            }
            ui.id("foot").gap(8).align(Align::Center).row(|ui| {
                if window.x < 560. {
                    ui.spacer();
                } else {
                    ui.grow(1).id("who").caption("The agent gets this moment with it.");
                }
                let (drop, keep) = if self.pad { ("Drop (B)", "Keep (Start)") } else { ("Drop (Esc)", "Keep (Enter)") };
                if self.sure {
                    ui.color(agentengine_ui::Tone::Warn);
                }
                let drop = if self.sure { "Press again to drop it" } else { drop };
                if ui.id("drop").height(30).button(drop).clicked() {
                    self.todo = Some(Do::Drop);
                }
                ui.primary().height(30).id("keep").enabled(!self.text.trim().is_empty());
                if ui.button(keep).clicked() {
                    self.todo = Some(Do::Keep);
                }
            });
        });
    }
}

/// Put a word to the others, or take it away again.
fn turn(text: &mut String, word: &str) {
    if let Some(at) = text.find(word) {
        let end = at + word.len();
        let left = text[..at].trim_end().trim_end_matches(',').to_owned();
        let right = text[end..].trim_start_matches(',').trim_start().to_owned();
        let between = if left.is_empty() || right.is_empty() { "" } else { ", " };
        *text = format!("{left}{between}{right}");
    } else {
        let between = if text.trim().is_empty() { "" } else { ", " };
        *text = format!("{}{between}{word}", text.trim_end());
    }
}

/// Where the note points. Light between dark, so that it is seen on everything.
fn target(ui: &mut Ui, at: Vec2, accent: Color) {
    const SIDE: f64 = 56.;
    // An anchor keeps the margin of the theme, which the place must not have.
    let margin = ui.theme().space.margin;
    ui.anchor(Anchor::TopLeft).offset(at.x - margin - SIDE as f32 / 2., at.y - margin - SIDE as f32 / 2.).id("point");
    ui.canvas(SIDE, SIDE, |canvas, size| {
        let middle = size * 0.5;
        canvas.draw_circle(middle, 22., Color { a: 0.7, ..Color::BLACK }, false, 6., true);
        canvas.draw_circle(middle, 22., accent, false, 2.5, true);
    });
}

/// A small cross, for hands that have no mouse.
fn cross(ui: &mut Ui, at: Vec2) {
    const SIDE: f64 = 28.;
    let margin = ui.theme().space.margin;
    ui.anchor(Anchor::TopLeft).offset(at.x - margin - SIDE as f32 / 2., at.y - margin - SIDE as f32 / 2.).id("aim");
    ui.canvas(SIDE, SIDE, |canvas, size| {
        let middle = size * 0.5;
        for (color, width) in [(Color { a: 0.7, ..Color::BLACK }, 5.), (Color::WHITE, 2.)] {
            for way in [Vec2::new(1., 0.), Vec2::new(-1., 0.), Vec2::new(0., 1.), Vec2::new(0., -1.)] {
                canvas.draw_polyline(&[middle + way * 4., middle + way * 12.], color, width, true);
            }
        }
    });
}

/// Four corners around what the pointer is on, with its name.
fn corners(ui: &mut Ui, name: &str, rect: &Rect2, scale: f32) {
    let margin = ui.theme().space.margin;
    let (window, part) = (ui.size(), f64::from(1. / scale));
    let at = (rect.position * part - Vec2::new(6., 6.)).max(Vec2::new(4., 4.)).min(window - Vec2::new(28., 28.));
    let end = (rect.end() * part + Vec2::new(6., 6.)).min(window - Vec2::new(4., 4.));
    let size = (end - at).max(Vec2::new(24., 24.));
    let color = Color { a: 0.9, ..ui.theme().colors.text };
    ui.anchor(Anchor::TopLeft).offset(at.x - margin, at.y - margin).id("mark");
    ui.canvas(size.x, size.y, |canvas, size| {
        let long = (size.x.min(size.y) * 0.28).clamp(6., 26.);
        for (corner, x, y) in [
            (Vec2::new(1., 1.), 1., 1.),
            (Vec2::new(size.x - 1., 1.), -1., 1.),
            (Vec2::new(1., size.y - 1.), 1., -1.),
            (size - Vec2::new(1., 1.), -1., -1.),
        ] {
            let points = [corner + Vec2::new(long * x, 0.), corner, corner + Vec2::new(0., long * y)];
            canvas.draw_polyline(&points, Color { a: 0.55, ..Color::BLACK }, 4., true);
            canvas.draw_polyline(&points, color, 2., true);
        }
    });
    let below = (at.y + size.y - 6.).min(window.y - 40.);
    ui.anchor(Anchor::TopLeft).offset(at.x.max(margin) - margin, below).id("mark-name").on_picture();
    ui.strong().label(name);
}

/// A line over the game that wants nothing, such as that a note is kept.
pub fn line(ui: &mut Ui, text: &str) {
    ui.anchor(Anchor::Bottom).id("note-line").padding_xy(14, 8).panel(|ui| ui.label(text));
}

#[test]
fn a_word_comes_and_goes() {
    let mut text = String::from("the boat is ");
    turn(&mut text, "too fast");
    assert_eq!(text, "the boat is, too fast");
    turn(&mut text, "stuck");
    turn(&mut text, "too fast");
    assert_eq!(text, "the boat is, stuck");
    turn(&mut text, "the boat is");
    assert_eq!(text, "stuck");
}
