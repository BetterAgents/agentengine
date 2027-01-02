//! Somebody has answered a note, and the player tries the same moment once more, in the same window. Then they say whether
//! it is better. Their own game stands still meanwhile, and nothing of the trial gets into it.
use super::card::Ask;
use super::go::repaired;
use super::keep::{FOLDER, NOTE};
use crate::any::{AnyGame, Held};
use crate::disk;
use crate::game::Game;
use crate::host::Host;
use crate::unfinished::Place;
use agentengine_core::{Fault, Result};
use agentengine_platform::Input;
use agentengine_reflect::serde_json::from_slice;
use agentengine_reflect::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the window looks for answers.
const OFTEN: Duration = Duration::from_millis(500);
/// So many seconds it says that there is one.
const SAID: f64 = 12.;
const BEGIN: &str = "The same moment, with what was repaired. Press a key to begin. {}: say how it is";

/// An answer that nobody has tried.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub number: u32,
    answer: u32,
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
    /// An offer that cannot be tried in this window, and why.
    pub(super) cannot: Option<(u32, String)>,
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
}

fn read(file: &Path) -> Option<Value> {
    from_slice(&fs::read(file).ok()?).ok()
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
        let (done, note) = (read(&folder.join(format!("done-{answer}.json")))?, read(&folder.join(NOTE))?);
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
    /// The note whose answer they try, or can try.
    pub fn number(&self) -> Option<u32> {
        let trial = self.trial.as_ref().map(|trial| &trial.offer);
        trial.or(self.offers.first()).map(|offer| offer.number)
    }
    /// What a card that is opened now asks.
    pub fn ask(&self) -> Ask {
        if let Some(trial) = &self.trial {
            return Ask::Judge { title: trial.offer.title(), why: String::new() };
        }
        let Some(offer) = self.offers.first() else { return Ask::Wrong };
        match &self.cannot {
            Some((number, why)) if *number == offer.number => Ask::Judge { title: offer.title(), why: why.clone() },
            _ => Ask::Try { title: offer.title(), is_old: offer.is_old },
        }
    }
    fn look(&mut self, root: &Path) {
        if self.looked.is_some_and(|looked| looked.elapsed() < OFTEN) {
            return;
        }
        self.looked = Some(Instant::now());
        let all = fs::read_dir(root.join(FOLDER)).into_iter().flatten().flatten();
        let all = all.filter_map(|one| Offer::of(one.file_name().to_str()?.parse().ok()?, &one.path()));
        self.offers = all.collect();
        self.offers.sort_by_key(|offer| offer.number);
    }
}

impl Host<dyn AnyGame> {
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
    pub(super) fn begin_trial(&mut self) {
        let Some(offer) = self.notes.again.offers.first().cloned() else { return };
        if offer.is_old {
            return self.start_new(&offer);
        }
        if let Err(fault) = self.try_offer(&offer) {
            self.notes.again.cannot = Some((offer.number, fault.cause.clone()));
            self.session.note(&format!("nobody can go back to the moment of note {}: {fault}", offer.number));
            let key = self.key_of_notes();
            self.say_line(format!("This moment cannot be played again. Play on, and say with {key} how it is"));
        }
    }
    fn try_offer(&mut self, offer: &Offer) -> Result<()> {
        let mut session = self.session.copy()?;
        session.leave_no_trace();
        self.enter(&mut session, offer)?;
        let mut next = Host::new(session);
        next.remember();
        let real = self.take_turns(next);
        let mut held = Held::default();
        held.put(Box::new(real));
        self.notes.again.trial = Some(Trial { offer: offer.clone(), real: held, waits: true });
        self.say_begin();
        Ok(())
    }
    /// Some seconds before what was wrong, or if they are not known at that moment.
    fn enter(&self, session: &mut crate::session::Session<G>, offer: &Offer) -> Result<()> {
        let folder = self.folder_of(offer.number.into());
        let file = if folder.join("before.state").exists() { "before.state" } else { "now.state" };
        let (state, _) = repaired(session, &folder, file)?;
        session.load(&state)
    }
    fn say_begin(&mut self) {
        let text = BEGIN.replace("{}", &self.key_of_notes());
        self.notes.line = Some((text, f64::INFINITY));
    }

    /// The same moment once more.
    pub(super) fn repeat_trial(&mut self) {
        let Some(trial) = &self.notes.again.trial else { return };
        let offer = trial.offer.clone();
        let mut session = match self.session.copy() {
            Ok(session) => session,
            Err(fault) => return self.session.fault(&fault),
        };
        if let Err(fault) = self.enter(&mut session, &offer) {
            return self.session.fault(&fault);
        }
        let mut next = Host::new(session);
        next.remember();
        drop(self.take_turns(next));
        if let Some(trial) = &mut self.notes.again.trial {
            trial.waits = true;
        }
        self.say_begin();
    }

    /// The player says what came of it. `note` is the new one, which has what is still wrong.
    pub(super) fn give_verdict(&mut self, better: bool, text: &str, note: Option<u32>) {
        let trial = self.notes.again.trial.as_ref().map(|trial| &trial.offer);
        let Some(offer) = trial.or(self.notes.again.offers.first()).cloned() else { return };
        let file = self.folder_of(offer.number.into()).join(format!("verdict-{}.json", offer.answer));
        let verdict = json!({"better": better, "text": text, "note": note, "when": crate::saves::now().round()});
        if let Err(fault) = disk::replace_json(&file, verdict.to_string().as_bytes()).map_err(Fault::from) {
            self.not_kept(&fault);
        } else if better {
            self.say_line("The agent hears that it is better.");
        }
        // Not only when it looks the next time.
        self.notes.again.offers.retain(|one| *one != offer);
        self.notes.again.cannot = None;
    }

    /// Back to the game of the player, as it was.
    pub(super) fn end_trial(&mut self) {
        let Some(mut trial) = self.notes.again.trial.take() else { return };
        if let Some(real) = trial.real.take::<Self>() {
            drop(self.take_turns(*real));
        }
        if self.notes.line.as_ref().is_some_and(|(_, until)| until.is_infinite()) {
            self.notes.line = None;
        }
    }
    /// After the ticks: a trial that has come to an end, or cannot go on, does not take the window with it.
    pub(crate) fn tend_trial(&mut self) {
        let Some(trial) = &self.notes.again.trial else { return };
        let (number, broken) = (trial.offer.number, self.session.broken.clone());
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
            self.notes.again.cannot = Some((number, format!("It has stopped there: {}", fault.cause)));
            self.say_line("The repaired game has stopped in that moment. This is yours again");
        }
    }

    /// The program of this window is from before the repair. The new one comes with the same state in its place.
    fn start_new(&mut self, offer: &Offer) {
        let mut command = Command::new(&offer.tool);
        command.args(["restart", "--game", &std::process::id().to_string()]).current_dir(&self.session.root);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // It lives longer than this window.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let started = command
            .spawn()
            .map(|mut child| std::thread::spawn(move || child.wait().is_ok_and(|status| status.success())));
        match started {
            Ok(starts) => {
                self.notes.again.starts = Some(starts);
                self.say_line("The repaired game comes in a moment, and goes on from here");
            }
            Err(e) => self.say_line(format!("The repaired game cannot be started: {e}")),
        }
    }
}
