//! Somebody has answered a note, and the player tries the same moment once more, in the same window. Then they say whether
//! it is better. Their own game stands still meanwhile, and nothing of the trial gets into it.
use super::card::Ask;
use super::carry::Carried;
use super::go::repaired;
use super::keep::{FOLDER, facts};
use crate::any::{AnyGame, Held};
use crate::game::Game;
use crate::host::Host;
use crate::unfinished::Place;
use agentengine_core::{Fault, Result};
use agentengine_platform::Input;
use agentengine_reflect::serde_json::from_slice;
use agentengine_reflect::{Value, json};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the window looks for answers.
const OFTEN: Duration = Duration::from_millis(500);
/// So many seconds it says that there is one.
const SAID: f64 = 12.;
const BEGIN: &str = "The same moment, with what was repaired. Press a key to begin. {}: say how it is";
const COMES: &str = "The repaired game comes in a moment, and goes on from here";
/// So many of the things that differ stand on the card.
const LEFT: usize = 3;

/// An answer that nobody has tried.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub number: u32,
    pub answer: u32,
    /// What the player has said, and what was done then.
    text: String,
    done: String,
    /// This window runs a program from before.
    is_old: bool,
    /// `agentengine`, which can start the one of now.
    tool: String,
}

#[derive(Default)]
pub struct Again {
    offers: Vec<Offer>,
    pub(super) looked: Option<Instant>,
    /// The last one that a line has told.
    told: Option<(u32, u32)>,
    pub(super) trial: Option<Trial>,
    /// Those that cannot be tried in this window, and why.
    pub(super) cannot: Vec<(Offer, String)>,
    /// What they have seen and not judged comes after all others, the last one at the end.
    later: Vec<(u32, u32)>,
    /// The start of a new program, which ends this one.
    starts: Option<JoinHandle<bool>>,
    /// Somebody closes the window, and not only the game of the trial ends.
    pub closes: bool,
}

pub(super) struct Trial {
    offer: Offer,
    /// The [`Host`] of the player.
    real: Held,
    /// It stands still until the player does something.
    waits: bool,
    /// What is not as in a new game, for the card.
    pub(super) left: String,
}

/// What they should know before they say that nothing has changed.
fn left(carried: Carried) -> String {
    let Carried { left, unknown, .. } = carried;
    let more = left.len().saturating_sub(LEFT);
    let mut all: Vec<String> = unknown.into_iter().chain(left.into_iter().take(LEFT)).collect();
    if more > 0 {
        all.push(format!("and {more} more"));
    }
    all.join("\n")
}

fn read(file: &Path) -> Option<Value> {
    from_slice(&fs::read(file).ok()?).ok()
}

/// Somebody in another window can have tried the same answer, and both are heard.
fn publish(whole: &Path, folder: &Path, answer: u32) -> std::io::Result<()> {
    let names = std::iter::once(String::new()).chain((2..).map(|n| format!("-{n}")));
    for file in names.map(|more| folder.join(format!("verdict-{answer}{more}.json"))) {
        match fs::hard_link(whole, &file) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Ok(()) => return Ok(()),
            // Some drives have no second name for a file.
            Err(_) => match put(whole, &file) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                done => return done,
            },
        }
    }
    Ok(())
}

/// The same without a link. Only one of two can make this file.
pub(super) fn put(whole: &Path, file: &Path) -> std::io::Result<()> {
    let text = fs::read(whole)?;
    let mut new = File::create_new(file)?;
    let done = new.write_all(&text).and_then(|()| new.sync_all());
    if done.is_err() {
        drop(new);
        let _ = fs::remove_file(file);
    }
    done
}

/// The card has no room for a whole report.
fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}..", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

impl Offer {
    /// The last answer to the note in this folder, if the player has not said anything about that.
    fn of(number: u32, folder: &Path) -> Option<Self> {
        let answer = (1..).take_while(|n| folder.join(format!("done-{n}.json")).exists()).last()?;
        if folder.join(format!("verdict-{answer}.json")).exists() {
            return None;
        }
        let (done, note) = (read(&folder.join(format!("done-{answer}.json")))?, facts(folder)?);
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let own = std::process::id();
        Some(Self {
            number,
            answer,
            text: text(&note["text"]),
            done: text(&done["text"]),
            is_old: done["old"].as_array().is_some_and(|all| all.iter().any(|pid| *pid == own)),
            tool: text(&done["tool"]),
        })
    }
    fn title(&self) -> String {
        format!("Note {}, \"{}\": {}", self.number, cut(&self.text, 40), cut(&self.done, 90))
    }
}

