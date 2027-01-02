//! A scene over time. Each beat starts when the previous one ends. Its actions run together.
use agentengine_core::{Fault, Tick, Vec3, closest};
use agentengine_reflect::{Reader, Reflect, Value};
use agentengine_world::{Transform, World};
use std::collections::{BTreeMap, BTreeSet};

/// The `[[beat]]` tables of a cutscene in file order.
#[derive(Clone, Debug, Reflect)]
#[reflect(check = Self::check)]
pub struct Sequence {
    pub beat: Vec<Beat>,
}

impl Sequence {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if self.beat.is_empty() {
            reader.problem("the sequence is empty", "add a [[beat]] with a label and seconds");
        }
        let mut labels = BTreeSet::new();
        for (i, beat) in self.beat.iter().enumerate() {
            if !labels.insert(&beat.label) {
                reader.within(&format!("beat/{i}/label"), |r| {
                    r.problem(format!("two beats have the label `{}`", beat.label), "give each beat its own label");
                });
            }
        }
    }
}

/// Everything due at once. Positions and targets use the coordinates of the entity's parent.
#[derive(Clone, Debug, Default, Reflect)]
#[reflect(check = Self::check)]
pub struct Beat {
    /// A stable name, also used to find this beat after an edit.
    pub label: String,
    /// Duration, or the longest wait for a signal.
    #[reflect(min = 0, max = 86400)]
    pub seconds: f64,
    #[reflect(default)]
    pub camera: String,
    /// Seconds to move from the previous camera. Zero cuts.
    #[reflect(default, min = 0)]
    pub blend: f32,
    #[reflect(default)]
    pub speaker: String,
    #[reflect(default)]
    pub say: String,
    #[reflect(default)]
    pub voice: String,
    #[reflect(default)]
    pub sound: String,
    /// An empty name stops the music.
    pub music: Option<String>,
    /// How many layers of the music play.
    #[reflect(min = 0, max = 1)]
    pub heat: Option<f32>,
    #[reflect(default)]
    pub effect: String,
    /// Where the effect appears.
    #[reflect(default)]
    pub at: Vec3,
    #[reflect(default)]
    pub hook: String,
    /// Opacity of black at the end of the beat.
    #[reflect(min = 0, max = 1)]
    pub fade: Option<f32>,
    /// Name of a signal that can end the beat early.
    #[reflect(default)]
    pub wait: String,
    /// Destination of each entity.
    #[reflect(default)]
    pub moves: BTreeMap<String, Vec3>,
    /// Point to face, by entity.
    #[reflect(default)]
    pub looks: BTreeMap<String, Vec3>,
    /// Clip or state to play, by entity.
    #[reflect(default)]
    pub animations: BTreeMap<String, String>,
}

impl Beat {
    fn check(&self, _: &Value, reader: &mut Reader) {
        if !self.voice.is_empty() && self.speaker.trim().is_empty() {
            reader.within("voice", |r| r.problem("a voice needs a speaker", "set speaker to the entity that speaks"));
        }
        if self.label.trim().is_empty() {
            reader.within("label", |r| r.problem("a beat has no label", "give it a name such as `arrival`"));
        }
        if self.seconds == 0. || !self.seconds.is_finite() {
            reader.within("seconds", |r| r.problem("a beat needs time", "give a positive duration in seconds"));
        }
        if !self.blend.is_finite() || [self.heat, self.fade].into_iter().flatten().any(|v| !v.is_finite()) {
            reader.problem("a blend, heat or fade is not finite", "use finite numbers, such as 0.5");
        }
        if !self.at.is_finite() || self.moves.values().chain(self.looks.values()).any(|point| !point.is_finite()) {
            reader.problem("a position is not finite", "use three finite coordinates, such as [1, 0, 0]");
        }
    }

    /// The nearest number of fixed steps, at least one.
    pub fn ticks(&self) -> u32 {
        ((self.seconds * f64::from(Tick::RATE)).round() as u32).max(1)
    }

