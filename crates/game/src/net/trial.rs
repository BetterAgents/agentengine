//! A single invocation drives a whole room. Only a development executable accepts these commands.
use super::{Conditions, Multiplayer, NetPlay, Network, PeerId, Plan};
use crate::Play;
use agentengine_core::{Fault, Result};
use agentengine_remote::{SimSide, Until};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};

mod report;
mod tape;
#[cfg(test)]
mod tests;
mod voice;

pub(super) fn program<G: Multiplayer>() -> bool {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("--net-test") {
        return false;
    }
    let run = || -> Result<Value> {
        crate::versions::choose()?;
        use std::io::Read;
        let mut text = String::new();
        let size = std::io::stdin().lock().take(256 * 1024 + 1).read_to_string(&mut text)?;
        if size > 256 * 1024 {
            return Err(invalid("test exceeds 256 KiB"));
        }
        let folder = crate::Args::parse(args)?.folder();
        trial::<G>(&folder, &text)
    };
    match run() {
        Ok(answer) => println!("{answer}"),
        Err(fault) => {
            println!("{}", json!({"fault":fault.to_string()}));
            std::process::exit(1);
        }
    }
    true
}

fn invalid(why: impl std::fmt::Display) -> Fault {
    Fault::new(format!("cannot read the multiplayer test ({why})"))
        .fix("see agentengine help net and use the CLI and game from the same engine")
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Task {
    Describe,
    Test(Test),
    Replay(PathBuf),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    setup: Setup,
    steps: Vec<Value>,
    trace: Option<Output>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    peer: PeerId,
    file: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Setup {
    players: usize,
    seed: u64,
    scene: Option<String>,
    link: Link,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    up: u32,
    down: u32,
    jitter: u32,
    loss: f32,
    duplicate: f32,
}
impl Link {
    fn network(self) -> Network {
        let line =
            |delay_ms| Conditions { delay_ms, jitter_ms: self.jitter, loss: self.loss, duplicate: self.duplicate };
        Network { to_host: line(self.up), to_guest: line(self.down), lead: None }
    }
}

/// The only instructions allowed in a replay. Everything else, especially file output, stays here.
#[derive(Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Control {
    Hold { peer: PeerId, key: String },
    Release { peer: PeerId, key: String },
    Press { peer: PeerId, key: String },
    Axis { peer: PeerId, key: String, value: f64 },
    Predict { peer: PeerId, enabled: bool },
    Speak { peer: PeerId, enabled: bool },
    Link { peer: PeerId, link: Link },
    Join { link: Option<Link> },
    Leave { peer: PeerId },
}

impl Control {
    fn apply<G: Multiplayer>(&self, room: &mut NetPlay<G>, default: &Link) -> Result<Option<PeerId>> {
        match self {
            Self::Hold { peer, key } => room.hold(*peer, key)?,
            Self::Release { peer, key } => room.release(*peer, key)?,
            Self::Press { peer, key } => room.press(*peer, key)?,
            Self::Axis { peer, key, value } => room.axis(*peer, key, *value)?,
            Self::Predict { peer, enabled } => room.predict(*peer, *enabled)?,
            Self::Speak { peer, enabled } => return voice::speak(room, *peer, *enabled).map(|()| None),
            Self::Link { peer, link } => {
                let n = link.network();
                room.link(*peer, n.to_host, n.to_guest)?
            }
            Self::Join { link } => return room.join(link.unwrap_or(*default).network()).map(Some),
            Self::Leave { peer } => room.leave(*peer)?,
        };
        Ok(None)
    }
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Inspect {
    Step { count: u64 },
    Back { count: u64 },
    Check,
    State { peer: PeerId, path: Option<String> },
    Shot { peer: PeerId, file: PathBuf },
    Record { file: PathBuf },
    Stats { peer: Option<PeerId> },
    Hears { peer: PeerId, speaker: PeerId, not: bool, max: u64 },
    Expect { peer: PeerId, path: String, compare: String, value: String, max: u64 },
}

pub(super) fn trial<G: Multiplayer>(folder: &Path, text: &str) -> Result<Value> {
    let test = match serde_json::from_str(text).map_err(invalid)? {
        Task::Test(test) => test,
        Task::Replay(file) => return tape::replay::<G>(folder, &file),
        Task::Describe => {
            let plan = Plan::<G>::of()?.describe();
            return Ok(json!({"text":plan.lines().collect::<Vec<_>>(),"plan":plan}));
        }
    };
    if test.steps.is_empty() || test.steps.len() > 4096 {
        return Err(invalid("use between 1 and 4096 steps"));
    }
    let trace = test.trace.as_ref().map(|t| t.peer);
    let mut run = Run::<G>::new(folder, &test.setup, trace)?;
    let mut out = report::Report::default();
    let result = test.steps.into_iter().enumerate().try_for_each(|(i, step)| {
        run.action(step, &mut out).map_err(|f| Fault {
            cause: format!("room step {} at tick {} failed. {}", i + 1, run.room.tick().0, f.cause),
            ..f
        })
    });
    if let Some(target) = test.trace {
        let file = &target.file;
        let saved = tape::write(&run, target.peer, file);
        if let Err(fault) = result {
            let help = match saved {
                Ok(()) => format!("inspect the guest history with agentengine net replay \"{}\"", file.display()),
                Err(e) => format!("could not save the trace. {e}"),
            };
            return Err(Fault { fix: format!("{} {help}", fault.fix), ..fault });
        }
        saved?;
        out.add(format!("wrote guest {} trace {}", target.peer, file.display()), json!({"trace":file}))?;
    } else {
        result?;
    }
    out.finish(&run.room)
}

const TICKS: u64 = 60 * 60 * 10;

struct Run<'a, G: Multiplayer> {
    folder: &'a Path,
    setup: &'a Setup,
    traced: Option<PeerId>,
    room: NetPlay<G>,
    moves: Vec<(u64, Control)>,
    spent: u64,
    failed: bool,
}

impl<'a, G: Multiplayer> Run<'a, G> {
    fn new(folder: &'a Path, setup: &'a Setup, traced: Option<PeerId>) -> Result<Self> {
        let host = Play::in_folder(folder, setup.seed, setup.scene.as_deref())?;
        let mut room = NetPlay::from_play(host, setup.players, setup.link.network())?;
        if let Some(peer) = traced {
            room.trace(peer)?;
        }
        Ok(Self { folder, setup, traced, room, moves: Vec::new(), spent: 0, failed: false })
    }
    fn advance(&mut self, count: u64) -> Result {
        if count > TICKS - self.spent {
            return Err(Fault::new("this network test needs more than 36,000 ticks, including rewinds")
                .fix("split the test, or run a longer test directly with NetPlay"));
        }
        self.spent += count;
        if let Err(e) = self.room.step(count) {
            self.failed = true;
            return Err(e);
        }
        Ok(())
    }
    fn rewind(&mut self, count: u64) -> Result {
        if count == 0 {
            return Ok(());
        }
        let end =
            self.room.tick().0.checked_sub(count).ok_or_else(|| {
                Fault::new("cannot rewind before the start of the room").fix("use back with fewer ticks")
            })?;
        let mut fresh = Self::new(self.folder, self.setup, self.traced)?;
        fresh.spent = self.spent;
        for (at, control) in std::mem::take(&mut self.moves).into_iter().take_while(|(at, _)| *at < end) {
            fresh.advance(at - fresh.room.tick().0)?;
            control.apply(&mut fresh.room, &fresh.setup.link)?;
            fresh.moves.push((at, control));
        }
        fresh.advance(end - fresh.room.tick().0)?;
        *self = fresh;
        Ok(())
    }
    fn action(&mut self, value: Value, out: &mut report::Report) -> Result {
        if let Ok(control) = serde_json::from_value::<Control>(value.clone()) {
            if let Some(id) = control.apply(&mut self.room, &self.setup.link)? {
                out.add(format!("peer {id} joined"), json!({"joined":id}))?;
            }
            self.moves.push((self.room.tick().0, control));
            return Ok(());
        }
        let tick = self.room.tick().0;
        match serde_json::from_value(value).map_err(invalid)? {
            Inspect::Step { count } => self.advance(count)?,
            Inspect::Back { count } => self.rewind(count)?,
            Inspect::Check => {
                self.room.check()?;
                out.add(
                    format!("verified the host replay and delivered views through tick {tick}"),
                    json!({"checked":tick}),
                )?;
            }
            Inspect::State { peer, path } => {
                let selected = self.room.peer(peer)?;
                let value = match path.as_deref() {
                    Some(path) => {
                        let mut parts = selected.host.state(path)?;
                        if parts.len() == 1 { parts.remove(0).1 } else { Value::Object(parts.into_iter().collect()) }
                    }
                    None => selected.game().to_value(),
                };
                out.add(
                    format!("peer {peer} at tick {tick}  {}  {value}", path.as_deref().unwrap_or("state")),
                    json!({"peer":peer,"tick":tick,"path":path,"state":value}),
                )?;
            }
            Inspect::Shot { peer, file } => {
                let file = fresh(&file, "png")?;
                let host = &mut self.room.player(peer)?.host;
                let shot = crate::picture::Shot::new(host.size);
                let picture = host.take(&shot)?;
                crate::picture::encode(&picture, std::fs::File::create_new(file)?)?;
                out.add(
                    format!("peer {peer} at tick {tick}  {}", file.display()),
                    json!({"peer":peer,"tick":tick,"shot":file}),
                )?;
            }
            Inspect::Record { file } => {
                let file = fresh(&file, "replay")?;
                let recording = self
                    .room
                    .peer(super::HOST)?
                    .host
                    .session
                    .recorded()
                    .filter(|r| r.until > r.from)
                    .ok_or_else(|| Fault::new("the room has no ticks to record").fix("step before recording"))?;
                std::fs::File::create_new(file)?.write_all(&recording.to_bytes())?;
                out.add(format!("wrote host recording {}", file.display()), json!({"record":file}))?;
            }
            Inspect::Stats { peer } => out.stats(&self.room, peer)?,
            Inspect::Hears { peer, speaker, not, max } => {
                // A player who is not there does not come by waiting.
                self.room.peer(peer)?;
                self.room.peer(speaker)?;
                for n in 0..=max {
                    match voice::hears(&self.room, peer, speaker, not)? {
                        Ok((line, data)) => {
                            out.add(line, data)?;
                            break;
                        }
                        Err(fault) if n == max => return Err(fault),
                        Err(_) => self.advance(1)?,
                    }
                }
            }
            Inspect::Expect { peer, path, compare, value, max } => {
                let condition =
                    Until::read(&json!({"path":path,"compare":compare,"value":value}), &self.room.peer(peer)?.host)?;
                for n in 0..=max {
                    let selected = self.room.peer(peer)?;
                    if let Some((matched, got)) = condition.found(&selected.host)? {
                        let at = self.room.tick().0;
                        out.add(
                            format!("peer {peer} at tick {at}  {matched} {compare} {value}"),
                            json!({"peer":peer,"tick":at,"matched":matched,"value":got}),
                        )?;
                        break;
                    }
                    if n == max {
                        let actual = selected.value(&path).map_or_else(|_| "no match".into(), |v| v.to_string());
                        return Err(Fault::new(format!("peer {peer} expected {path} {compare} {value}, got {actual}"))
                            .fix(format!("inspect peer {peer} state {path} and net stats")));
                    }
                    self.advance(1)?;
                }
            }
        }
        Ok(())
    }
}

fn fresh<'a>(file: &'a Path, extension: &str) -> Result<&'a Path> {
    if !file.extension().is_some_and(|e| e == extension) || file.try_exists()? {
        return Err(
            Fault::new(format!("cannot write {}", file.display())).fix(format!("choose a new .{extension} file"))
        );
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(file)
}