impl Again {
    pub fn waits(&self) -> bool {
        self.trial.as_ref().is_some_and(|trial| trial.waits)
    }
    /// The player does something, so the trial begins. `true` if it did not go on before.
    pub fn begins(&mut self, input: &Input) -> bool {
        let does = match input {
            Input::Key { down, repeat, .. } => *down && !repeat,
            Input::Button { down, .. } | Input::PadButton { down, .. } => *down,
            Input::PadAxis { value, .. } => value.abs() > 0.5,
            _ => false,
        };
        does && self.trial.as_mut().is_some_and(|trial| std::mem::take(&mut trial.waits))
    }
    /// The answer that they try, or can try. A card keeps it, because another one can come while it is open.
    pub fn offer(&self) -> Option<&Offer> {
        self.trial.as_ref().map(|trial| &trial.offer).or(self.offers.first())
    }
    /// What a card that is opened now asks.
    pub fn ask(&self) -> Ask {
        if let Some(trial) = &self.trial {
            return Ask::Judge { title: trial.offer.title(), why: String::new(), left: trial.left.clone() };
        }
        // The new window is on its way, and has the same answers.
        let Some(offer) = self.offers.first().filter(|_| self.starts.is_none()) else { return Ask::Wrong };
        match self.cannot.iter().find(|(judged, _)| judged == offer) {
            Some((_, why)) => Ask::Judge { title: offer.title(), why: why.clone(), left: String::new() },
            None => Ask::Try { title: offer.title(), is_old: offer.is_old },
        }
    }
    /// Whether they can choose another one.
    pub fn has_more(&self) -> bool {
        self.trial.is_none() && self.offers.len() > 1
    }
    /// The others come first now.
    pub fn put_off(&mut self, offer: &Offer) {
        let this = (offer.number, offer.answer);
        self.later.retain(|one| *one != this);
        self.later.push(this);
        self.sort();
    }
    fn sort(&mut self) {
        let later = &self.later;
        let place = |offer: &Offer| later.iter().position(|one| *one == (offer.number, offer.answer));
        self.offers.sort_by_key(|offer| (place(offer).map_or(0, |at| at + 1), offer.number));
    }
    /// `waits` is `true` if the new program has come.
    pub(super) fn start_with(&mut self, waits: impl FnOnce() -> bool + Send + 'static) {
        self.starts = Some(std::thread::spawn(waits));
    }
    fn look(&mut self, root: &Path) {
        if self.looked.is_some_and(|looked| looked.elapsed() < OFTEN) {
            return;
        }
        self.looked = Some(Instant::now());
        let all = fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten();
        let all = all.filter_map(|one| Offer::of(one.file_name().to_str()?.parse().ok()?, &one.path()));
        self.offers = all.collect();
        self.sort();
    }
}

impl Host<dyn AnyGame> {
    /// What an agent asks is about the game of the player, and that one waits.
    pub(crate) fn belongs_to_them(&self, verb: &str) -> Option<Fault> {
        // These are about the program, and not about one of both games.
        const BOTH: [&str; 9] = ["log", "stats", "describe", "scenarios", "quit", "variants", "work", "card", "frame"];
        if BOTH.contains(&verb) { None } else { self.is_theirs().err() }
    }
    /// Whoever keeps or changes the game now would mean that of the player.
    pub(crate) fn is_theirs(&self) -> Result<()> {
        let Some(trial) = &self.notes.again.trial else { return Ok(()) };
        Err(Fault::new(format!("the player tries the moment of note {} now", trial.offer.number))
            .fix("`agentengine notes --wait` says what they think of it, and then it is their own game again"))
    }
}

