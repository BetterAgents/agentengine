//! The game of a player that ends without them, because the graphics card has stopped or there is no picture: kept as it was,
//! and offered at the next start.
//!
//! The state is whole then, for no step draws. It is no saved game of the player: it lies beside their profile
//! under a name that no list shows and no [`Step::load`](crate::Step::load) reaches, and it is offered once. Only what a
//! room was playing lies with the saved rooms, because the menu of the lobby is the way into one.
use crate::any::AnyGame;
use crate::crash::guard;
use crate::disk;
use crate::saves::{self, Saved};
use crate::session::Session;
use agentengine_core::{Fault, Result};
use agentengine_platform::{Input, KEY_ENTER, KEY_ESCAPE, KEY_KP_ENTER};
use agentengine_reflect::{Value, serde_json};
use std::path::PathBuf;

/// Beside the profile. A name with a dot is that of no saved game.
const FILE: &str = "player.unfinished.json";
/// Of a room, in the list of those that its player can go on with.
#[cfg(feature = "p2p")]
const ROOM: &str = "unfinished";

/// Where somebody is whose window has to end.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Place {
    /// In the game itself.
    #[default]
    Alone,
    /// In the menu of a lobby, where no game runs.
    #[cfg(feature = "p2p")]
    Menu,
    /// In a room, whose world is here.
    #[cfg(feature = "p2p")]
    Host,
    /// In a room, whose world is at its host.
    #[cfg(feature = "p2p")]
    Guest,
}

impl Place {
    /// Whether others play there too.
    #[cfg(not(feature = "packaged"))]
    pub fn is_room(self) -> bool {
        match self {
            Self::Alone => false,
            #[cfg(feature = "p2p")]
            Self::Menu => false,
            #[cfg(feature = "p2p")]
            Self::Host | Self::Guest => true,
        }
    }
    /// Whether a game can go on here that was played alone.
    pub fn is_free(self) -> bool {
        match self {
            Self::Alone => true,
            #[cfg(feature = "p2p")]
            Self::Menu => true,
            #[cfg(feature = "p2p")]
            _ => false,
        }
    }
}

/// What became of the game of somebody whose window ends.
#[derive(Debug, PartialEq)]
pub(crate) enum Kept {
    /// The next start offers it.
    Offered,
    /// It is in the list of rooms, under this name.
    #[cfg(feature = "p2p")]
    Room(String),
    /// For an author, who starts with `--state`.
    State(PathBuf),
    /// There was nothing to lose here.
    Nothing,
    /// The world goes on at the host.
    #[cfg(feature = "p2p")]
    AtHost,
}

/// Why it ended, for whoever has played.
pub(crate) fn told(fault: &Fault, kept: &Result<Kept>) -> Fault {
    let cause = if agentengine_gpu::is_full(fault) {
        "the graphics card has no memory left, so the game had to end"
    } else {
        "the graphics card has stopped, so the game had to end"
    };
    let advice = if agentengine_gpu::is_full(fault) {
        "Close other programs, or choose a lower quality in the settings of the game"
    } else {
        "If this comes back, install the newest driver of the graphics card"
    };
    Fault::new(cause).fix(format!("{}{advice}", said(kept)))
}

/// The same for what is not the fault of the card, and keeps its own cause.
pub(crate) fn also(fault: Fault, kept: &Result<Kept>) -> Fault {
    let mut fix = said(kept);
    #[cfg(feature = "p2p")]
    if *kept == Ok(Kept::AtHost) {
        // It need not be there any more.
        return fault;
    }
    if fix.is_empty() {
        return fault;
    }
    if *kept == Ok(Kept::Offered) {
        fix += "If it ends there again, begin as usual. ";
    }
    if !fault.fix.is_empty() {
        fix += &format!("And {}", fault.fix);
    }
    Fault { fix: fix.trim_end().trim_end_matches('.').into(), ..fault }
}

/// What the player can do about it, in whole sentences.
fn said(kept: &Result<Kept>) -> String {
    match kept {
        Ok(Kept::Offered) => "Nothing is lost: start the game again, and it offers to go on from here. ".into(),
        #[cfg(feature = "p2p")]
        Ok(Kept::Room(name)) => {
            format!("Nothing is lost: start the game again, and go on with the saved room `{name}`. ")
        }
        #[cfg(feature = "p2p")]
        Ok(Kept::AtHost) => "The room goes on without you: start the game again, and ask for a new invitation. ".into(),
        Ok(Kept::State(file)) => format!("`--state {}` goes on from here. ", file.display()),
        Ok(Kept::Nothing) => String::new(),
        Err(why) => format!("Where you were could not be kept: {why}. "),
    }
}

/// For a box of the system, where whoever reads it knows nothing of a cause and its fix.
#[cfg_attr(not(all(feature = "packaged", any(windows, target_os = "macos"))), allow(dead_code))]
pub(crate) fn for_player(fault: &Fault) -> String {
    let mut cause = fault.cause.chars();
    let first = cause.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
    let file = if fault.file.is_empty() { String::new() } else { format!(" ({})", fault.file) };
    format!("{first}{}{file}.\n\n{}", cause.as_str(), fault.fix).trim_end().to_owned()
}

impl Session<dyn AnyGame> {
    fn unfinished_file(&self) -> Option<PathBuf> {
        // The player of an author has one too, and `cargo run` shall begin where it always does.
        self.reports.as_ref()?;
        Some(self.player.file()?.with_file_name(FILE))
    }

