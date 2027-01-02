//! Exclusive playback of a sequence. The world on screen is temporary. Only the authored
//! endpoints reach the world that resumes play, even if a rig or animation has been running.
use crate::{Camera, Frame, Sequence, Step, Tuning, animation, frame::fonts};
use agentengine_canvas::{Align, TextOptions};
use agentengine_core::{Color, Fault, Rect2, Reload, Vec2, closest};
use agentengine_reflect::{Reader, Reflect, Shape, Shapes, Value};
use agentengine_scene::sequence::Beat;
use agentengine_scene::{Edits, Scenes};
use agentengine_world::{Entity, Transform, World};
use std::collections::BTreeMap;

/// Put this in the game state. During playback, give the world to [Self::play] instead of
/// ordinary controls, AI and physics. Save and load it with the game.
#[derive(Clone, Default, Reflect)]
pub struct Cutscene {
    active: bool,
    skip: bool,
    /// Name of the beat on screen, for `until intro/label == reveal`.
    pub label: String,
    /// Ticks shown of this beat.
    pub elapsed: u32,
    /// Speaker and line, also visible to an agent.
    pub line: String,
    /// The entity name stays the same in every language.
    #[reflect(default)]
    pub speaker: String,
    pub fade: f32,
    from: f32,
    #[reflect(memory)]
    starts: BTreeMap<String, Transform>,
    #[reflect(memory)]
    done: Vec<String>,
    #[reflect(memory)]
    resume: Option<Box<Resume>>,
    /// Only labels present at the start may run. Adding or renaming a beat needs a restart.
    #[reflect(memory)]
    labels: Vec<String>,
    music: Option<String>,
    heat: Option<f32>,
    voices: Vec<Entity>,
}

// A live edit must reach this world in the same operation as the one on screen.
// Otherwise a save or recording made before the next tick would silently lose it.
#[derive(Clone)]
struct Resume(World);

impl Reflect for Resume {
    fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut dyn std::any::Any)) {
        visit(self);
        visit(&mut self.0);
    }
    fn to_value(&self) -> Value {
        self.0.to_value()
    }
    fn to_save(&self) -> Value {
        self.0.to_save()
    }
    fn hash_state(&self, hash: &mut agentengine_reflect::StateHash) {
        self.0.hash_state(hash);
    }
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        World::from_value(value, reader).map(Self)
    }
    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        self.0.set_at(path, value, reader);
    }
    fn describe(shapes: &mut Shapes) -> Shape {
        World::describe(shapes)
    }
}

pub(crate) fn reload(game: &mut dyn crate::any::AnyGame, scenes: &Scenes, edits: &Edits) -> Result<(), Vec<Fault>> {
    let mut result = Ok(());
    game.visit_mut(&mut |item| {
        if result.is_ok()
            && let Some(held) = item.downcast_mut::<Resume>()
        {
            result = scenes.clone().reload(&mut held.0, edits).map(drop);
        }
    });
    result
}

impl Cutscene {
    /// Begin on the next call to [Self::play]. Default is idle.
    pub fn start() -> Self {
        Self { active: true, ..Self::default() }
    }
    pub fn active(&self) -> bool {
        self.active
    }
    /// Finish on the next step. Calling this when idle does nothing.
    pub fn skip(&mut self) {
        self.skip = self.active;
    }

    /// Play one tick. A wait ends as soon as `ready` says yes, on skip, or with a fault
    /// after its deadline. Each hook runs once on entry, including during skip. Use it
    /// to change fields outside this world, such as quest progress.
    pub fn play<C>(
        &mut self,
        file: &'static Tuning<Sequence>,
        world: &mut World,
        step: &mut Step<C>,
        mut ready: impl FnMut(&str, &World) -> bool,
        mut hook: impl FnMut(&str),
    ) {
        if !self.active {
            return;
        }
        step.waits();
        let sequence = match file.try_get() {
            Ok(value) => value,
            Err(faults) => {
                for fault in faults {
                    let mut issue = fault.clone();
                    issue.fix.push_str(". Correct the file and restart the scene");
                    step.fault(issue);
                }
                return self.finish(world, step);
            }
        };
        let resume = &mut self.resume.get_or_insert_with(|| Box::new(Resume(world.clone()))).0;
        if self.labels.is_empty() {
            self.labels.extend(sequence.beat.iter().map(|beat| beat.label.clone()));
        }
        let pending = |label: &String, done: &[String]| self.labels.contains(label) && !done.contains(label);
        // Finish the current beat first. A live edit may have moved a pending beat before it.
        let playing = !self.label.is_empty() && !self.done.contains(&self.label);
        let current = sequence.beat.iter().find(|b| b.label == self.label).filter(|_| playing);
        if playing && current.is_none() {
            step.fault(
                Fault::new(format!("the current beat `{}` disappeared", self.label))
                    .at(file.path(), 0)
                    .fix("restore its label or restart. Playback continues with unfinished beats"),
            );
        }
        for beat in current.into_iter().chain(&sequence.beat) {
            if !pending(&beat.label, &self.done) {
                continue;
            }
            let fault = |mut f: Fault| {
                if !f.cause.starts_with("beat `") {
                    f.cause = format!("beat `{}`: {}", beat.label, f.cause);
                }
                if f.file.is_empty() {
                    f.file = file.path().into();
                }
                f
            };
            let first = self.label != beat.label;
            if first {
                self.label.clone_from(&beat.label);
                self.elapsed = 0;
                self.starts.clear();
                self.from = self.fade;
                if !beat.hook.is_empty() {
                    hook(&beat.hook);
                }
                if let Some(name) = &beat.music {
                    self.music = Some(name.clone());
                }
                self.heat = beat.heat.or(self.heat);
                enter(beat, world, step, &mut self.voices, self.skip, fault);
            }
            if let Some(name) = &self.music {
                if name.is_empty() {
                    step.silence();
                } else {
                    step.music(name);
                }
            }
            if let Some(heat) = self.heat {
                step.heat(heat);
            }
            let ticks = beat.ticks();
            self.elapsed = self.elapsed.saturating_add(1).min(ticks);
            let met = !beat.wait.is_empty() && !self.skip && ready(&beat.wait, world);
            let end = self.skip || met || self.elapsed == ticks;
            if !self.skip {
                let weight = if end { 1. } else { f64::from(self.elapsed) / f64::from(ticks) };
                for issue in beat.pose(world, &mut self.starts, weight) {
                    step.fault(fault(issue));
                }
                if let Some(to) = beat.fade {
                    self.fade = self.from + (to - self.from) * weight as f32;
                }
                self.speaker.clone_from(&beat.speaker);
                self.line = if beat.speaker.is_empty() || beat.say.is_empty() {
                    beat.say.clone()
                } else {
                    format!("{}: {}", beat.speaker, beat.say)
                };
                step.told.scene_caption = Some((self.label.clone(), self.speaker.clone(), self.line.clone()));
                step.told.scene_dark = self.fade > 0.6;
                if !end {
                    return;
                }
                if !met && !beat.wait.is_empty() {
                    step.fault(fault(
                        Fault::new(format!("timed out waiting for `{}` after {ticks} ticks", beat.wait))
                            .fix("check the predicate or increase seconds, playback continues"),
                    ));
                }
            }
            for issue in beat.pose(resume, &mut BTreeMap::new(), 1.) {
                if self.skip {
                    step.fault(fault(issue));
                }
            }
            self.done.push(beat.label.clone());
            if !self.skip && sequence.beat.iter().any(|b| pending(&b.label, &self.done)) {
                return;
            }
        }
        if self.elapsed > 1 {
            step.told.scene_caption = None;
        }
        self.finish(world, step);
    }

