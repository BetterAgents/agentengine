//! What belongs to the player and to no saved game: how loud, how large, which keys, and what a game keeps for them.
use crate::saves::{Pen, Written};
use crate::{Smoothing, disk};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Reader, Reflect, Value, serde_json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How the player wants the game. A page with [`ui.preferences`](crate::Pages::preferences) changes it, and it is kept
/// in the folder of the player, apart from the state. Where [`Game::preferences`](crate::Game::preferences) says
/// something too, both are multiplied, and the player chooses smoothing, render height and upscaling.
#[derive(Clone, Copy, Debug, PartialEq, Reflect)]
#[reflect(default)]
pub struct Preferences {
    /// Of everything, with the clicks of the interface. 0 is silent, 1 as it was made.
    #[reflect(min = 0, max = 8)]
    pub volume: f32,
    /// Of the music alone, on top of `volume`.
    #[reflect(min = 0, max = 8)]
    pub music: f32,
    /// Of everything that is neither music nor [`speech`](crate::Step::speech).
    #[reflect(min = 0, max = 8)]
    pub sounds: f32,
    #[reflect(min = 0, max = 8)]
    pub speech: f32,
    /// The size of all widgets, from 0.5 to 3: 1.25 is a quarter larger than usual. `Ui::size` then tells less room.
    #[reflect(min = 0.5, max = 3)]
    pub interface: f32,
    /// How hard gamepads rumble, see [`Step::rumble`](crate::Step::rumble). 0 is never.
    #[reflect(min = 0, max = 1)]
    pub rumble: f32,
    /// How far a [`Rig`](crate::Rig) or a [`Camera2`](crate::sprite::Camera2) shakes, is kicked and bobs. A game that shakes something itself reads it from
    /// [`Frame::preferences`](crate::Frame::preferences).
    #[reflect(min = 0, max = 1)]
    pub shake: f32,
    /// How edges get smooth, which says how much work the graphics card has. `null` leaves it to the `sky` of the scene.
    pub smoothing: Option<Smoothing>,
    /// Limit only the main 3D picture. None follows the game, zero draws at full resolution.
    #[reflect(added, max = 16384)]
    pub render_height: Option<u32>,
    /// How to reconstruct a smaller 3D view. None follows the game and its sky.
    #[reflect(added)]
    pub upscale: Option<crate::Upscale>,
    /// Fill the whole screen. F11 changes it too. `null` leaves it to the game, which begins in a window if it says
    /// nothing.
    pub full: Option<bool>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            volume: 1.,
            music: 1.,
            sounds: 1.,
            speech: 1.,
            interface: 1.,
            rumble: 1.,
            shake: 1.,
            smoothing: None,
            render_height: None,
            upscale: None,
            full: None,
        }
    }
}
impl Preferences {
    /// Of everything, the music, the sounds and speech, as the loudspeaker takes them.
    pub(crate) fn loudness(&self) -> [f32; 4] {
        [self.volume, self.music, self.sounds, self.speech]
            .map(|volume| if volume.is_finite() { volume.clamp(0., 8.) } else { 1. })
    }
    /// What the game and the player say together.
    pub(crate) fn with(self, other: Self) -> Self {
        Self {
            volume: self.volume * other.volume,
            music: self.music * other.music,
            sounds: self.sounds * other.sounds,
            speech: self.speech * other.speech,
            interface: self.interface * other.interface,
            rumble: self.rumble * other.rumble,
            shake: self.shake * other.shake,
            smoothing: other.smoothing.or(self.smoothing),
            render_height: other.render_height.or(self.render_height),
            upscale: other.upscale.or(self.upscale),
            full: other.full.or(self.full),
        }
    }
    pub fn is_full(&self) -> bool {
        self.full.unwrap_or(false)
    }
}

/// What a game has kept with [`Step::keep`](crate::Step::keep), by its name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Kept(Arc<BTreeMap<String, Value>>);

