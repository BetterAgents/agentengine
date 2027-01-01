//! Plays the tape once more and looks at it: at the state after each tick, and now and then at a picture.
use super::art::Art;
use super::events::Events;
use super::eye::{self, Eyes, Who, player_of};
use super::ground::Grounds;
use super::hands::Page;
use super::solid::Solids;
use super::sources::Sources;
use super::tape::{Hands, Moment, Tape};
use super::text::Texts;
use super::{Facts, Flaw, Flaws, Topic};
use crate::any::AnyGame;
use crate::game::Game;
use crate::host::Host;
use crate::picture::split::{Area, areas};
use crate::picture::{BLIND, Pixels, Shot};
use crate::rig;
use agentengine_core::{Fault, Result, Tick, Vec2};
use agentengine_reflect::Reflect;
use agentengine_world::Entity;
use std::collections::{BTreeMap, BTreeSet};

/// So many pictures of a run are looked at, if it is long.
const PICTURES: usize = 56;
/// Seconds without any change are long.
const STILL: f64 = 3.;

/// How bright the pictures of a view are.
#[derive(Default)]
struct Light {
    /// Since which tick it is so, and how many pictures have said it.
    dark: Option<(u64, u32)>,
    burnt: Option<(u64, u32)>,
}

/// Whether anything changes between pictures.
#[derive(Default)]
struct Still {
    since: Option<u64>,
    before: Vec<[u8; 3]>,
}

/// What is remembered of one view. Most games have one, and each player of a divided picture has their own.
#[derive(Default)]
struct Sight {
    eyes: Eyes,
    grounds: Grounds,
    light: Light,
    /// Whom its player moves.
    who: Option<Entity>,
}

/// Rows of cells in which the light is measured.
const ROWS: usize = 90;

/// The mean colors of the cells of a part of a picture.
fn cells(pixels: &Pixels, area: Area) -> Vec<[u8; 3]> {
    let wide = pixels.width as usize;
    let [left, top] = area.corner.map(|side| side as usize);
    let [w, h] = area.size.map(|side| side as usize);
    let side = (h / ROWS).max(1);
    let (columns, rows) = (w / side, h / side);
    let mut all = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        for column in 0..columns {
            let mut sum = [0_u32; 3];
            for y in row * side..(row + 1) * side {
                let from = ((top + y) * wide + left + column * side) * 4;
                for pixel in pixels.rgba[from..from + side * 4].as_chunks::<4>().0 {
                    (0..3).for_each(|i| sum[i] += u32::from(pixel[i]));
                }
            }
            all.push(sum.map(|v| (v / (side * side) as u32) as u8));
        }
    }
    all
}

impl Light {
    /// `of` names the view in a divided picture.
    fn look(&mut self, now: &[[u8; 3]], tick: u64, scene: bool, of: &str, flaws: &mut Flaws) {
        let mut luma: Vec<u32> = now
            .iter()
            .map(|c| (u32::from(c[0]) * 299 + u32::from(c[1]) * 587 + u32::from(c[2]) * 114) / 1000)
            .collect();
        luma.sort_unstable();
        let at = |part: f64| luma.get((luma.len() as f64 * part) as usize).copied().unwrap_or(255);
        let white = now.iter().filter(|c| c.iter().all(|v| *v >= 246)).count() as f64 / now.len().max(1) as f64;
        let count = |slot: &mut Option<(u64, u32)>, is_so: bool| -> Option<(u64, u32)> {
            *slot = is_so.then(|| slot.map_or((tick, 1), |(since, count)| (since, count + 1)));
            slot.filter(|(since, count)| *count >= 3 && tick - since >= 90)
        };
        if let Some((since, _)) = count(&mut self.dark, at(0.95) < 38) {
            let flaw = Flaw::new(Topic::Picture, "too dark", 0.55, if at(0.99) < 38 { 0.9 } else { 0.7 })
                .of(of.strip_prefix(" of ").unwrap_or_default())
                .at(since, None)
                .what(format!(
                    "the picture{of} is nearly black: 95 % of it has less than {} % of the brightness",
                    at(0.95) * 100 / 255 + 1
                ))
                .fix("raise `sky.ambient`, add lamps near what matters, or choose a brighter `sky.mood`")
                .seek("light");
            flaws.add(flaw);
        }
        if let Some((since, _)) = count(&mut self.burnt, scene && white > 0.25) {
            let flaw = Flaw::new(Topic::Picture, "burnt out", 0.5, 0.85)
                .of(of.strip_prefix(" of ").unwrap_or_default())
                .at(since, None)
                .what(format!("{:.0} % of the picture{of} are plain white, without any drawing in it", white * 100.))
                .fix("lower the energy of the sun and the lamps, or the colors of what is lit by them")
                .seek("light");
            flaws.add(flaw);
        }
    }
}

