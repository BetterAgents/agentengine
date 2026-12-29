//! How things move, measured, for somebody who sees only single pictures.
//!
//! While a script goes on, every picture that a fast screen would show is described without drawing it: where the
//! camera is, the figures and their feet. From that comes what a person would notice, whose fault it is, and what
//! to do about it. Nothing of it changes the game.
mod answer;
#[cfg(feature = "physics")]
mod dolls;
mod feet;
mod judge;
mod jump;
mod late;
#[cfg(test)]
mod pan;
mod path;
mod plot;
pub(crate) mod record;
#[cfg(test)]
mod tests;
mod text;

use crate::any::AnyGame;
use crate::game::Game;
use crate::host::Host;
use crate::host::known;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, json};
use record::{Id, Log};

pub use answer::Answer;
#[cfg(feature = "physics")]
pub(crate) use dolls::{DollObservation, doll_overlay};
pub(crate) use record::Watch;

/// What to look at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Watching {
    /// Pictures a second of the faster screen.
    pub rate: u32,
    /// Also how long the graphics card takes.
    pub card: bool,
    /// Draw every tick once, keeping even the slowest times as measured.
    pub every_frame: bool,
}
impl Default for Watching {
    fn default() -> Self {
        Self { rate: 144, card: false, every_frame: false }
    }
}

/// How the game has moved: what [`Play::motion`](crate::Play::motion) and `agentengine motion "SCRIPT"` find.
/// It prints as a short report.
///
/// ```no_run
/// # use agentengine_game::prelude::*;
/// # fn test<G: Game>() -> Result<()> {
/// let mut play = Play::<G>::new(1)?;
/// let motion = play.motion(|play| {
///     play.hold("right").step(60);
///     play.press("jump").step(60);
/// })?;
/// println!("{motion}");
/// motion.check()?; // A fault with all that is bad.
/// assert!(motion.jumps[0].height > 1.2);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct Motion {
    /// What somebody would notice, what is bad first.
    pub findings: Vec<Finding>,
    pub camera: Option<CameraWay>,
    pub figures: Vec<Figure>,
    /// For each figure and each state in which it has walked.
    pub feet: Vec<Steps>,
    pub jumps: Vec<Jump>,
    /// One entry per fall, including those still in progress.
    pub dolls: Vec<Fall>,
    /// How soon the picture has answered to each key.
    pub answers: Vec<Answer>,
    /// Real times of this computer, which differ from run to run. [`check`](Self::check) does not look at them.
    pub late: Option<Late>,
    /// The first and the last tick.
    pub ticks: [u64; 2],
    /// Of the picture. All pixels are of this one.
    pub size: [u32; 2],
    /// Pictures a second of the faster of the two screens.
    pub rate: u32,
    log: std::sync::Arc<Log>,
}

/// Which part of the report a finding belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum About {
    Camera,
    Figures,
    Feet,
    Jump,
    Dolls,
    Answer,
    Pictures,
}
impl About {
    pub const ALL: [Self; 7] =
        [Self::Camera, Self::Figures, Self::Feet, Self::Jump, Self::Dolls, Self::Answer, Self::Pictures];
    pub fn name(self) -> &'static str {
        match self {
            Self::Camera => "camera",
            Self::Figures => "figures",
            Self::Feet => "feet",
            Self::Jump => "jump",
            Self::Dolls => "dolls",
            Self::Answer => "answer",
            Self::Pictures => "pictures",
        }
    }
}

/// Something that a person would notice.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub about: About,
    /// `false` for a note: it can be meant like that.
    pub bad: bool,
    /// In a word: `trembles`, `leaps`, `springs`, `snaps`, `quivers`, `slides`, `sinks`, `floats`, `late`, `silent`,
    /// `unfinished`, `depends on pictures`, `gap`, `angle`, `sank`, `flew`, `broken` or `awake`.
    pub fault: &'static str,
    /// Whose fault it is.
    pub entity: String,
    pub ticks: [u64; 2],
    pub size: f64,
    pub unit: &'static str,
    pub what: String,
    pub cause: String,
    pub fix: String,
}

/// How the camera went.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraWay {
    /// `entity`, or `draw` for one that `Game::draw` makes.
    pub made_by: &'static str,
    /// What stays in the same place of the picture while it moves in the world.
    pub follows: Option<String>,
    /// How far it has moved the picture, in pixels.
    pub way: f64,
    /// Pixels from one end of a swing to the other, 0 if it goes evenly.
    pub trembles: f64,
    /// The same for whom it follows, in the picture.
    pub figure_trembles: Option<f64>,
    /// Leaps that were wanted.
    pub cuts: usize,
    /// Ticks of a shaking that was wanted: that of [`Camera2`](crate::sprite::Camera2), or one that fades.
    pub shaken: u64,
}

