//! What is kept of a note, in `.x/notes/3`. All that takes time happens beside the game.
//!
//! `draft.json` is there from the first letter on and becomes `note.json` when everything else is written, so whoever
//! finds that has a whole note. As long as somebody writes it, `writing` is locked. A draft without that lock is what
//! somebody could still say before the program ended.
use crate::crash::guard;
use crate::disk;
use crate::picture::{Pixels, encode_small};
use crate::saves::{Coming, Make};
use agentengine_core::{Fault, Result, jobs};
use agentengine_reflect::{Value, json, serde_json};
use agentengine_sim::Replay;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const FOLDER: &str = ".x/notes";
pub const NOTE: &str = "note.json";
const DRAFT: &str = "draft.json";
const LOCK: &str = "writing";
/// A larger number was made by nobody.
const MOST: u32 = 1_000_000_000;
/// A game whose last ticks take longer to compute again has no recording.
const LONGEST: Duration = Duration::from_secs(60);

/// What a recording of the last ticks gives: itself, and the state from which somebody can try them again.
pub type Recorded = (Replay, Vec<u8>);
pub type Record = Box<dyn FnOnce() -> Result<Recorded> + Send>;
/// The state, and which handles its map gives, which the state does not say.
pub type Begun = (Vec<u8>, Option<u64>);
pub type Fresh = Box<dyn FnOnce() -> Result<Begun> + Send>;

/// Whoever computes asks this now and then.
#[derive(Clone)]
pub struct Patience {
    stop: Arc<AtomicBool>,
    until: Instant,
}
impl Patience {
    pub fn new() -> Self {
        Self { stop: Arc::default(), until: Instant::now() + LONGEST }
    }
    pub fn go_on(&self) -> Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(Fault::new("the game ended before they were computed again"));
        }
        if Instant::now() > self.until {
            return Err(Fault::new("they take too long to compute again"));
        }
        Ok(())
    }
}

/// All that belongs to the moment in which the card was opened.
pub struct Moment {
    pub picture: Result<Coming>,
    /// A large world takes a moment to write.
    pub state: Make,
    /// What the hands did, line by line.
    pub hands: String,
    pub record: Result<Record>,
    /// What a new game begins with, to know later what was repaired since.
    pub fresh: Fresh,
}

/// What came of it.
struct Made {
    picture: Option<Pixels>,
    facts: Value,
    missing: Vec<String>,
}

/// A note that somebody is writing.
pub struct Draft {
    pub number: u32,
    folder: PathBuf,
    patience: Patience,
    made: Option<JoinHandle<Made>>,
    written: Value,
    /// The system lets go of it when the program ends, however that happens.
    lock: Option<File>,
}

/// What a note says, also one that could not be finished: nobody writes there any more, and it has all that is known.
pub fn facts(folder: &Path) -> Option<Value> {
    let read = |name: &str| -> Option<Value> { serde_json::from_slice(&fs::read(folder.join(name)).ok()?).ok() };
    let is_written = || {
        let lock = File::open(folder.join(LOCK));
        lock.is_ok_and(|file| matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock)))
    };
    read(NOTE).or_else(|| if is_written() { None } else { read(DRAFT) })
}

/// The folder of the next note. Two games can ask at once.
fn reserve(root: &Path) -> Result<(u32, PathBuf)> {
    let all = root.join(FOLDER);
    let fault = |e: std::io::Error| {
        Fault::from(e).at(all.to_string_lossy(), 0).fix("the folder of the game has to be writable to keep a note")
    };
    fs::create_dir_all(&all).map_err(fault)?;
    let numbers = fs::read_dir(&all).map_err(fault)?.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok());
    let mut number: u32 = numbers.filter(|number| *number < MOST).max().unwrap_or(0);
    loop {
        number += 1;
        let folder = all.join(number.to_string());
        match fs::create_dir(&folder) {
            Ok(()) => return Ok((number, folder)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(fault(e)),
        }
    }
}