impl Still {
    fn look(&mut self, now: Vec<[u8; 3]>, tick: u64, menu: bool, flaws: &mut Flaws) {
        let changes = self.before.len() != now.len()
            || self.before.iter().zip(&now).any(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 2));
        self.before = now;
        if changes {
            self.since = None;
        } else {
            let since = *self.since.get_or_insert(tick);
            let seconds = (tick - since) as f64 * Tick::DT;
            if seconds >= STILL {
                flaws.0.retain(|one| !(one.fault == "still" && one.tick == since));
                let weight = if menu { 0.25 } else { 0.45 };
                let flaw = Flaw::new(Topic::Picture, "still", weight, 0.85)
                    .at(since, None)
                    .what(format!("nothing on the screen moves for {seconds:.0} s"))
                    .fix("let something live: a figure that breathes, leaves or water that move, dust in the light");
                flaws.add(flaw);
            }
        }
    }
}

fn named(text: &str) -> String {
    text.split('`').nth(1).unwrap_or_default().to_owned()
}
/// Whether two sentences are about one thing: `figure x: no clip` and `the animator of x: no clip` are.
fn is_told(cause: &str, text: &str) -> bool {
    let tail = cause.split_once(": ").map_or(cause, |(_, tail)| tail);
    text.contains(cause) || tail.len() > 12 && text.contains(tail)
}
/// Whether something is only missing because the file that has it could not be read.
fn follows(place: &str, cause: &str) -> bool {
    let file = place.rsplit('/').next().unwrap_or_default();
    let name = file.split('.').next().unwrap_or_default();
    !name.is_empty() && cause.contains("has no") && cause.contains(&format!("`{name}`"))
}

/// The input of a tape, each once: actions, axes and commands.
fn inputs<G: Game>(tape: &Tape<G>) -> Vec<String> {
    let mut all = BTreeSet::new();
    for Hands { controls, commands, .. } in tape.hands() {
        all.extend(controls.fingers().into_iter().filter(|(_, value)| value.abs() > 0.05).map(|(name, _)| name));
        for command in commands {
            let value = command.to_value();
            let name = value.as_object().and_then(|all| all.keys().next().cloned());
            all.extend(name.or_else(|| value.as_str().map(str::to_owned)));
        }
    }
    all.into_iter().collect()
}

