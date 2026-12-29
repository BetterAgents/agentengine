//! What has just happened in a game that runs: see it again as a film, or go back to it.
//!
//! The game keeps a copy of itself every few seconds, and what the hands did before each tick. That is enough to compute
//! the last ticks once more, aside and bit for bit, while the game itself stays where it is.
use crate::controls::Controls;
use crate::film::{Film, Filming, Strip};
use crate::game::Game;
use crate::host::{Host, known, whole};
use crate::tape::{Hands, Tape};
use agentengine_core::{Fault, Result, Tick};
use agentengine_reflect::{Value, json, variant};
use std::collections::BTreeMap;

/// So many names, and so many times of each, are read at a glance.
const NAMES: usize = 8;
const TIMES: usize = 4;
/// Ticks between two times that are told as one.
const NEAR: usize = 6;

/// Such as `5 s` or `0.1 s`.
pub(crate) fn seconds(ticks: usize) -> String {
    format!("{} s", (ticks as f64 * Tick::DT * 10.).round() / 10.)
}

/// What to know if somebody has changed the game: the tick before each time, that after it and how many are lost there,
/// and how many are lost in the end.
pub(crate) fn changed(all: &[(u64, u64, usize)], end: usize) -> Option<String> {
    let outside = "changed from outside (`load`, `set`, `tune`, a file)";
    let mut told = match all {
        [] if end == 0 => return None,
        [] => format!("the game was {outside}"),
        [(before, after, _)] if before == after => format!("at tick {before} the game was {outside}"),
        [(before, after, _)] => format!("at tick {before} the game was {outside} and went on at tick {after}"),
        [(first, ..), .., (last, ..)] => {
            format!("the game was {outside} {} times, first at tick {first} and last at tick {last}", all.len())
        }
    };
    let lost = end + all.iter().map(|(.., lost)| lost).sum::<usize>();
    if lost > 0 {
        told = format!("{told}, too often to keep all of it: {} are missing", seconds(lost));
    }
    // Recorded file layers and their registered tables can be replayed.
    Some(format!("{told}. Earlier ticks use current files and tables only where no prior version was retained"))
}

/// What the hands did in some ticks, in one line, with the seconds since the first of them.
fn pressed<'a, G: Game>(hands: impl Iterator<Item = &'a Hands<G>>) -> String {
    // From and to of each time.
    let mut all: BTreeMap<String, Vec<[usize; 2]>> = BTreeMap::new();
    for (i, Hands { controls, commands, .. }) in hands.enumerate() {
        let sent = commands.iter().filter_map(|command| variant(command)).map(|name| format!("sent {name}"));
        for name in names(controls).into_iter().chain(sent) {
            let times = all.entry(name).or_default();
            match times.last_mut() {
                Some(last) if i <= last[1] + NEAR => last[1] = i,
                _ => times.push([i, i]),
            }
        }
    }
    if all.is_empty() {
        return "nothing was pressed".into();
    }
    let at = |tick: usize| format!("{:.1}", tick as f64 * Tick::DT);
    let one = |[from, to]: &[usize; 2]| if to - from < 12 { at(*from) } else { format!("{}-{}", at(*from), at(*to)) };
    // What came first is told first.
    let mut told: Vec<(&String, &Vec<[usize; 2]>)> = all.iter().collect();
    told.sort_by_key(|(_, times)| times[0]);
    let left = told.len().saturating_sub(NAMES);
    let mut parts: Vec<String> = told[..told.len() - left]
        .iter()
        .map(|(name, times)| {
            let more = times.len().saturating_sub(TIMES);
            let first: Vec<String> = times[..times.len() - more].iter().map(one).collect();
            let more = if more > 0 { format!(" and {more} times more") } else { String::new() };
            format!("{name} {}{more}", first.join(", "))
        })
        .collect();
    parts.extend((left > 0).then(|| format!("{left} others")));
    format!("pressed, at which second: {}", parts.join("; "))
}

fn names(controls: &Controls) -> Vec<String> {
    let mut all: Vec<String> = controls
        .fingers()
        .into_iter()
        .filter(|(_, value)| value.abs() > 0.05)
        .map(|(name, value)| {
            let name = controls.meaning(&name);
            if value < 0. { format!("{name} back") } else { name }
        })
        .collect();
    all.extend(controls.turning().then(|| "mouse".into()));
    all
}

impl<G: Game> Host<G> {
    /// From now on the last ticks can be seen again.
    pub fn remember(&mut self) {
        self.history.put(Box::new(Tape::<G>::of_the_last()));
    }