impl Kept {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// `None` if there is nothing. It is a mistake if it is something else.
    pub fn read<T: Reflect>(&self, name: &str) -> Result<Option<T>> {
        let Some(value) = self.0.get(name) else { return Ok(None) };
        let mut reader = Reader::tolerant();
        let read = T::from_value(value, &mut reader);
        let is_other = |why: String| {
            Fault::new(format!("what was kept as `{name}` is something else: {why}"))
                .fix("read it as the type with which it was kept, or keep the new type under another name")
        };
        reader.finish().map_err(|fault| is_other(fault.cause))?;
        read.map(Some).ok_or_else(|| is_other(value.to_string()))
    }
    /// `true` if that changes something. Nothing, `null`, is not kept.
    pub fn write(&mut self, name: &str, value: Value) -> bool {
        if self.0.get(name).unwrap_or(&Value::Null) == &value {
            return false;
        }
        let all = Arc::make_mut(&mut self.0);
        match value {
            Value::Null => drop(all.remove(name)),
            value => drop(all.insert(name.into(), value)),
        }
        true
    }
    pub fn from_map(all: &BTreeMap<String, Value>) -> Self {
        Self(Arc::new(all.clone()))
    }
    pub fn to_map(&self) -> BTreeMap<String, Value> {
        (*self.0).clone()
    }
    pub fn from_json(value: &Value) -> Option<Self> {
        let all = value.as_object()?.iter().map(|(name, value)| (name.clone(), value.clone()));
        Some(Self(Arc::new(all.collect())))
    }
    pub fn to_json(&self) -> Value {
        Value::Object(self.0.iter().map(|(name, value)| (name.clone(), value.clone())).collect())
    }
}

/// The file of the player.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub(crate) struct Profile {
    pub preferences: Preferences,
    /// Only those that the player has changed, so that a new version of the game can bring other keys.
    pub keys: BTreeMap<String, Vec<String>>,
    /// What is written on the keys whose place has another name.
    pub labels: BTreeMap<String, String>,
    pub kept: BTreeMap<String, Value>,
}

/// Its name in the folder with the saved games. None of these has a dot in its name.
pub(crate) const FILE: &str = "player.profile.json";
/// A slider that is dragged changes the profile many times.
const PAUSE: Duration = Duration::from_secs(1);

/// The profile, and where it lies.
#[derive(Clone, Default)]
pub(crate) struct Player {
    pub profile: Profile,
    /// Without one everything is forgotten at the end: a new player, for tests and agents.
    file: Option<PathBuf>,
    /// There was a file.
    pub known: bool,
    changed: bool,
    tried: Option<Instant>,
    /// Writes beside the game, for a disk can take longer than a picture.
    pen: Pen,
    /// What was wrong with the file.
    pub faults: Vec<Fault>,
}

impl Player {
    pub fn open(file: PathBuf) -> Self {
        let mut player = Self::default();
        let read = match std::fs::read(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            read => Some(read.map_err(Fault::from).and_then(|bytes| Self::read(&bytes))),
        };
        player.known = read.is_some();
        match read {
            None => {}
            Some(Ok(profile)) => player.profile = profile,
            Some(Err(fault)) => player.recover(&file, &fault),
        }
        player.file = Some(file);
        player
    }
    /// Go on with the file from before a damaged one.
    fn recover(&mut self, file: &Path, fault: &Fault) {
        // Whatever can still be saved from it is worth more than an empty profile.
        let beside = file.with_extension("damaged.json");
        let kept = disk::keep_as(file, &beside).is_ok();
        let mut fix = if kept { format!("it lies in {} now", beside.display()) } else { String::new() };
        let older = std::fs::read(disk::before(file)).ok();
        let older = older.and_then(|bytes| Some((Self::read(&bytes).ok()?, bytes)));
        // At once, so that the next start is as good, whatever becomes of this one.
        if kept {
            let _ = match &older {
                Some((_, bytes)) => disk::replace_json(file, bytes),
                None => std::fs::remove_file(file),
            };
        }
        if let Some((profile, _)) = older {
            fix += if kept { ", and those from before are used" } else { "those from before are used" };
            self.profile = profile;
        }
        let cause = format!("the settings of the player cannot be read: {}", fault.cause);
        self.faults.push(Fault::new(cause).at(file.display().to_string(), 0).fix(fix));
    }
    fn read(bytes: &[u8]) -> Result<Profile> {
        let value: Value = serde_json::from_slice(bytes).map_err(|e| Fault::new(e.to_string()))?;
        let mut reader = Reader::tolerant();
        let profile = Profile::from_value(&value, &mut reader);
        reader.finish()?;
        profile.ok_or_else(|| Fault::new("it is no profile"))
    }