impl<G: Game> Host<G> {
    /// What the state and the pictures of the tape say.
    pub(super) fn judge_looks(
        &mut self,
        tape: &Tape<G>,
        sources: &Sources,
        flaws: &mut Flaws,
        facts: &mut Facts,
    ) -> Result<()> {
        self.judge_files(sources, flaws, facts);
        facts.inputs = inputs(tape);
        let every = ((tape.len() / PICTURES) as u64).clamp(10, 45);
        let length = tape.len();
        let mut events = Events::default();
        let mut art = Art::new(self.size);
        #[cfg(not(feature = "packaged"))]
        let mut advice = super::advice::Advice::default();
        let (mut texts, mut still) = (Texts::default(), Still::default());
        let mut sights: BTreeMap<Who, Sight> = BTreeMap::new();
        // In how many pictures each view was, also one that comes and goes.
        let mut looked: BTreeMap<Who, usize> = BTreeMap::new();
        let mut names: BTreeMap<String, u64> = BTreeMap::new();
        // The page that lay over all pictures so far.
        let mut only: Option<String> = Some(String::new());
        self.replay(tape, &mut |host: &mut Self, moment: Moment| {
            let number = length - moment.left;
            let sample = number.is_multiple_of(every as usize) || moment.left == 0 || number == 1;
            // Nobody plays behind the camera that has the last quarter beside three players.
            let mut views = host.session.world().map_or_else(|| vec![0], rig::views);
            let count = views.len();
            views.retain(|who| *who != rig::NOBODY);
            if let Some(world) = host.session.world() {
                // Whoever leaves takes along what was known of their view.
                sights.retain(|view, _| views.contains(view));
                for view in &views {
                    let sight = sights.entry(*view).or_default();
                    if sample || sight.who.is_none_or(|one| !world.contains(one)) {
                        sight.who = player_of(world, *view);
                        // Before anybody else came, the first one had the whole picture, and `player` finds them by name.
                        if *view == views[0] {
                            sight.who = sight.who.or_else(|| player_of(world, 0));
                            let name = sight.who.map(|who| world.label(who));
                            name.into_iter().for_each(|name| *names.entry(name).or_default() += every);
                        }
                    }
                    if let Some(who) = sight.who {
                        sight.eyes.treads(world, who, moment.tick);
                    }
                }
            }
            events.tick(host, moment, sights.get(&views[0]).and_then(|sight| sight.who));
            art.cut(&host.session.cuts);
            if !sample {
                return Ok(true);
            }
            if only.is_some() {
                only = Some(host.page()?).filter(Page::is_menu).map(|page| page.name());
            }
            events.stiff_ones(host, flaws);
            // Grain is new in each tick, and says nothing about whether something moves.
            let shot = Shot { grain: false, ..Shot::new(host.size) };
            let parts: Vec<(Who, Area)> = views.iter().copied().zip(areas(host.size, count)).collect();
            let is_divided = count > 1;
            let alone = |view: Who| if is_divided { usize::from(view) } else { 0 };
            // Added to what is told of a view, if there are several.
            let of = |view: Who| if is_divided { format!(" of player {view}") } else { String::new() };
            let mut whole = None;
            for (view, area) in &parts {
                // Each view as its player would see it alone. The stage is set for it then.
                let own = Shot { size: area.size, player: Some(alone(*view)), ..shot.clone() };
                let mut picture = host.compose(&own)?;
                let sight = sights.entry(*view).or_default();
                *looked.entry(*view).or_default() += 1;
                let [left, top] = area.corner.map(|side| side as f32);
                if let Some(world) = host.session.world() {
                    if let Some(eye) = &picture.eye {
                        let stage = &host.composer.stage;
                        let (mut seen, _) = crate::inspect::look(stage, eye, area.size);
                        for one in &mut seen {
                            one.rect = [0, 1, 2, 3].map(|i| one.rect[i] + [left, top][i % 2]);
                        }
                        art.look(world, &stage.items, &seen, sight.who, moment.tick);
                        let solids = Solids::of(stage);
                        #[cfg(not(feature = "packaged"))]
                        if only.is_none() {
                            advice.scene(host, &picture, &solids, (&seen, alone(*view)), flaws);
                        }
                        sight.eyes.stands((stage, &solids), world, (*view, eye, &of(*view)), moment.tick, every, flaws);
                        if let Some(who) = sight.who {
                            let falls = sight.eyes.falls(world, stage, who, moment.tick, every, flaws);
                            let sees = eye::sees(world, stage, &seen, *view, who).filter(|_| !falls);
                            sight.eyes.look(moment.tick, every, &world.label(who), sees, flaws);
                        }
                        sight.grounds.look(host, &solids, (eye, area.size), &seen, sight.who, flaws);
                    }
                    let all = host.composer.library.art();
                    if let Some(shot) = picture.plane(host.session.live(), &all).filter(|_| picture.eye.is_none()) {
                        facts.flat = true;
                        let mut seen = agentengine_sprite::inspect(&shot);
                        seen.iter_mut().for_each(|one| one.rect.position += Vec2::new(left, top));
                        art.look_flat(world, &seen, sight.who, moment.tick);
                        if let Some(who) = sight.who {
                            let sees = eye::sees_flat(world, &seen, who);
                            sight.eyes.look(moment.tick, every, &world.label(who), sees, flaws);
                        }
                    }
                }
                if is_divided {
                    // What a file lacks is told once, to whichever view needs it first.
                    tell_faults(std::mem::take(&mut picture.faults), moment.tick, flaws);
                } else {
                    whole = Some(picture);
                }
            }
            let mut picture = match whole {
                Some(picture) => picture,
                None => host.compose(&shot)?,
            };
            tell_faults(std::mem::take(&mut picture.faults), moment.tick, flaws);
            let written = host.written(&picture)?;
            let menu = host.menu.canvas.commands.len();
            let has_scene = !picture.is_flat();
            if !has_scene && !is_divided && picture.look.is_none() {
                facts.flat = true;
                art.look_at_canvas(&picture, picture.own.saturating_sub(if menu == 0 { 0 } else { menu + 4 }));
            }
            let pixels = host.develop(picture)?;
            for (view, area) in &parts {
                let light = &mut sights.entry(*view).or_default().light;
                light.look(&cells(&pixels, *area), moment.tick, has_scene, &of(*view), flaws);
            }
            still.look(cells(&pixels, Area { corner: [0; 2], size: shot.size }), moment.tick, menu > 0, flaws);
            host.judge_texts(&mut texts, &shot, &pixels, &written, sources, false, flaws)?;
            host.judge_page(&mut texts, &written, sources, false, flaws)?;
            // What needs more pictures.
            for (view, area) in parts.into_iter().filter(|_| has_scene) {
                let player = alone(view);
                #[cfg(not(feature = "packaged"))]
                if only.is_none() {
                    advice.lamps(host, (player, area), flaws);
                }
                // At the start, in the middle and near the end.
                let sight = sights.entry(view).or_default();
                let looked = looked.get(&view).copied().unwrap_or(0);
                if [2, 4 + looked / 2].contains(&looked) || moment.left < every as usize {
                    let shot = Shot { size: area.size, player: Some(player), ..shot.clone() };
                    let known = flaws.0.len();
                    sight.grounds.flickers(host, &shot, flaws)?;
                    for at in flaws.0[known..].iter_mut().filter_map(|one| one.at.as_mut()) {
                        (at[0], at[1]) = (at[0] + area.corner[0] as i32, at[1] + area.corner[1] as i32);
                    }
                }
            }
            Ok(true)
        })?;
        art.end(flaws);
        texts.finish(flaws);
        facts.player = names.into_iter().max_by_key(|(_, ticks)| *ticks).map(|(name, _)| name).unwrap_or_default();
        facts.only = only.unwrap_or_default();
        // Nobody is known by name before the game has been played.
        if !facts.player.is_empty() {
            let icon = flaws.0.iter_mut().find(|one| one.about == Topic::Art && one.fault == "icon");
            icon.into_iter()
                .for_each(|one| one.fix = one.fix.replace("--view player", &format!("--view {}", facts.player)));
        }
        if events.somebody_goes() || !facts.only.is_empty() {
            // On the title page nothing has to move, and that is where the game has looked.
            flaws.0.retain(|one| !(one.about == Topic::Errors && one.what.contains("nothing moves it")));
        }
        events.end(self, &facts.player.clone(), sources, flaws, facts);
        facts.pages =
            texts.seen.into_iter().filter(|text| text.chars().filter(|c| c.is_alphabetic()).count() > 2).collect();
        Ok(())
    }
}