impl Draft {
    pub fn begin(root: &Path, patience: Patience, moment: Moment) -> Result<Self> {
        let (number, folder) = reserve(root)?;
        // Without locks, as on some drives of a network, a draft only shows too early.
        let lock = File::create(folder.join(LOCK)).ok().filter(|file| file.try_lock().is_ok());
        let to = folder.clone();
        let work = move || guard(|| make(&to, moment)).unwrap_or_else(|fault| nothing(&fault));
        let made = std::thread::Builder::new().name("note".into()).stack_size(jobs::STACK).spawn(work)?;
        Ok(Self { number, folder, patience, made: Some(made), written: Value::Null, lock })
    }

    /// The words as they are now. They are on the disk before the next letter.
    pub fn write(&mut self, facts: &Value) -> Result<()> {
        if self.written != *facts {
            // Not with a flush to the disk, which would hold up the picture at each letter.
            let (file, next) = (self.folder.join(DRAFT), self.folder.join("draft.tmp"));
            fs::write(&next, facts.to_string())?;
            fs::rename(next, file)?;
            self.written = facts.clone();
        }
        Ok(())
    }

    /// Nothing is written there any more, so nothing of it may come back.
    pub fn forget(&mut self) -> Result<()> {
        if !self.written.is_null() {
            fs::remove_file(self.folder.join(DRAFT))?;
            self.written = Value::Null;
        }
        Ok(())
    }

