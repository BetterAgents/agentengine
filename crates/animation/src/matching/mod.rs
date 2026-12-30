//! States that choose frames of a set of movements.
pub mod cook;
mod cuts;
mod lack;
mod search;
mod speeds;
mod why;

#[cfg(test)]
mod tests;

pub(crate) use cuts::{base, first, left, step};
pub use lack::Lack;
pub use why::{Choice, Verdict, Why};
pub(crate) use why::{leads, overlay, planted};

use crate::{Clip, Graph, Library, Rig, State, mannequin, retarget};
use agentengine_assets::Model;
use agentengine_core::table::Problems;
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::{Reflect, closest};
use std::sync::{Arc, LazyLock, OnceLock};

/// What moves the figure over the ground in a matching state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Lead {
    #[default]
    Game,
    Clip,
}

/// A choice of frame. The pose is made again from the cuts, even after a save.
#[derive(Clone, Copy, Debug, Default, PartialEq, Reflect)]
pub struct Cut {
    pub clip: u16,
    /// Second of the chosen frame. The oldest of two or three keeps its final sample instead.
    pub time: f64,
    /// Age of the fading difference in seconds. The playhead is in `Playing::time`.
    pub since: f64,
}

/// A set of clips with one row of features per frame and bounds for groups of rows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motions {
    pub clips: Vec<Arc<Clip>>,
    pub frames: Vec<Frame>,
    pub features: Vec<[i16; 32]>,
    pub small: Vec<[[i16; 32]; 2]>,
    pub large: Vec<[[i16; 32]; 2]>,
    /// Mean and spread divided by weight. One unit of the latter is 4096 in `features`.
    pub scale: [[f32; 2]; 27],
    /// How strongly to prefer staying in the current clip, from 0 to 1.
    pub feel: f32,
}

pub use agentengine_assets::motion::Frame;

/// Where a figure wants to go, relative to where it is and faces now. Forward is -Z.
/// Speeds are in metres per second and headings in radians, positive to the left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wish {
    pub speed: Vec3,
    pub heading: f64,
    /// Explicit offsets and headings after 1/3, 2/3 and 1 second, in place of the spring.
    pub path: Option<[(Vec3, f64); 3]>,
}

impl Library {
    /// Supply the set named by `match`. Replacing it also invalidates compiled graphs.
    pub fn add_motions(&mut self, name: &str, motions: Motions) -> &mut Self {
        self.motions.insert(name.into(), Arc::new(motions));
        self.forget();
        self
    }

    pub fn motions(&self, name: &str) -> Option<&Motions> {
        self.motions.get(name).map(Arc::as_ref)
    }

    /// The sets in the library, in name order.
    pub fn motion_sets(&self) -> impl Iterator<Item = (&str, &Motions)> {
        self.motions.iter().map(|(name, motions)| (name.as_str(), motions.as_ref()))
    }
}

/// A graph keeps the search index shared. Only clips that need other bones get new keys.
#[derive(Debug)]
pub(crate) struct Matched {
    pub lead: Lead,
    pub motions: Option<Arc<Motions>>,
    /// Only where the game leads.
    speeds: Option<speeds::Speeds>,
    /// Forward, back, left and right in metres per second: what a recording keeps up for a second, and from which wish on
    /// a figure that stands sets off. The second takes long and is only for who asks for less.
    fastest: [f64; 4],
    slowest: OnceLock<[Option<f32>; 4]>,
    clips: Vec<cuts::Sequence>,
    problem: String,
    speed: f64,
    once: bool,
    limp: Option<f64>,
    pace: Vec<String>,
}

pub(crate) fn compile(library: &Library, name: &str, state: &State, rig: &Rig, problems: &mut Problems) -> Matched {
    let set = &state.r#match;
    let motions = library.motions.get(set).cloned();
    if let (Some(data), Some(at)) = (&motions, state.limp)
        && let Some(clip) = data.clips.iter().find(|clip| !(0. ..=clip.length).contains(&(at as f32)))
    {
        problems.at(
            format!("states.{name}.limp"),
            format!("the handover at {at} s is outside `{}` in `{set}`", clip.name),
            format!("give a time from 0 to {} seconds", clip.length),
        );
    }
    let prepare = || -> Result<Vec<cuts::Sequence>> {
        let Some(data) = &motions else {
            let advice = closest(set, library.motions.keys().map(String::as_str));
            let fix = if advice.is_empty() { format!("cook it with `agentengine motions {set}`") } else { advice };
            return Err(Fault::new(format!("there is no motion set `{set}`")).fix(fix));
        };
        if data.features.len() != data.frames.len() || !data.frames.iter().any(|frame| !frame.last) {
            return Err(Fault::new(format!("motion set `{set}` has no usable search table"))
                .fix(format!("include a clip longer than 32 frames and run `agentengine motions {set}`")));
        }
        static SOURCE: LazyLock<Rig> = LazyLock::new(|| Rig::of(mannequin()));
        let clips = if SOURCE.skeleton == rig.skeleton {
            data.clips.clone()
        } else {
            let source = Rig { clips: data.clips.clone(), ..SOURCE.clone() };
            retarget::clips(&source, rig)?.into_iter().map(Arc::new).collect()
        };
        cuts::sequences(set, data, clips)
    };
    let (clips, problem) = match prepare() {
        Ok(clips) => (clips, String::new()),
        Err(fault) => {
            problems.at(format!("states.{name}.match"), &fault.cause, &fault.fix);
            (Vec::new(), fault.to_string())
        }
    };
    let playable = motions.as_deref().filter(|_| problem.is_empty());
    Matched {
        lead: state.lead,
        speeds: playable.filter(|_| state.lead == Lead::Game).map(speeds::Speeds::of),
        fastest: playable.map_or([0.; 4], Motions::fastest),
        slowest: OnceLock::new(),
        motions,
        clips,
        problem,
        speed: state.speed,
        once: state.once,
        limp: state.limp.filter(|_| state.layer.is_empty()),
        pace: state.pace.0.clone(),
    }
}

pub(crate) fn tell(_: &Model, _: &Rig, _: Option<&Graph>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn check(_: &State, _: &Rig) -> Vec<Fault> {
    Vec::new()
}