impl Host<dyn AnyGame> {}

impl<G: Game> Host<G> {
    /// What the game tells by itself, and how it calls itself.
    fn judge_files(&mut self, sources: &Sources, flaws: &mut Flaws, facts: &mut Facts) {
        let library = &self.composer.library;
        if let Some(world) = self.session.world() {
            library.prepare(world);
        }
        // Files that cannot be read come first: whatever else is missing follows from them.
        let mut faults = library.take_faults();
        faults.extend(self.session.problems(true));
        faults.extend(crate::effects::mistakes(library));
        faults.extend(crate::sound::mistakes(library));
        faults.extend(crate::speak::mistakes(library));
        faults.extend(crate::ground::mistakes(library));
        let mut told: BTreeSet<String> = faults.iter().map(|fault| fault.cause.clone()).collect();
        tell_faults(faults, 0, flaws);
        for (tick, event) in self.session.log(Tick(0)) {
            let (Some(level @ ("error" | "warn")), Some(text)) = (event["level"].as_str(), event["text"].as_str())
            else {
                continue;
            };
            // The first picture says it.
            if text.contains(BLIND) {
                continue;
            }
            // `figure x: no clip` and `the animator of x: no clip` are one.
            if told.iter().any(|cause| is_told(cause, text)) || !told.insert(text.to_owned()) || told.len() > 12 {
                continue;
            }
            // As a fault prints itself.
            let (what, fix) =
                text.split_once(" (fix: ").map_or((text, ""), |(what, fix)| (what, fix.trim_end_matches(')')));
            let (what, fix) = (what.replace('\n', " "), fix.replace('\n', " "));
            // What is only a warning can be meant, and a file that nobody uses hurts no player.
            let weight = match level {
                "error" => 0.85,
                _ if what.contains("uses this one") => 0.2,
                _ => WARNING,
            };
            let flaw = Flaw::new(Topic::Errors, "problem", weight, 0.95)
                .of(named(&what))
                .at(tick.0, None)
                .what(format!("the game says: {what}"))
                .fix(if fix.is_empty() { "look at it with `agentengine log`".into() } else { fix });
            flaws.0.push(flaw);
        }
        let title = self.session.settings.title.clone();
        let words: Vec<String> = title.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect();
        let empty = [
            "",
            "test",
            "demo",
            "game",
            "my",
            "new",
            "untitled",
            "project",
            "sample",
            "template",
            "example",
            "prototype",
            "the",
            "a",
        ];
        if words.iter().all(|word| empty.contains(&word.as_str()) || word.chars().all(|c| c.is_ascii_digit())) {
            flaws.add(
                Flaw::new(Topic::Art, "title", 0.3, 0.8)
                    .what(format!("the game is called \"{title}\", which says nothing about it"))
                    .fix("give it a name with `settings.title`"),
            );
        }
        if !sources.icon && sources.has_code() {
            flaws.add(
                Flaw::new(Topic::Art, "icon", 0.15, 0.95)
                    .what("the game has no icon of its own, so players see a cube with its first letter")
                    .fix(
                        "put a square picture of at least 512 pixels at `assets/icon.png`. A first one: `agentengine \
                         shot assets/icon.png --view player --size 512x512`",
                    ),
            );
        }
        facts.title = title;
    }
}

