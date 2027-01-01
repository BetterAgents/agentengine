//! What stays with a player whose game cannot go on: a report, and a recording of the last minutes that leads there.
//! Both lie in the folder of the player. The engine sends them to nobody.
use agentengine_core::{Fault, Result, Tick};
use agentengine_sim::{Recorder, Replay};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Below the folder of the player.
pub(crate) const FOLDER: &str = "crash";
/// The version of the game, beside the files of an exported one.
pub(crate) const VERSION: &str = "VERSION.txt";

/// Ticks between two beginnings. A recording has at least so many of what was before, if there were so many, and at most
/// twice as many.
const PART: u64 = 10 * 60 * Tick::RATE as u64;
/// Or as many as have so many bytes of commands.
const COMMANDS: usize = 8 << 20;
/// Ticks between two hashes. An author has one each second, but they take longer than all else here.
const HASHES: u64 = 10 * Tick::RATE as u64;

/// Worlds with more entities than this have no recording. Their hash alone would take several milliseconds of a tick.
pub(crate) const LARGE: usize = 100_000;

/// So many reports stay, the newest.
const REPORTS: usize = 5;
/// And all together have so many bytes at most, with that of now.
const DISK: u64 = 64 << 20;
/// The same for the text of one.
const TEXT: usize = 16 << 10;

/// The recording that runs all the time.
pub(crate) enum BlackBox {
    /// Everything since the last edit, for an author.
    All(Recorder),
    /// For a player.
    Minutes(Minutes),
}

impl BlackBox {
    pub fn record(&mut self, tick: Tick, commands: impl Iterator<Item = Vec<u8>>, hash: impl FnOnce() -> u64) {
        match self {
            Self::All(recorder) => recorder.record_bytes(tick, commands, hash),
            Self::Minutes(minutes) => minutes.record(tick, commands, hash),
        }
    }
    pub fn end(self, hash: impl FnOnce() -> u64) -> Replay {
        match self {
            Self::All(recorder) => recorder.end(hash),
            Self::Minutes(minutes) => minutes.end(hash),
        }
    }
}

/// A moment of the game from which it can be played again. During the game that is only a copy. The text of a large one
/// takes many times as long as a tick, so it is made when somebody needs it.
pub(crate) struct Beginning {
    pub tick: Tick,
    /// The state as a recording begins with it, and its hash.
    pub make: Box<dyn FnOnce() -> (Vec<u8>, u64)>,
}

/// The last minutes of a game, with a limit for what they take in memory: two copies of the game, and the commands since
/// the older one.
pub(crate) struct Minutes {
    seed: u64,
    start: Beginning,
    /// It takes the place of `start` when the next one comes.
    next: Option<Beginning>,
    until: Tick,
    commands: Vec<(Tick, Vec<u8>)>,
    hashes: Vec<(Tick, u64)>,
    /// Bytes of the commands since the last start.
    size: usize,
}

impl Minutes {
    pub fn new(seed: u64, start: Beginning) -> Self {
        let until = start.tick;
        Self { seed, start, next: None, until, commands: Vec::new(), hashes: Vec::new(), size: 0 }
    }
    /// The state that the recording leads from. What mods did before it is not needed.
    #[cfg(feature = "mods")]
    pub fn from(&self) -> Tick {
        self.start.tick
    }
    /// Whether it is time for [`go_on`](Self::go_on), after so many ticks or too many commands.
    pub fn is_full(&self, part: u64) -> bool {
        let last = self.next.as_ref().unwrap_or(&self.start).tick;
        self.until.0 - last.0 >= part || self.size >= COMMANDS
    }
    /// Take the state of now as a later start, and forget what was before the last one.
    pub fn go_on(&mut self, next: Beginning) {
        debug_assert_eq!(next.tick, self.until);
        if let Some(start) = self.next.replace(next) {
            self.commands.drain(..self.commands.partition_point(|(tick, _)| *tick <= start.tick));
            self.hashes.drain(..self.hashes.partition_point(|(tick, _)| *tick <= start.tick));
            self.start = start;
        }
        self.size = 0;
    }
    pub fn record(&mut self, tick: Tick, commands: impl Iterator<Item = Vec<u8>>, hash: impl FnOnce() -> u64) {
        debug_assert_eq!(tick, self.until.next(), "a step was not recorded");
        self.until = tick;
        for bytes in commands {
            self.size += bytes.len() + size_of::<(Tick, Vec<u8>)>();
            self.commands.push((tick, bytes));
        }
        if tick.0.is_multiple_of(HASHES) {
            self.hashes.push((tick, hash()));
        }
    }
    pub fn end(self, hash: impl FnOnce() -> u64) -> Replay {
        let Self { seed, start, until, commands, mut hashes, .. } = self;
        let from = start.tick;
        let (start, first) = (start.make)();
        hashes.insert(0, (from, first));
        if hashes.last().is_some_and(|(tick, _)| *tick != until) {
            hashes.push((until, hash()));
        }
        Replay { seed, from, start, until, commands, hashes }
    }
}