    /// Do something with the history, and with no more ticks than it has.
    fn recall<T>(&mut self, ticks: u64, what: impl FnOnce(&mut Self, &mut Tape<G>, usize) -> Result<T>) -> Result<T> {
        let Some(mut tape) = self.history.take::<Tape<G>>() else {
            return Err(Fault::new("this game does not remember its last ticks")
                .fix("a game that `agentengine run` or `play` has started does"));
        };
        let ticks = usize::try_from(ticks).unwrap_or(usize::MAX).min(tape.len());
        let done = if ticks == 0 {
            Err(Fault::new(format!("nothing has happened yet, the game is at tick {}", self.session.tick.0))
                .fix("`step 60` lets a second pass, and `resume` lets the game run"))
        } else {
            what(self, &mut tape, ticks)
        };
        self.history.put(tape);
        done
    }

    /// Write the last five seconds for a comparison with another build. Never take over a live recording,
    /// even when its owner names the same file.
    #[cfg(not(feature = "packaged"))]
    pub(crate) fn effect_verb(&mut self, args: &Value) -> Result<Value> {
        use std::io::Write;
        use std::path::PathBuf;
        use std::sync::mpsc::{RecvTimeoutError, channel};
        use std::time::{Duration, Instant};

        known(args, "effect", &["file", "ms"])?;
        if self.session.course().is_some() {
            return Err(Fault::new("a recording is running").fix("use `record stop` before exporting the last ticks"));
        }
        let name = args["file"]
            .as_str()
            .ok_or_else(|| Fault::new("`effect` needs a file").fix("name an unused file such as `file=last.replay`"))?;
        let file = PathBuf::from(name);
        let folder = file.parent().filter(|p| !p.as_os_str().is_empty()).map(PathBuf::from);
        let until = Instant::now() + Duration::from_millis(whole(args, "ms", 900_000)?.min(900_000));
        // The caller removes its private folder when the new game fails to start. Even if one
        // step hangs, the live game must be free to resume or quit.
        let check = move || {
            if Instant::now() >= until {
                return Err(Fault::new("the old game needs longer to record its last ticks")
                    .fix("use `restart --effect` next time to wait for the recording"));
            }
            if let Some(folder) = &folder
                && !folder.is_dir()
            {
                return Err(Fault::new("the folder for the last ticks is gone").fix("choose an existing folder"));
            }
            Ok(())
        };
        check()?;
        let record = self.recall(5 * u64::from(Tick::RATE), |host, tape, ticks| {
            tape.record_last(&host.session, ticks, check.clone())
        })?;
        let go_on = check.clone();
        let write = move || {
            let replay = record()?;
            go_on()?;
            let bytes = replay.to_bytes();
            go_on()?;
            let mut mark = file.as_os_str().to_owned();
            mark.push(".edited");
            if std::fs::symlink_metadata(&mark).is_ok() {
                return Err(Fault::new("this file has an edit mark")
                    .at(mark.to_string_lossy(), 0)
                    .fix("name an unused file"));
            }
            let fault = |e: std::io::Error| {
                Fault::from(e).at(file.to_string_lossy(), 0).fix("name an unused file in a writable folder")
            };
            let mut output = std::fs::File::create_new(&file).map_err(fault)?;
            output.write_all(&bytes).map_err(fault)?;
            Ok(json!({"file": file, "from": replay.from.0, "until": replay.until.0}))
        };
        let (send, receive) = channel();
        std::thread::Builder::new().stack_size(agentengine_core::jobs::STACK).spawn(move || {
            let _ = send.send(crate::crash::guard(write).and_then(|answer| answer));
        })?;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match receive.recv_timeout(left.min(Duration::from_millis(5))) {
                Ok(done) => return done,
                Err(RecvTimeoutError::Timeout) => check()?,
                Err(RecvTimeoutError::Disconnected) => return Err(Fault::new("recording the last ticks failed")),
            }
        }
    }

    /// A strip of the last ticks. `wish` is asked for in the game as it was before them. Returns also what the player
    /// did meanwhile.
    pub fn film_last(
        &mut self,
        ticks: u64,
        wish: &mut dyn FnMut(&mut Self) -> Result<Filming>,
    ) -> Result<(Strip, String)> {
        if self.film.is_some() {
            return Err(Fault::new("another film is being taken").fix("wait until it has ended"));
        }
        self.recall(ticks, |host, tape, there| {
            let played = host.replay_last(
                tape,
                there,
                &mut |host| {
                    let wish = Filming { ticks: there as u64, ..wish(host)? };
                    host.begin_film(wish)
                },
                &mut |host, moment| {
                    if moment.left < there
                        && let Some(mut film) = host.film.take::<Film<G>>()
                    {
                        film.after(host);
                        host.film.put(film);
                    }
                    Ok(true)
                },
            );
            let astray = played.inspect_err(|_| host.film.clear())?;
            if let Some(name) = host.film.get::<Film<G>>().and_then(|film| film.lacks()) {
                host.film.clear();
                // It says which names there are.
                host.entity(&name)?;
                return Err(Fault::new(format!("`{name}` was not there in the last {}", seconds(there))));
            }
            let mut strip = host.filmed()?;
            let mut notes = Vec::from([std::mem::take(&mut strip.note)]);
            if (there as u64) < ticks {
                notes.push(format!("only the last {} are remembered", seconds(there)));
            }
            notes.extend(changed(&tape.changes(there), tape.lost()));
            if let Some(tick) = astray {
                notes.push(format!(
                    "after tick {tick} it does not go exactly as it went: a table, a model or a sheet has changed since"
                ));
            }
            if let Some(fault) = &host.session.broken {
                notes.push(format!("then the game stopped: {}", fault.cause));
            }
            notes.retain(|note| !note.is_empty());
            strip.note = notes.join("; ");
            Ok((strip, pressed::<G>(tape.hands().skip(tape.len() - there))))
        })
    }

    /// Bring the game back to where it was so many ticks ago. Returns the new tick.
    pub fn back(&mut self, ticks: u64) -> Result<Tick> {
        self.recall(ticks, |host, tape, there| {
            if (there as u64) < ticks {
                return Err(Fault::new(format!("only the last {} are remembered", seconds(there)))
                    .fix("go back less far; `restart` begins anew"));
            }
            let mut found = None;
            let astray = host.replay_last(
                tape,
                there,
                &mut |host| {
                    found = Some(host.session.copy()?);
                    Ok(())
                },
                // Up to where the way can be compared with the one that it went.
                &mut |_, moment| Ok(!moment.ends || moment.left >= there),
            )?;
            if let Some(tick) = astray {
                return Err(Fault::new(format!(
                    "after tick {tick} the game does not go as it went, because a table, a model or a sheet has \
                     changed since"
                ))
                .fix("go back less far, or `load` a state"));
            }
            let found = found.ok_or_else(|| Fault::new("this moment is gone"))?;
            host.session.go_to(found)?;
            tape.cut(there, &host.session);
            Ok(host.session.tick)
        })
    }

    pub(crate) fn back_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "back", &["ticks"])?;
        let ticks = whole(args, "ticks", 0)?;
        if ticks == 0 {
            return Err(Fault::new("`back` needs to know how far").fix("such as `back 5s`"));
        }
        self.back(ticks).map(|tick| json!({"tick": tick.0}))
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, not(feature = "packaged")))]
mod recordings {
    use super::*;
    use crate::prelude::*;
    use crate::session::Session;
    use agentengine_sim::Replay;