    pub fn file(&self) -> Option<&PathBuf> {
        self.file.as_ref()
    }
    pub fn kept(&self) -> Kept {
        Kept::from_map(&self.profile.kept)
    }
    pub fn keep(&mut self, kept: &Kept) {
        self.profile.kept.clone_from(&kept.0);
        self.changed = true;
    }
    /// Change something that has to be written.
    pub fn change(&mut self, change: impl FnOnce(&mut Profile)) {
        change(&mut self.profile);
        self.changed = true;
    }
    /// The layout of the player has this letter on a key. It may have changed since.
    pub fn learn(&mut self, key: &str, label: Option<char>) {
        let label = label.map(String::from);
        if self.profile.labels.get(key) != label.as_ref() {
            self.change(|profile| match label {
                Some(label) => drop(profile.labels.insert(key.into(), label)),
                None => drop(profile.labels.remove(key)),
            });
        }
    }

    /// Bring what has changed into the file, if the last time is long enough ago. It is written beside the game, and the
    /// next call tells what has become of it.
    pub fn write(&mut self) -> Result<()> {
        let failed = self.pen.take(false).into_iter().find_map(|done| done.stamp.err());
        self.changed |= failed.is_some();
        // While the disk is busy, all that changes waits for one more file.
        let rests = self.pen.waiting > 0 || self.tried.is_some_and(|tried| tried.elapsed() < PAUSE);
        if self.changed && !rests {
            self.tried = Some(Instant::now());
            self.write_now()?;
        }
        failed.map_or(Ok(()), Err)
    }
    fn write_now(&mut self) -> Result<()> {
        let Some(file) = self.file.clone().filter(|_| self.changed) else { return Ok(()) };
        let profile = self.profile.clone();
        self.pen.write(String::new(), false, move || {
            let text = serde_json::to_string_pretty(&profile.to_save()).map_err(|e| Fault::new(e.to_string()))?;
            if let Some(folder) = file.parent() {
                std::fs::create_dir_all(folder)?;
            }
            disk::replace_and_keep(&file, text.as_bytes(), None).map_err(|e| {
                Fault::from(e).at(file.display().to_string(), 0).fix("check the disk and its permissions")
            })?;
            Ok(Written::default())
        })?;
        self.changed = false;
        Ok(())
    }
    /// The same player for a look into the future, who leaves nothing behind.
    pub fn copy(&self) -> Self {
        let mut copy = Self::default();
        copy.profile.clone_from(&self.profile);
        copy
    }
}
/// The pen goes after this, and waits until everything is written.
impl Drop for Player {
    fn drop(&mut self) {
        // One that has failed is tried once more.
        self.changed |= self.pen.take(true).iter().any(|done| done.stamp.is_err());
        if let Err(fault) = self.write_now() {
            eprintln!("{fault}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::json;

    #[test]
    fn what_is_kept_comes_back_as_what_it_was() {
        let mut kept = Kept::default();
        assert_eq!(kept.read::<u32>("levels").unwrap(), None);
        assert!(kept.write("levels", 3_u32.to_save()) && !kept.write("levels", 3_u32.to_save()));
        assert!(kept.write("times", vec![1.5_f32, 0.1].to_save()));
        let again = Kept::from_json(&serde_json::from_str(&kept.to_json().to_string()).unwrap()).unwrap();
        assert_eq!(again, kept);
        assert_eq!(again.read::<u32>("levels").unwrap(), Some(3));
        assert_eq!(again.read::<Vec<f32>>("times").unwrap(), Some(vec![1.5, 0.1]));
        let fault = kept.read::<u32>("times").unwrap_err();
        assert!(fault.cause.contains("`times` is something else"), "{fault}");
        assert!(kept.write("levels", Value::Null) && kept.read::<u32>("levels").unwrap().is_none());
    }

    #[test]
    fn a_profile_survives_the_program_and_a_damaged_one_is_not_lost() {
        let folder = std::env::temp_dir().join(format!("profile-{}", std::process::id()));
        let file = folder.join(FILE);
        let mut player = Player::open(file.clone());
        assert!(!player.known && player.faults.is_empty());
        player.change(|profile| profile.preferences.music = 0.25);
        player.write().unwrap();
        // The second change comes too early, and is written at the end.
        player.keep(&Kept::from_json(&json!({"levels": 2})).unwrap());
        player.write().unwrap();
        assert!(player.pen.take(true).iter().all(|done| done.stamp.is_ok()));
        assert_eq!(Player::open(file.clone()).profile.kept, BTreeMap::new());
        drop(player);
        let player = Player::open(file.clone());
        assert_eq!((player.profile.preferences.music, player.kept().read("levels").unwrap()), (0.25, Some(2)));
        assert_eq!(player.profile.preferences.volume, 1.);

        drop(player);

        // The one before it is still good.
        let damage = || std::fs::write(&file, "{\"preferences\": {\"music\"").unwrap();
        damage();
        let player = Player::open(file.clone());
        assert!(player.faults[0].cause.contains("cannot be read"), "{}", player.faults[0]);
        assert!(player.faults[0].fix.contains("from before"), "{}", player.faults[0]);
        assert_eq!((player.profile.preferences.music, player.kept().is_empty()), (0.25, true));
        let aside = std::fs::read_to_string(folder.join("player.profile.damaged.json")).unwrap();
        assert!(aside.ends_with("{\"music\""), "{aside}");
        // If the program ends before it writes anything, the next one finds the same.
        std::mem::forget(player);
        let player = Player::open(file.clone());
        assert!(player.faults.is_empty() && disk::before(&file).exists());
        assert_eq!(player.profile.preferences.music, 0.25);

        // JSON of something else is no profile either.
        std::fs::write(&file, "{\"preferences\": 3}").unwrap();
        assert_eq!(Player::open(file.clone()).profile.preferences.music, 0.25);
        // A file that cannot be read at all is not one that is not there.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let player = Player::open(file.clone());
        assert_eq!((player.profile.preferences.music, player.faults.len()), (0.25, 1));
        assert!(disk::before(&file).exists());
        std::fs::remove_dir(&file).unwrap();

        std::fs::remove_file(disk::before(&file)).unwrap();
        damage();
        assert_eq!(Player::open(file.clone()).profile, Profile::default());
        assert!(!file.exists());
        // Whoever deletes the file is new.
        drop(Player::open(file));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_last_of_many_quick_changes_is_in_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(FILE);
        let mut player = Player::open(file.clone());
        for n in 1..=200 {
            player.change(|profile| profile.kept = BTreeMap::from([("n".into(), json!(n))]));
            // As if each of them came a second after the other, to a slow disk.
            player.tried = None;
            player.write().unwrap();
        }
        drop(player);
        assert_eq!(Player::open(file.clone()).kept().read("n").unwrap(), Some(200));

        // What could not be written is told, and is tried again.
        let way = file.with_extension("tmp");
        std::fs::create_dir(&way).unwrap();
        let mut player = Player::open(file.clone());
        player.change(|profile| profile.preferences.volume = 0.5);
        player.write().unwrap();
        while player.pen.waiting > 0 && player.write().is_ok() {
            std::thread::yield_now();
        }
        assert!(player.changed);
        std::fs::remove_dir(way).unwrap();
        drop(player);
        assert_eq!(Player::open(file).profile.preferences.volume, 0.5);
    }
}