/// How much a warning takes from the game. It is a note: whoever sees the game sees nothing of most of them, and what can
/// be seen is found in the picture too.
const WARNING: f64 = 0.35;

/// What cannot be read or found, each once.
fn tell_faults(faults: Vec<Fault>, tick: u64, flaws: &mut Flaws) {
    for fault in faults {
        let cause = fault.cause.replace('\n', " ");
        if cause.ends_with(BLIND) {
            flaws.add(Flaw::new(Topic::Camera, "no camera", 0.8, 0.95).at(tick, None).what(BLIND).fix(fault.fix));
            continue;
        }
        // The game runs in spite of it, as with one of the log.
        let (cause, weight) =
            cause.strip_prefix("warning: ").map_or((cause.clone(), 0.7), |rest| (rest.into(), WARNING));
        let known =
            |old: &Flaw| old.about == Topic::Errors && (is_told(&old.what, &cause) || follows(&old.place, &cause));
        if flaws.0.iter().any(known) {
            continue;
        }
        let mut flaw = Flaw::new(Topic::Errors, "problem", weight, 0.95)
            .of(named(&cause))
            .at(tick, None)
            .what(cause)
            .fix(if fault.fix.is_empty() { "correct it".into() } else { fault.fix });
        if !fault.file.is_empty() {
            flaw.place = format!("{}:{}", fault.file, fault.line);
        }
        flaws.0.push(flaw);
    }
}