    #[derive(Clone, Reflect)]
    struct Counter {
        count: u32,
    }
    impl Game for Counter {
        const NAME: &str = "counter";
        type Command = u32;

        fn settings(settings: &mut Settings) {
            settings.bindings.action("add", ["space"]);
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self { count: 0 })
        }
        fn controls(&self, keys: &Controls, commands: &mut Vec<u32>) {
            commands.extend(keys.held("add").then_some(2));
        }
        fn step(&mut self, step: &mut Step<u32>) {
            self.count += 1 + step.commands.iter().sum::<u32>();
        }
    }

    #[test]
    fn last_five_seconds_cross_a_copy_without_touching_the_players_recording() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("last.replay");
        let mut host = Host::new(Session::<Counter>::new(1, None, folder.path().into()).unwrap());
        host.remember();
        host.session.record().unwrap();
        let mut hashes = Vec::new();
        for tick in 1..=730 {
            match tick {
                566 => drop(host.key("space", true, None).unwrap()),
                627 => drop(host.key("space", false, None).unwrap()),
                708 => host.session.send(7),
                _ => {}
            }
            host.step();
            hashes.push((host.session.tick, host.session.hash()));
        }
        let args = json!({"file": file});
        assert!(host.effect_verb(&args).unwrap_err().cause.contains("recording is running"));
        assert!(!file.exists());
        let record = host.recall(300, |host, tape, ticks| tape.record_last(&host.session, ticks, || Ok(()))).unwrap();
        let replay = record().unwrap();
        let live = host.session.finish().unwrap();
        assert_eq!((live.from.0, live.until.0), (0, 730));
        assert_eq!(live.commands, replay.commands);
        let answer = host.effect_verb(&args).unwrap();
        assert_eq!((answer["from"].as_u64(), answer["until"].as_u64()), (Some(430), Some(730)));
        let read = || std::fs::read(&file).unwrap();
        let bytes = read();
        let replay = Replay::from_bytes(&bytes).unwrap();
        assert_eq!(replay.hashes, hashes[429..]);
        assert!(crate::recording::play::<Counter>(&replay).0.unwrap().is_none());
        assert_eq!(live.commands, replay.commands);
        assert_eq!((host.session.tick, host.session.hash()), hashes[729]);
        assert!(host.effect_verb(&args).is_err());
        assert_eq!(read(), bytes);
        host.session.state.game.count += 1;
        assert!(host.effect_verb(&args).unwrap_err().cause.contains("recorded state"));
        assert!(host.effect_verb(&json!({"file": file, "ms": 0})).unwrap_err().fix.contains("--effect"));
    }
}