/// How a figure went, or another thing that the player looks at.
#[derive(Clone, Debug, PartialEq)]
pub struct Figure {
    pub name: String,
    /// Metres, or units of a flat world.
    pub way: f64,
    /// Pixels.
    pub trembles: f64,
    /// Degrees in one tick.
    pub fastest_turn: f64,
}

/// Those of one figure in one state of its animator.
#[derive(Clone, Debug, PartialEq)]
pub struct Steps {
    pub name: String,
    /// Of its animator.
    pub state: String,
    pub steps: usize,
    /// Centimetres over the ground from the tick in which a foot comes down to the one in which it goes up.
    pub slide: f64,
    /// Of the body, in metres per second.
    pub speed: f64,
    pub ticks: [u64; 2],
}

/// The curve of a jump.
#[derive(Clone, Debug, PartialEq)]
pub struct Jump {
    pub name: String,
    /// The first one in the air.
    pub tick: u64,
    pub height: f64,
    /// Seconds.
    pub up: f64,
    pub down: f64,
    /// Seconds in the upper tenth of the way.
    pub hang: f64,
    /// How hard it is pulled down on the way up and on the way down, per second per second.
    pub rises: f64,
    pub falls: f64,
    /// What was pressed before, and how many ticks before it has left the ground.
    pub key: Option<(String, u64)>,
    /// `m`, or `units` in a flat world.
    pub unit: &'static str,
    /// The height after each tick.
    pub curve: Vec<f64>,
}

/// A peak over the course of a fall. The first tick wins a tie.
#[derive(Clone, Debug, PartialEq)]
pub struct LimbPeak {
    pub bone: String,
    pub tick: u64,
    pub size: f64,
}

/// Swing or signed twist, in degrees, at the worst excursion beyond a joint limit.
#[derive(Clone, Debug, PartialEq)]
pub struct JointAngle {
    pub bone: String,
    pub tick: u64,
    pub axis: &'static str,
    pub degrees: f32,
    pub limit: f32,
    /// Degrees outside the limit.
    pub over: f32,
    /// Degrees already over this same limit at handover, if observed.
    pub initial: Option<f32>,
    /// Degrees introduced by the fall here. The check judges the full excursion, including the first solve.
    pub added: f32,
}

/// When all the sides that started outside their limits first came back below a threshold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub tick: u64,
    /// Physics steps since the handover. A frozen tick does not advance the fall.
    pub steps: u32,
}

/// One physical fall. Distances are in millimetres and times are simulation ticks or seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fall {
    pub name: String,
    pub ticks: [u64; 2],
    /// Steps of the fall up to rest or the last observation. Zero if first seen lying.
    pub steps: u32,
    /// Largest distance between the two anchors of a joint.
    pub gap: Option<LimbPeak>,
    /// Raw peak, including the first tick.
    pub angle: Option<JointAngle>,
    /// What was already outside a limit on the first tick, before the solver ran.
    pub initial: Option<JointAngle>,
    /// Raw peak on the first physics tick alone, before an excursion has had time to decay.
    pub first: Option<JointAngle>,
    /// Where the fall added the most, which can be a different joint from the raw peak.
    pub added: Option<JointAngle>,
    /// Raw peak from the seventh tick of the fall on.
    pub after_six: Option<JointAngle>,
    /// First observations below 25 and 5 degrees on all the sides that started outside.
    pub under_25: Option<Recovery>,
    pub under_5: Option<Recovery>,
    /// First tick seen lying, and seconds to get there if the transition was seen.
    pub rest_tick: Option<u64>,
    pub rest_s: Option<f64>,
    pub rest_gap: Option<LimbPeak>,
    pub rest_angle: Option<JointAngle>,
    /// Deepest reach into the ground, when the physics can be queried.
    pub sank: Option<LimbPeak>,
    /// Fastest limb in metres per second.
    pub speed: Option<LimbPeak>,
}

/// Milliseconds for the step, for describing the scene, and for the graphics card.
#[derive(Clone, Debug, PartialEq)]
pub struct Late {
    /// At 60 a second.
    pub pictures: usize,
    pub late60: usize,
    /// Of twice as many.
    pub late120: usize,
    pub usual: [f64; 3],
    pub worst: [f64; 3],
    pub tick: u64,
    /// What took the time in the worst one.
    pub part: &'static str,
    /// So many were really drawn. The others are taken to be like the one before.
    pub drawn: usize,
}