/// Where the reports of a player go, and what all of them say.
#[derive(Clone)]
pub(crate) struct Reports {
    pub folder: PathBuf,
    game: &'static str,
    version: String,
    /// Ticks between two beginnings of the recording.
    pub part: u64,
    /// Texts that tell who the player is.
    names: Vec<String>,
}

impl Reports {
    /// For the game in `files`, whose player has the folder `player`.
    pub fn new(game: &'static str, files: &Path, player: &Path) -> Self {
        let version = std::fs::read_to_string(files.join(VERSION)).unwrap_or_default().trim().to_owned();
        let home = ["HOME", "USERPROFILE"].into_iter().filter_map(std::env::var_os).map(PathBuf::from);
        let folders: Vec<PathBuf> =
            [files.to_owned(), player.to_owned(), std::env::temp_dir()].into_iter().chain(home).collect();
        let real = folders.iter().filter_map(|folder| folder.canonicalize().ok());
        let accounts = ["USER", "USERNAME", "LOGNAME"].into_iter().filter_map(|name| std::env::var(name).ok());
        let account = folders[3..].iter().filter_map(|home| Some(home.file_name()?.to_string_lossy().into_owned()));
        // One of a letter or two would be found in many words.
        let accounts = accounts.chain(account).filter(|name| name.chars().count() > 2);
        let mut names: Vec<_> =
            real.chain(folders.iter().cloned()).map(|folder| folder.display().to_string()).collect();
        names.extend(accounts);
        names.retain(|name| name.chars().count() > 2);
        // A folder before the one that it is in.
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        names.dedup();
        Self { folder: player.join(FOLDER), game, version, part: PART, names }
    }

    /// Write down why the game cannot go on. `more` is what else is known, a line for each, and `replay` leads there.
    /// The answer is the fault for the player, who has to know where that lies.
    pub fn leave(&self, fault: Fault, more: &[String], replay: Option<&Replay>) -> Fault {
        let place = match self.write(&fault, more, replay) {
            Ok(()) => format!(
                "a report lies in {}. It stays on this computer. Whoever has made the game can find the mistake with it",
                self.folder.display()
            ),
            Err(e) => format!("no report could be written: {e}"),
        };
        // What the player can do comes first, such as to install a driver.
        let fix = if fault.fix.is_empty() { place } else { format!("{}. And {place}", fault.fix) };
        Fault { fix, ..fault }
    }
    fn write(&self, fault: &Fault, more: &[String], replay: Option<&Replay>) -> Result<()> {
        std::fs::create_dir_all(&self.folder)?;
        let tick = replay.map_or(String::new(), |replay| format!("-tick{}", replay.until.0));
        let mut when = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let name = loop {
            let name = format!("{}-{when}{tick}", self.game);
            if ["txt", "replay"].iter().all(|end| !self.folder.join(format!("{name}.{end}")).exists()) {
                break name;
            }
            when += 1;
        };
        let bytes = replay.map(Replay::to_bytes).filter(|bytes| bytes.len() as u64 <= DISK - TEXT as u64);
        self.make_room(bytes.as_ref().map_or(0, |bytes| bytes.len() as u64) + TEXT as u64);
        let recording = match (&bytes, replay) {
            (Some(bytes), _) => {
                let file = self.folder.join(format!("{name}.replay"));
                match std::fs::write(&file, bytes) {
                    Ok(()) => format!(
                        "{name}.replay is a recording that leads there. Whoever has made the game plays it with\n    \
                         cargo run -- --replay {name}.replay\n\
                         in the version above, and adds --window to see it. It holds the state of the game, what the \
                         game keeps for the player, and what the player did."
                    ),
                    Err(e) => {
                        let _ = std::fs::remove_file(&file);
                        format!("There is no recording: {e}")
                    }
                }
            }
            (None, Some(_)) => "There is no recording, because it is too large.".into(),
            (None, None) => "There is no recording.".into(),
        };
        let text = self.text(fault, more);
        std::fs::write(self.folder.join(format!("{name}.txt")), format!("{text}\n{recording}\n"))?;
        Ok(())
    }
    fn text(&self, fault: &Fault, more: &[String]) -> String {
        let known =
            |version: &str| if version.is_empty() { "of an unknown version".to_owned() } else { version.to_owned() };
        let card = agentengine_gpu::opened().unwrap_or_else(|| "no graphics card was open".into());
        let fault = Fault { file: without_folders(&fault.file), ..fault.clone() };
        let text = format!(
            "{} {}, made with Agent Engine {}\n{}\n{card}\n\n{fault}\n\n{}\n",
            self.game,
            known(&self.version),
            env!("CARGO_PKG_VERSION"),
            agentengine_platform::system(),
            more.join("\n"),
        );
        let mut text = self.without_names(&text);
        text.truncate(text.floor_char_boundary(TEXT - 1024));
        text
    }
    /// The text for somebody who shall not learn who plays or what their folders are called.
    fn without_names(&self, text: &str) -> String {
        let is_folder = |name: &&String| name.contains(['/', '\\']);
        // As a text in quotes has the paths of Windows.
        let text = text.replace("\\\\", "\\");
        // What is left of a path begins with a `/` and loses its other folders then.
        let text = self.names.iter().filter(is_folder).fold(text, |text, name| replace(&text, name, ""));
        let text = without_folders(&text);
        self.names.iter().filter(|name| !is_folder(name)).fold(text, |text, name| replace(&text, name, "…"))
    }