    fn finish<C>(&mut self, world: &mut World, step: &mut Step<C>) {
        for who in &self.voices {
            step.hush(world, *who);
        }
        if let Some(resume) = self.resume.take() {
            *world = resume.0;
            step.cut_all();
        }
        *self = Self::default();
    }

    /// Subtitles and a fade to black. For a different presentation read `line` and `fade`.
    pub fn draw(&self, frame: &mut Frame) {
        if self.fade > 0. {
            frame.rect(Rect2::new(Vec2::ZERO, frame.size), Color::BLACK.with_alpha(f64::from(self.fade)));
        }
        if !self.line.is_empty() {
            let translated = frame.languages.map(|(texts, lang)| texts.subtitle(lang, &self.speaker, &self.line));
            let line = translated.as_deref().unwrap_or(&self.line);
            let width = (frame.size.x - 48.).max(1.);
            let align = Align::Center;
            let flags = TextOptions::default().breaks;
            let size = if frame.text_width(line, 30.) > width * 2. { 24 } else { 30 };
            let lines =
                frame.fonts.borrow_mut().get_multiline_string_size(fonts::TEXT, line, align, width, size, -1, flags);
            let height = lines.map_or(40., |v| v.y) + 24.;
            let y = frame.size.y - height - 22.;
            frame.rect(Rect2::new(Vec2::new(0., y), Vec2::new(frame.size.x, height)), Color::BLACK.with_alpha(0.8));
            let baseline = Vec2::new(24., y + 12. + f32::from(size));
            frame.canvas.draw_multiline_string(fonts::TEXT, baseline, line, align, width, size, -1, Color::WHITE);
        }
    }
}

fn actor(world: &World, name: &str) -> Result<Entity, Fault> {
    world.find(name).ok_or_else(|| {
        let advice = closest(name, world.entities().filter_map(|e| world.name(e)));
        Fault::new(format!("no entity `{name}`")).fix(if advice.is_empty() {
            "name an entity in the scene".into()
        } else {
            advice
        })
    })
}

fn enter<C>(
    beat: &Beat,
    world: &mut World,
    step: &mut Step<C>,
    voices: &mut Vec<Entity>,
    skip: bool,
    fault: impl Fn(Fault) -> Fault,
) {
    if !beat.camera.is_empty() {
        match actor(world, &beat.camera) {
            Ok(who) if world.has::<Camera>(who) => {
                if !skip {
                    step.camera(world, who, beat.blend);
                }
            }
            Ok(_) => step.fault(fault(
                Fault::new(format!("`{}` has no camera", beat.camera)).fix("add camera = {} to that entity"),
            )),
            Err(f) => step.fault(fault(f)),
        }
    }
    for (name, state) in &beat.animations {
        if let Err(f) = actor(world, name).and_then(|e| {
            if skip && world.has::<animation::Animator>(e) { Ok(()) } else { animation::play(world, e, state, 0.1) }
        }) {
            step.fault(fault(f));
        }
    }
    if !beat.voice.is_empty() {
        match actor(world, &beat.speaker) {
            Ok(_) if skip => {}
            Ok(who) => {
                step.say(world, who, &beat.voice);
                voices.push(who);
            }
            Err(f) => step.fault(fault(f)),
        }
    }
    if skip {
        return;
    }
    if !beat.sound.is_empty() {
        step.sound(&beat.sound, ());
    }
    if !beat.effect.is_empty() {
        step.effect(world, &beat.effect, beat.at);
    }
}

#[cfg(test)]
mod tests;