impl Motion {
    fn of(log: Log) -> Result<Self> {
        // A saved game that is loaded goes back to its own tick.
        let all = || log.beats.iter().map(|beat| beat.tick);
        let (Some(first), Some(last)) = (all().min(), all().max()) else {
            return Err(Fault::new("no time has passed, so nothing has moved").fix("let the script `step`"));
        };
        let ticks = [first, last];
        let mut findings = Vec::new();
        #[cfg(feature = "physics")]
        let mut log = log;
        #[cfg(feature = "physics")]
        let dolls = std::mem::take(&mut log.dolls).judge(&mut findings);
        #[cfg(not(feature = "physics"))]
        let dolls = Vec::new();
        let scene = judge::Scene::new(&log);
        let (camera, figures) = judge::judge(&scene, &mut findings);
        let tracks = log.tracks.iter().filter(|(_, track)| track.figure);
        let bodies: Vec<_> = tracks
            .filter_map(|(id, track)| match id {
                Id::Entity(entity) => Some((*entity, track.name.clone(), track.half * 2.)),
                Id::Drawn(..) => None,
            })
            .collect();
        let feet = feet::judge(&log.beats, &bodies, &mut findings);
        let mut jumps = Vec::new();
        // Others are thrown into the air, and nobody steers them.
        let steered = |track: &record::Track| match &camera {
            Some(CameraWay { follows: Some(name), .. }) => track.name == *name,
            _ => track.figure,
        };
        for (id, track) in log.tracks.iter().filter(|(_, track)| steered(track) && track.moves()) {
            jumps.extend(jump::judge(&scene, *id, track, &mut findings));
        }
        late::answers(&log, &mut findings);
        let late = late::judge(&log, &mut findings);
        findings.sort_by_key(|one| (!one.bad, one.about));
        let (size, rate, answers) = (log.size, log.rate, log.answers.clone());
        let log = std::sync::Arc::new(log);
        Ok(Self { findings, camera, figures, feet, jumps, dolls, answers, late, ticks, size, rate, log })
    }

    /// Whether nothing is bad, late pictures left out: how long they take is up to the computer and to how the
    /// program was built.
    pub fn is_good(&self) -> bool {
        !self.findings.iter().any(|one| one.bad && one.about != About::Pictures)
    }
    /// A fault that tells all that is bad, for a test.
    pub fn check(&self) -> Result<()> {
        if self.is_good() { Ok(()) } else { Err(Fault::new(format!("something moves badly\n{self}"))) }
    }
    /// The first finding of a part of the report.
    pub fn find(&self, about: About) -> Option<&Finding> {
        self.findings.iter().find(|one| one.about == about)
    }
}

impl<G: Game> Host<G> {
    /// `motion`: begin to watch, or end that and tell.
    pub(crate) fn motion_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "motion", &["start", "stop", "rate", "plot", "every_frame"])?;
        if args["start"] == true {
            let rate = args["rate"].as_u64().unwrap_or(144);
            if !(61..=1000).contains(&rate) {
                return Err(Fault::new(format!("a screen with {rate} pictures a second is not what is meant"))
                    .fix("give the faster of two screens, such as 144 or 120; the other always has 60"));
            }
            let every_frame = args["every_frame"] == true;
            if every_frame {
                self.can_draw()?;
            }
            self.watch(Watching { rate: rate as u32, card: true, every_frame })?;
            return Ok(json!({"watching": true}));
        }
        if args["stop"] == true {
            // Its script has failed, and nobody wants to know.
            if let Some(watch) = self.watch.take::<Watch<G>>() {
                let _ = watch.end(self);
            }
            return Ok(json!({"watching": false}));
        }
        let motion = self.watched()?;
        if let Some(file) = args["plot"].as_str() {
            self.plot(&motion, std::path::Path::new(file))?;
        }
        let mut value = motion.to_value();
        value["text"] = motion.to_string().into();
        Ok(value)
    }
}

impl Host<dyn AnyGame> {
    /// The curves of a measurement as a picture.
    pub(crate) fn plot(&mut self, motion: &Motion, file: &std::path::Path) -> Result<()> {
        plot::draw(motion, self.composer.fonts()?)?.write_png(file)
    }
}

impl<G: Game> Host<G> {
    /// From now on look at everything that moves.
    pub(crate) fn watch(&mut self, options: Watching) -> Result<()> {
        if let Some(old) = self.watch.take::<Watch<G>>() {
            // One that was never asked for its end, because its script has failed.
            let _ = old.end(self);
        }
        let watch = Watch::new(self, options)?;
        self.watch.put(Box::new(watch));
        Ok(())
    }
    pub(crate) fn watched(&mut self) -> Result<Motion> {
        let watch = self.watch.take::<Watch<G>>().ok_or_else(|| Fault::new("nobody has begun to watch"))?;
        Motion::of(watch.end(self)?)
    }
}