    /// The name of a report without its ending, if that is the name of a file of one. The player can have notes there too.
    fn own<'a>(&self, file: &'a str) -> Option<&'a str> {
        let name = file.strip_suffix(".txt").or_else(|| file.strip_suffix(".replay"))?;
        let rest = name.strip_prefix(self.game)?.strip_prefix('-')?;
        let (when, tick) = rest.split_once("-tick").unwrap_or((rest, "0"));
        let number = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
        (number(when) && number(tick)).then_some(name)
    }
    /// Delete the oldest until there is room for one of so many bytes.
    fn make_room(&self, bytes: u64) {
        let mut all: std::collections::BTreeMap<String, (SystemTime, u64)> = Default::default();
        for file in std::fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let file_name = file.file_name();
            let Some(name) = file_name.to_str().and_then(|name| self.own(name)) else { continue };
            let Some(data) = file.metadata().ok().filter(std::fs::Metadata::is_file) else { continue };
            let one = all.entry(name.to_owned()).or_insert((SystemTime::UNIX_EPOCH, 0));
            *one = (one.0.max(data.modified().unwrap_or(SystemTime::UNIX_EPOCH)), one.1 + data.len());
        }
        let mut all: Vec<_> = all.into_iter().map(|(name, (time, size))| (time, name, size)).collect();
        all.sort();
        let (mut many, mut size) = (all.len() + 1, all.iter().map(|(.., size)| size).sum::<u64>() + bytes);
        for (_, name, its) in all {
            if many <= REPORTS && size <= DISK {
                break;
            }
            for end in ["replay", "txt"] {
                let _ = std::fs::remove_file(self.folder.join(format!("{name}.{end}")));
            }
            (many, size) = (many - 1, size - its);
        }
    }
}

/// Put `by` where `name` stands and is no part of a longer word, in capitals or not.
fn replace(text: &str, name: &str, by: &str) -> String {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut out = String::new();
    let mut done = 0;
    // That changes no lengths.
    for (at, _) in text.to_ascii_lowercase().match_indices(&name.to_ascii_lowercase()) {
        let end = at + name.len();
        if !word(text[..at].chars().next_back()) && !word(text[end..].chars().next()) {
            out += &text[done..at];
            out += by;
            done = end;
        }
    }
    out + &text[done..]
}

/// A text whose paths have only the name of the file, and for a file of code also where its `src` is. It rather takes too
/// much out: without quotes nobody knows where a path with spaces ends, and a last part without an ending can be a folder.
fn without_folders(text: &str) -> String {
    let is_cut = |c: char| c == '/' || c == '\\';
    let has_ending = |word: &str| {
        let ending = word.trim_end_matches(['.', ',', ';', ')']).rsplit_once('.');
        ending.is_some_and(|(name, end)| {
            !name.is_empty() && (1..=8).contains(&end.len()) && end.bytes().all(|c| c.is_ascii_alphanumeric())
        })
    };
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let before = out.chars().next_back();
        let begins = out.ends_with("..") || !before.is_some_and(|c| c.is_alphanumeric() || "._-".contains(c));
        let drive = c.is_ascii_alphabetic() && (rest[1..].starts_with(":\\") || rest[1..].starts_with(":/"));
        let skip = if drive { 2 } else { 0 };
        let whole = begins
            && rest[skip..].starts_with(is_cut)
            && rest[skip + 1..].chars().next().is_some_and(|c| !c.is_whitespace());
        if !whole {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let path = &rest[skip..];
        // Names of folders have a `'` too, so it only ends what it has begun.
        let quoted = before == Some('\'');
        let ends = |(at, c): &(usize, char)| {
            "\"`<>|:*?\n\t".contains(*c) || quoted && *c == '\'' && !path[at + 1..].starts_with(char::is_alphanumeric)
        };
        let path = &path[..path.char_indices().find(ends).map_or(path.len(), |(at, _)| at)];
        let last = path.rfind(is_cut).unwrap_or(0);
        let code = ["/src/", "\\src\\"].iter().filter_map(|src| path[..=last].rfind(src)).max();
        out += "…";
        if path[last + 1..].split_whitespace().any(has_ending) {
            out += &path[code.map_or(last, |src| path[..src].rfind(is_cut).unwrap_or(0))..];
        }
        rest = &rest[skip + path.len()..];
    }
    out
}

#[cfg(test)]
mod tests;
