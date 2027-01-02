//! Where answers go: to the terminal, or into the answer of the MCP server.
use crate::problem::{Kind, Problem, Result};
use crate::show;
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The settings that hold for a whole call.
pub struct Context {
    pub json: bool,
    /// The most lines of one answer.
    pub most: usize,
    /// Which game is meant, by its name or its process.
    pub game: Option<String>,
    /// Who calls, if that is not a shell: several clients of `mcp` can work at the same game.
    pub by: String,
    /// Where to look for games, and what to build.
    pub folder: PathBuf,
    /// When the call has to come to an end.
    pub until: Instant,
    /// The time that somebody has asked for. Without it a single answer gets less.
    pub timeout: Option<Duration>,
    /// Whoever has called waits for as long as a game says that it works. Others hang up after a time of their own.
    pub waits: bool,
    /// This process does the work of a call, see `calls`. The time is for whoever waits for it, and the work has none.
    pub works: bool,
    /// Somebody has lost interest.
    pub cancelled: Arc<AtomicBool>,
    /// The answer as text, when it is not printed at once.
    collected: Option<String>,
    /// In MCP, the recent answers belong to this client, independently of any terminal session.
    pub answers: Option<std::collections::VecDeque<(Instant, u64)>>,
    /// The pictures of this call.
    pub pictures: Vec<PathBuf>,
    /// Those that `shot` has taken, with what a sheet writes below them.
    pub shots: Vec<crate::seen::Shot>,
    /// Whoever read the answers has closed the other end, such as `head`.
    unread: bool,
}

/// Agents often stop a command after two minutes. It is better to say before that how far it is.
pub const PATIENCE: Duration = Duration::from_secs(100);
/// What comes after a build has this long at least, or a build that ends just in time leaves nothing for the game.
const AFTER_BUILD: Duration = Duration::from_secs(15);
/// For the critic, who plays a whole game several times. On a busy computer that takes minutes, and nobody gets anything
/// from half of it.
pub const LONG: Duration = Duration::from_secs(900);
/// Enough for a look at a part of a state, and little enough to pay for.
pub const LINES: usize = 80;

/// How many bytes this process has printed for whoever called.
pub static SAID: AtomicU64 = AtomicU64::new(0);

/// Say what is wrong, beside the answer.
pub fn complain(text: &str) {
    SAID.fetch_add(text.len() as u64 + 1, Ordering::Relaxed);
    // With `2>&1 | head` nobody reads this either.
    let _ = writeln!(std::io::stderr(), "{text}");
}

impl Context {
    pub fn new(folder: PathBuf, timeout: Option<Duration>, patience: Duration) -> Self {
        Self {
            json: false,
            most: LINES,
            game: None,
            by: String::new(),
            folder,
            until: Instant::now() + timeout.unwrap_or(patience),
            timeout,
            waits: false,
            works: false,
            cancelled: Arc::default(),
            collected: None,
            answers: None,
            pictures: Vec::new(),
            shots: Vec::new(),
            unread: false,
        }
    }

    /// The settings for a part of the same call, which has as long as the whole.
    pub fn part(&self, folder: PathBuf, timeout: Option<Duration>) -> Self {
        let mut part = Self::new(folder, timeout, self.left());
        part.cancelled = self.cancelled.clone();
        part.waits = self.waits;
        part.works = self.works;
        part.game.clone_from(&self.game);
        part.by.clone_from(&self.by);
        part
    }

    pub fn collect(&mut self) {
        self.collected = Some(String::new());
    }
    pub fn take(&mut self) -> String {
        self.collected.replace(String::new()).unwrap_or_default()
    }

    pub fn say(&mut self, text: &str) {
        match &mut self.collected {
            Some(all) => {
                all.push_str(text);
                all.push('\n');
            }
            None if self.unread => {}
            None => {
                SAID.fetch_add(text.len() as u64 + 1, Ordering::Relaxed);
                let mut out = std::io::stdout().lock();
                // The rest of a script still has to run, and the exit code to tell how it went.
                self.unread = writeln!(out, "{text}").and_then(|()| out.flush()).is_err();
            }
        }
    }

    /// Lines of text, or the value for a program.
    pub fn answer(&mut self, text: Vec<String>, value: &Value, advice: &str) {
        if self.json {
            self.say(&value.to_string());
        } else if !text.is_empty() {
            let most = self.most;
            self.say(&show::cut(text, most, advice).join("\n"));
        }
    }

    /// Work that takes long begins, and nobody has said how long it may take.
    pub fn be_patient(&mut self) {
        if self.waits && self.timeout.is_none() {
            self.until = self.until.max(Instant::now() + LONG);
        }
    }

    /// It is built, and the game still has to answer.
    pub fn is_built(&mut self) {
        if self.timeout.is_none() {
            self.until = self.until.max(Instant::now() + AFTER_BUILD);
        }
    }

    /// How long one part of the work may take that says nothing meanwhile, such as an answer of the game.
    pub fn one(&self, usual: Duration) -> Duration {
        match self.timeout {
            Some(time) if self.works => time.max(usual),
            Some(_) => self.left().max(Duration::from_secs(1)),
            None => self.left().min(usual),
        }
    }

    pub fn left(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now())
    }

    /// Whether to go on with work that takes long.
    pub fn go_on(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Problem::new(Kind::Late, "cancelled"));
        }
        Ok(())
    }
}