impl<G: Game> Host<G> {
    /// Tell of a new answer. `free` if the window has one game, which can be put aside.
    pub(super) fn tend_again(&mut self, place: Place) {
        let root = self.session.root.clone();
        let again = &mut self.notes.again;
        if again.starts.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(Ok(false) | Err(_)) = again.starts.take().map(JoinHandle::join)
        {
            self.say_line("The repaired game does not start. `agentengine restart` tells the agent why");
        }
        let again = &mut self.notes.again;
        if !self.notes.is_in_window || again.trial.is_some() || again.starts.is_some() {
            return;
        }
        #[cfg(feature = "p2p")]
        let place = if self.menu.lobby.is_some() { Place::Guest } else { place };
        if place != Place::Alone || self.session.is_played() {
            return again.offers.clear();
        }
        again.look(&root);
        let Some(offer) = again.offers.first() else { return };
        let now = Some((offer.number, offer.answer));
        if again.told != now && self.notes.card.is_none() && self.notes.line.is_none() {
            again.told = now;
            let more = if again.offers.len() > 1 { " and more" } else { "" };
            let text = format!("{}{more}. {}: try it", offer.title(), self.key_of_notes());
            self.notes.line = Some((text, self.menu.clock + SAID));
        }
    }

    /// Put the game of the player aside, and go to the moment of the note.
    pub(super) fn begin_trial(&mut self, offer: &Offer) {
        // An agent that is at it would go on in another game without knowing it.
        if self.session.is_recorded() {
            return self.say_line("The agent records this game now. Try it when that has ended");
        }
        if self.panel.held {
            return self.say_line("This game is held. F9 lets it go, and then you can try it");
        }
        if self.notes.again.starts.is_some() {
            return self.say_line(COMES);
        }
        if offer.is_old {
            return self.start_new(offer);
        }
        if let Err(fault) = self.try_offer(offer) {
            self.notes.again.cannot.push((offer.clone(), fault.cause.clone()));
            self.session.note(&format!("nobody can go back to the moment of note {}: {fault}", offer.number));
            let key = self.key_of_notes();
            self.say_line(format!("This moment cannot be played again. Play on, and say with {key} how it is"));
        }
    }
    fn try_offer(&mut self, offer: &Offer) -> Result<()> {
        let mut session = self.session.copy()?;
        session.leave_no_trace();
        let left = left(self.enter(&mut session, offer)?);
        let mut next = Host::new(session);
        next.remember();
        let real = self.take_turns(next);
        let mut held = Held::default();
        held.put(Box::new(real));
        self.notes.again.trial = Some(Trial { offer: offer.clone(), real: held, waits: true, left });
        self.say_begin();
        Ok(())
    }
    /// Some seconds before what was wrong, or if they are not known at that moment.
    fn enter(&self, session: &mut crate::session::Session<G>, offer: &Offer) -> Result<Carried> {
        let folder = self.folder_of(offer.number.into());
        // With the files of now, also for what comes into it later. What was sent to their own game is for that one.
        #[cfg(feature = "mods")]
        session.read_layers()?;
        session.restart_with(
            facts(&folder).and_then(|facts| facts["scene"].as_str().map(str::to_owned)).as_deref(),
            true,
        )?;
        session.take_over(session.controls.clone(), Vec::new());
        let file = if folder.join("before.state").exists() { "before.state" } else { "now.state" };
        repaired(session, &folder, file)?.load(session)
    }
    fn say_begin(&mut self) {
        let mut text = BEGIN.replace("{}", &self.key_of_notes());
        if self.notes.again.trial.as_ref().is_some_and(|trial| !trial.left.is_empty()) {
            text += ", and what is not as in a new game";
        }
        self.notes.line = Some((text, f64::INFINITY));
    }

    /// The same moment once more.
    pub(super) fn repeat_trial(&mut self) {
        let Some(trial) = &self.notes.again.trial else { return };
        let offer = trial.offer.clone();
        let next = self.session.copy().and_then(|mut session| {
            let left = left(self.enter(&mut session, &offer)?);
            Ok((session, left))
        });
        let (session, left) = match next {
            Ok(next) => next,
            Err(fault) => {
                self.session.fault(&fault);
                return self.say_line(format!("It cannot begin once more: {}", fault.cause));
            }
        };
        let mut next = Host::new(session);
        next.remember();
        drop(self.take_turns(next));
        if let Some(trial) = &mut self.notes.again.trial {
            (trial.waits, trial.left) = (true, left);
        }
        self.say_begin();
    }