    /// Sample the movement and turns at a fraction of the beat. Start with an empty map for each beat
    /// and keep it for all its samples. Sampling 1 directly gives the same end pose as playing every tick.
    pub fn pose(&self, world: &mut World, starts: &mut BTreeMap<String, Transform>, weight: f64) -> Vec<Fault> {
        let mut faults = Vec::new();
        let only_looks = self.looks.keys().filter(|name| !self.moves.contains_key(*name));
        for name in self.moves.keys().chain(only_looks) {
            let entity = world.find(name);
            let Some(place) = entity.and_then(|entity| world.get_mut::<Transform>(entity)) else {
                let known = world.all::<Transform>().filter_map(|(entity, _)| world.name(entity));
                let near = closest(name, known);
                let fix = if entity.is_some() || near.is_empty() {
                    format!("give `{name}` a 3D transform for this move or turn")
                } else {
                    near
                };
                faults.push(Fault::new(format!("beat `{}` cannot find a transform for `{name}`", self.label)).fix(fix));
                continue;
            };
            let from = starts.get(name).copied().unwrap_or_else(|| {
                // A single copy at entry also makes mid-beat saves independent of the path taken.
                starts.insert(name.clone(), *place);
                *place
            });
            if let Some(&to) = self.moves.get(name) {
                place.position = if weight >= 1. { to } else { from.position.lerp(to, weight) };
            }
            if let Some(&target) = self.looks.get(name) {
                // At a coincident target keep the initial rotation, even after an earlier sample turned.
                let facing = Transform { rotation: from.rotation, ..*place }.look_at(target).rotation;
                place.rotation = if weight >= 1. { facing } else { from.rotation.slerp(facing, weight) };
            }
        }
        faults
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::parse;

    fn read(text: &str) -> Result<Sequence, Fault> {
        parse(&crate::read_text(text)?)
    }

    #[test]
    fn each_duration_is_local_and_has_at_least_one_step() {
        let sequence = read(
            r#"
            [[beat]]
            label = "start"
            seconds = 0.001
            [[beat]]
            label = "wait"
            wait = "door"
            seconds = 1.26
            heat = 0.5
            fade = 1
        "#,
        )
        .unwrap();
        assert_eq!(sequence.beat.iter().map(Beat::ticks).collect::<Vec<_>>(), [1, 76]);
        assert_eq!(sequence.beat[0].fade, None);
        assert_eq!(sequence.beat[1].fade, Some(1.));
    }

    #[test]
    fn bad_times_and_ambiguous_destinations_do_not_load() {
        for duration in ["0", "-1", "86401", "'nan'", "'inf'"] {
            let fault = read(&format!("[[beat]]\nlabel='turn'\nseconds={duration}")).unwrap_err();
            assert!(fault.cause.contains("seconds"), "{fault}");
        }
        assert!(read("beat=[]").is_err());
        assert!(read("[[beat]]\nlabel=' '\nseconds=1").is_err());
        let bad = read(&"[[beat]]\nlabel='same'\nseconds=1\n".repeat(2)).unwrap_err();
        assert!(bad.cause.contains("beat/1/label") && bad.cause.contains("same"), "{bad}");
        for field in ["voice='hello.wav'", "speker='pilot'", "heat=1.2", "fade=-1", "blend=-2", "moves.a=[0, 'nan', 0]"]
        {
            assert!(read(&format!("[[beat]]\nlabel='turn'\nseconds=1\n{field}")).is_err(), "{field}");
        }
    }

    #[test]
    fn jumping_and_playing_have_identical_endpoints() {
        let sequence = read(
            r#"
            [[beat]]
            label = "turn"
            seconds = 1
            moves = { one = [2,0,0], two = [3,0,0] }
            looks = { one = [2,1,0], two = [3,0,0], three = [1,0,0] }
        "#,
        )
        .unwrap();
        let beat = &sequence.beat[0];
        let mut world = World::new();
        let ids = ["one", "two", "three"].map(|name| {
            let id = world.spawn(name);
            world.insert(id, Transform::default());
            id
        });
        let mut skipped = world.clone();
        let mut starts = BTreeMap::new();
        for i in 1..=60 {
            assert!(beat.pose(&mut world, &mut starts, f64::from(i) / 60.).is_empty());
            if i == 30 {
                assert_eq!(world.get::<Transform>(ids[0]).unwrap().position, Vec3::RIGHT);
            }
        }
        assert!(beat.pose(&mut skipped, &mut BTreeMap::new(), 1.).is_empty());
        for (id, facing) in ids.into_iter().zip([Vec3::UP, Vec3::FORWARD, Vec3::RIGHT]) {
            let end = world.get::<Transform>(id).unwrap();
            assert_eq!(Some(end), skipped.get::<Transform>(id));
            assert!(end.forward().is_equal_approx(facing));
        }
    }

    #[test]
    fn missing_actor_names_the_beat_and_the_nearest_actor() {
        let beat = read("[[beat]]\nlabel='turn'\nseconds=1\nlooks.pilt=[1,0,0]").unwrap().beat.remove(0);
        let mut world = World::new();
        let pilot = world.spawn("pilot");
        world.insert(pilot, Transform::default());
        let faults = beat.pose(&mut world, &mut BTreeMap::new(), 1.);
        assert_eq!(faults.len(), 1);
        assert!(faults[0].cause.contains("turn") && faults[0].fix.contains("pilot"));
    }
}