    /// Keep what is played here, because the window ends and the state is whole.
    pub(crate) fn keep_unfinished(&mut self, place: Place) -> Result<Kept> {
        // Half a step is no state, and a recording can be played again.
        if self.tick.0 == 0 || !self.is_whole() || self.is_played() {
            return Ok(Kept::Nothing);
        }
        let saved = Saved { when: saves::now(), ..Saved::default() };
        match place {
            Place::Alone => {}
            #[cfg(feature = "p2p")]
            Place::Menu => return Ok(Kept::Nothing),
            #[cfg(feature = "p2p")]
            Place::Guest => return Ok(Kept::AtHost),
            #[cfg(feature = "p2p")]
            Place::Host => return self.keep_room(saved),
        }
        let (file, bytes) = match self.unfinished_file() {
            Some(file) => (file, self.text_of(Some(&saved))?),
            None => {
                let name = format!("{}-{}-tick{}", self.base().kind.name, std::process::id(), self.tick.0);
                let file = self.root.join(crate::crash::FOLDER).join(format!("{name}.state.json"));
                (file, self.text_of(None)?)
            }
        };
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // One that nobody has gone on with, for want of a mod, is the one before this.
        disk::replace_and_keep(&file, &bytes, None)
            .map_err(|e| Fault::from(e).at(file.display().to_string(), 0).fix("check the disk and its permissions"))?;
        Ok(if self.reports.is_some() { Kept::Offered } else { Kept::State(file) })
    }

    fn text_of(&self, saved: Option<&Saved>) -> Result<Vec<u8>> {
        guard(|| saved.map_or_else(|| self.save(), |saved| self.save_as(saved)))
    }

    /// Under a name that nobody has, whatever it is in capitals: most disks of Windows and of a Mac do not tell them apart.
    #[cfg(feature = "p2p")]
    fn keep_room(&mut self, saved: Saved) -> Result<Kept> {
        let bytes = self.text_of(Some(&saved))?;
        // Of what was saved before.
        let faults = self.saves.borrow_mut().take_faults(true);
        faults.iter().for_each(|fault| self.fault(fault));
        let mut saves = self.saves.borrow_mut();
        let all: Vec<_> = saves.list().into_iter().map(|one| one.name.to_lowercase()).collect();
        let is_free = |name: &String| !all.contains(name);
        let names = std::iter::once(ROOM.to_owned()).chain((2..).map(|n| format!("{ROOM} {n}")));
        let name = names.into_iter().find(is_free).unwrap_or_else(|| ROOM.into());
        saves.write(Saved { name: name.clone(), ..saved }, Box::new(move || bytes), None);
        match saves.take_faults(true).into_iter().next() {
            Some(fault) => Err(fault),
            None => Ok(Kept::Room(name)),
        }
    }
}

/// The game that is there from the last time, and a question over the first picture of this one.
pub(crate) struct Offer {
    file: PathBuf,
    bytes: Vec<u8>,
    ago: f64,
    /// Why it cannot go on.
    failed: Option<Fault>,
}

/// What the player has answered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Answer {
    GoOn,
    Begin,
}

impl Offer {
    pub fn of(session: &Session<dyn AnyGame>) -> Option<Self> {
        let file = session.unfinished_file()?;
        let bytes = std::fs::read(&file).ok()?;
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            // Nobody can go on from it, and it would be asked about at each start.
            let _ = std::fs::rename(&file, disk::before(&file));
            return None;
        };
        let ago = (saves::now() - value["when"].as_f64().unwrap_or(0.)).max(0.);
        Some(Self { file, bytes, ago, failed: None })
    }

    pub fn text(&self) -> String {
        if let Some(fault) = &self.failed {
            return format!(
                "The game from the last time cannot go on here: {}\n\nPress Enter, or the lower button of a gamepad, to begin as \
                 usual.",
                fault.cause
            );
        }
        let minutes = (self.ago / 60.).round() as u64;
        let when = match minutes {
            0 | 1 => "a moment ago".into(),
            2..120 => format!("{minutes} minutes ago"),
            120..2880 => format!("{} hours ago", minutes / 60),
            _ => format!("{} days ago", minutes / 1440),
        };
        format!(
            "Your last game had to end while you played, {when}. It is still here.\n\n\
             Enter, or the lower button of a gamepad: go on from there\n\
             Escape, or the right button: begin as usual"
        )
    }

    /// What this event says to the question. Everything else that the player does now means nothing.
    pub fn answer(&self, event: &Input) -> Option<Answer> {
        let answer = match *event {
            Input::Key { code: KEY_ENTER | KEY_KP_ENTER, down: true, repeat: false, .. }
            | Input::PadButton { button: 0, down: true, .. } => Answer::GoOn,
            Input::Key { code: KEY_ESCAPE, down: true, repeat: false, .. }
            | Input::PadButton { button: 1, down: true, .. } => Answer::Begin,
            _ => return None,
        };
        Some(if self.failed.is_some() { Answer::Begin } else { answer })
    }

    /// Go on from there, or not. It is asked only once, and stays as the one before the next. `None` when that is done, and
    /// otherwise the player has to hear why it is not. Then the next start asks again, for a mod can be on by then.
    pub fn settle(mut self, answer: Answer, session: &mut Session<dyn AnyGame>) -> Option<Self> {
        if answer == Answer::GoOn
            && let Err(fault) = session.load(&self.bytes)
        {
            session.fault(&fault);
            self.failed = Some(fault);
            return Some(self);
        }
        if self.failed.is_none() && std::fs::rename(&self.file, disk::before(&self.file)).is_err() {
            let _ = std::fs::remove_file(&self.file);
        }
        None
    }
}

#[cfg(test)]
mod tests;