    /// The player says what came of it. `note` is the new one, which has what is still wrong. Nobody is asked any more
    /// once that is on the disk.
    pub(super) fn give_verdict(&mut self, offer: &Offer, better: bool, text: &str, note: Option<u32>) -> Result<()> {
        let folder = self.folder_of(offer.number.into());
        let verdict = json!({"better": better, "text": text, "note": note, "when": crate::saves::now().round()});
        // Half of it would look as if they had said something, so it gets its name when it is whole.
        let whole = folder.join(format!("verdict-{}.{}.tmp", offer.answer, std::process::id()));
        let kept = File::create(&whole)
            .and_then(|mut new| new.write_all(verdict.to_string().as_bytes()).and_then(|()| new.sync_all()))
            .and_then(|()| publish(&whole, &folder, offer.answer));
        let _ = fs::remove_file(&whole);
        kept?;
        // Not only when it looks the next time.
        self.notes.again.offers.retain(|one| one != offer);
        self.notes.again.cannot.retain(|(one, _)| one != offer);
        Ok(())
    }

    /// Back to the game of the player, as it was.
    pub(crate) fn end_trial(&mut self) {
        let Some(mut trial) = self.notes.again.trial.take() else { return };
        let Some(mut real) = trial.real.take::<Self>() else { return };
        self.notes.again.put_off(&trial.offer);
        // Where they were in a menu and who has which place is theirs. Only the gamepads can be others now.
        let (menu, before) = (std::mem::take(&mut real.menu), real.session.controls.clone());
        let seats = before.seats();
        let (clock, was_held) = (self.menu.clock, self.panel.held);
        drop(self.take_turns(*real));
        self.menu = menu;
        self.session.controls.take_seats(seats);
        // What an agent has pressed there goes on. The fingers of the player have done something else since.
        self.session.controls.take_holds(&before);
        if was_held {
            // They have held the trial. Their game was not held when it began.
            self.panel.hold = Some(false);
        }
        self.notes.line = match self.notes.line.take() {
            Some((_, until)) if until.is_infinite() && self.notes.writing.is_empty() => None,
            line => line.map(|(text, until)| (text, until - clock + self.menu.clock)),
        };
        // They close the window and choose something in the same picture.
        self.session.quit |= self.notes.again.closes;
    }
    /// Whoever ends the program means both games.
    pub(crate) fn closes(&mut self) {
        self.notes.again.closes = true;
    }
    /// After the ticks: a trial that has come to an end, or cannot go on, does not take the window with it.
    pub(crate) fn tend_trial(&mut self) {
        let Some(trial) = &self.notes.again.trial else { return };
        let (offer, broken) = (trial.offer.clone(), self.session.broken.clone());
        if !self.session.quit && broken.is_none() {
            return;
        }
        let closes = self.notes.again.closes;
        if closes {
            // What stands on the card is a note of the trial.
            self.end_notes();
        }
        self.end_trial();
        self.session.quit = closes;
        if let Some(fault) = broken {
            self.session.fault(&fault);
            self.notes.again.cannot.retain(|(one, _)| *one != offer);
            self.notes.again.cannot.push((offer, format!("It has stopped there: {}", fault.cause)));
            self.say_line("The repaired game has stopped in that moment. This is yours again");
        }
    }

    /// The program of this window is from before the repair. The new one comes with the same state in its place.
    fn start_new(&mut self, offer: &Offer) {
        let mut command = Command::new(&offer.tool);
        command.args(["restart", "--game", &std::process::id().to_string()]).current_dir(&self.session.root);
        // Nobody reads what it says, so what is new waits for whoever does.
        command.env(agentengine_remote::UNREAD, "1");
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // It lives longer than this window.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let started = command
            .spawn()
            .map(|mut child| self.notes.again.start_with(move || child.wait().is_ok_and(|status| status.success())));
        match started {
            Ok(()) => {
                self.say_line(COMES);
            }
            Err(e) => self.say_line(format!("The repaired game cannot be started: {e}")),
        }
    }
}