    /// Nobody wants to keep it.
    pub fn drop_it(mut self) {
        self.patience.stop.store(true, Ordering::Relaxed);
        let _ = self.forget();
        let (made, folder, lock) = (self.made.take(), self.folder.clone(), self.lock.take());
        std::thread::spawn(move || {
            drop(made.map(JoinHandle::join));
            // On Windows a program that looks for viruses can hold a file for a moment.
            for _ in 0..20 {
                if !folder.join(DRAFT).exists() || fs::remove_file(folder.join(DRAFT)).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            drop(lock);
            let _ = fs::remove_dir_all(folder);
        });
    }

    /// Nobody writes any more. The thread ends when all of it is on the disk, and whoever ends the program waits for that.
    /// Nobody tells the player about one that `is_quiet`.
    pub fn publish(mut self, mut facts: Value, at: [f32; 2], is_quiet: bool) -> Result<Writing> {
        self.write(&facts)?;
        let (made, folder, lock) = (self.made.take(), self.folder.clone(), self.lock.take());
        let work = move || {
            let made = made.map(JoinHandle::join);
            let mut made = match made {
                Some(Ok(made)) => made,
                _ => nothing(&Fault::new("the note could not be finished")),
            };
            if let Some(picture) = &mut made.picture {
                ring(picture, at);
                // The one without the ring is there already, if this fails.
                let ringed = encode_small(picture, &folder.join("ring.tmp"))
                    .and_then(|()| Ok(fs::rename(folder.join("ring.tmp"), folder.join("picture.png"))?));
                if let Err(fault) = ringed {
                    made.missing.push(format!("the ring in the picture: {}", fault.cause));
                }
            }
            if let (Some(facts), Some(more)) = (facts.as_object_mut(), made.facts.as_object()) {
                facts.extend(more.clone());
            }
            if !made.missing.is_empty() {
                facts["missing"] = json!(made.missing);
            }
            disk::replace_json(&folder.join(NOTE), facts.to_string().as_bytes())?;
            let _ = fs::remove_file(folder.join(DRAFT));
            drop(lock);
            let _ = fs::remove_file(folder.join(LOCK));
            Ok(())
        };
        let thread = std::thread::Builder::new().name("note".into()).spawn(work)?;
        Ok(Writing { number: self.number, is_quiet, patience: self.patience.clone(), thread: Some(thread) })
    }
}

/// A note that is being finished.
pub struct Writing {
    pub number: u32,
    pub is_quiet: bool,
    patience: Patience,
    thread: Option<JoinHandle<Result<()>>>,
}
impl Writing {
    pub fn is_done(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
    /// Wait for it, with the recording.
    pub fn wait(mut self) -> Result<()> {
        self.end()
    }
    /// The program ends. What is not computed yet is left out, and the note says so.
    pub fn hurry(mut self) -> Result<()> {
        self.patience.stop.store(true, Ordering::Relaxed);
        self.end()
    }
    fn end(&mut self) -> Result<()> {
        let lost = || Err(Fault::new("the note could not be finished"));
        self.thread.take().map_or(Ok(()), |thread| thread.join().unwrap_or_else(|_| lost()))
    }
}
impl Drop for Writing {
    fn drop(&mut self) {
        self.patience.stop.store(true, Ordering::Relaxed);
        let _ = self.end();
    }
}

fn nothing(fault: &Fault) -> Made {
    Made { picture: None, facts: json!({}), missing: vec![fault.to_string()] }
}

/// So many values of the game itself are told, and no long ones.
const VALUES: usize = 24;
const LONG: usize = 80;

/// What a game counts beside its world, such as lives and the score.
fn counted(state: &[u8]) -> Value {
    let saved: Value = serde_json::from_slice(state).unwrap_or_default();
    let all = saved["state"].as_object().into_iter().flatten();
    let short = |value: &Value| match value {
        Value::Number(_) | Value::Bool(_) => true,
        Value::String(text) => text.len() < LONG,
        _ => false,
    };
    let some = all.filter(|(_, value)| short(value)).take(VALUES);
    Value::Object(some.map(|(key, value)| (key.clone(), value.clone())).collect())
}

fn make(folder: &Path, moment: Moment) -> Made {
    let mut made = Made { picture: None, facts: json!({}), missing: Vec::new() };
    let mut lacks = |what: &str, fault: &Fault| made.missing.push(format!("{what}: {}", fault.cause));
    match moment.picture.and_then(|picture| (*picture).clone()) {
        Ok(picture) => {
            if let Err(fault) = encode_small(&picture, &folder.join("picture.png")) {
                lacks("the picture", &fault);
            }
            made.picture = Some(picture);
        }
        Err(fault) => lacks("the picture", &fault),
    }
    let state = (moment.state)();
    for (name, bytes) in [("now.state", &state[..]), ("hands.txt", moment.hands.as_bytes())] {
        if let Err(e) = fs::write(folder.join(name), bytes) {
            lacks(name, &e.into());
        }
    }
    made.facts["state"] = counted(&state);
    let recorded = moment.record.and_then(|record| record()).and_then(|(replay, before)| {
        fs::write(folder.join("before.state"), before)?;
        fs::write(folder.join("last.replay"), replay.to_bytes())?;
        Ok(replay)
    });
    let fresh = guard(moment.fresh).flatten().and_then(|(fresh, handles)| {
        fs::write(folder.join("fresh.state"), fresh)?;
        Ok(handles)
    });
    match fresh {
        Ok(handles) => made.facts["handles"] = handles.into(),
        Err(fault) => lacks("what a new game begins with", &fault),
    }
    match recorded {
        Ok(replay) => made.facts["recorded"] = json!([replay.from.0, replay.until.0]),
        Err(fault) => lacks("the recording", &fault),
    }
    made
}

/// Where the player has pointed, as a light ring between two dark ones, so that it is seen on everything.
fn ring(picture: &mut Pixels, [x, y]: [f32; 2]) {
    let unit = (picture.height as f32 / 720.).clamp(0.7, 3.);
    let (radius, half) = (22. * unit, 1.6 * unit);
    let far = radius + half * 2.5;
    let range = |at: f32, size: u32| (at - far).max(0.) as u32..((at + far).ceil().max(0.) as u32).min(size);
    for row in range(y, picture.height) {
        for column in range(x, picture.width) {
            let (dx, dy) = (column as f32 + 0.5 - x, row as f32 + 0.5 - y);
            let off = (dx.hypot(dy) - radius).abs();
            let light = (half + 0.5 - off).clamp(0., 1.);
            let dark = (half * 2. + 0.5 - off).clamp(0., 1.) * 0.75;
            let at = (row as usize * picture.width as usize + column as usize) * 4;
            for (one, color) in picture.rgba[at..at + 3].iter_mut().zip([98., 185., 245.]) {
                let below = f32::from(*one) * (1. - dark);
                *one = (below + (color - below) * light).round() as u8;
            }
        }
    }
}
