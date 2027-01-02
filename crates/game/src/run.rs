//! From `main` to the end: arguments, the loops with and without a window, and what is left behind.
use crate::again::Again;
use crate::args::{Args, HELP};
use crate::base::Base;
#[cfg(not(feature = "packaged"))]
use crate::blame;
use crate::crash::{self, UNFINISHED, guard};
use crate::files::{Files, Made};
use crate::frame_log::{FrameLog, Picture};
use crate::game::{Game, Mouse, Settings};
use crate::host::Host;
use crate::picture::{Pixels, Shot, steer::Steering};
use crate::player::{self, Player};
use crate::proof::Proof;
use crate::recording::{again, missing_mods, play, recorded_reason, same_scenes, was_won};
use crate::report::Reports;
use crate::rumble::Shaker;
use crate::saves::{Saves, shared};
use crate::session::Session;
use crate::sound::{Cue, Speaker};
use crate::unfinished::{self, Answer, Kept, Offer, Place};
use agentengine_core::{Fault, Result};
use agentengine_gpu::Gpu;
use agentengine_platform::{App, Beat, Clipboard, Desktop, GameFolders, Input, MouseMode, Window, WindowAttributes};
use agentengine_reflect::{Reflect, Shapes, Value, json};
use agentengine_sim::{Clock, Replay};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(all(target_os = "linux", feature = "packaged"))]
mod linux;

/// The whole program of a game. `--help` lists the arguments, see also [`Args`].
///
/// It returns when the game ends well. A failure is printed and ends the program with the code 1, a wrong
/// argument with 2.
pub fn run<G: Game>() {
    program::<G>(None, Vec::new(), || (), window);
}

/// The same for a game whose files, such as `assets`, are in `folder` and not beside its `Cargo.toml`. A program that
/// holds several games gives each its own.
///
/// `prepare` runs each time before the files are read: at the start, several times a second while the game runs, and
/// for `reload`. It can bring `folder` up to date with the files that it is made of, and has to be quick when there is
/// nothing to do.
pub fn run_in<G: Game>(folder: impl Into<PathBuf>, prepare: fn()) {
    program::<G>(Some(folder.into()), Vec::new(), prepare, window);
}

/// The same for files that are made only of those in the folders `from`. While the game runs, `prepare` only runs after
/// something has changed there and every few seconds, so it can take a little longer. It always runs at the start, for
/// `restart` and for `reload`. It must not write into these folders.
pub fn run_from<G: Game>(folder: impl Into<PathBuf>, from: Vec<PathBuf>, prepare: fn()) {
    program::<G>(Some(folder.into()), from, prepare, window);
}

pub(crate) fn program<G: Game>(
    files: Option<PathBuf>,
    from: Vec<PathBuf>,
    prepare: fn(),
    show: impl FnOnce(Host<G>, &Args) -> Result<bool>,
) {
    let args = match Args::parse(std::env::args().skip(1)) {
        Ok(args) => Args { files, ..args },
        Err(fault) => {
            eprintln!("{fault}");
            std::process::exit(2);
        }
    };
    if args.help {
        println!("{}\n\n{HELP}\n{}", G::NAME, keys::<G>(&args.folder()));
        return;
    }
    // Everything is gone before the program ends, such as the file of the socket.
    let begin = || start::<G>(&args, &from, prepare, show);
    // An author sees a panic and where it was. A player has only what stays of it.
    let done = if cfg!(feature = "packaged") { guard(begin).flatten().map_err(crash::last) } else { begin() };
    match done {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(fault) => {
            eprintln!("{fault}");
            #[cfg(all(feature = "packaged", any(windows, target_os = "macos")))]
            if args.mods.is_none() {
                agentengine_platform::error_dialog(G::NAME, &unfinished::for_player(&fault));
            }
            std::process::exit(1);
        }
    }
}

fn keys<G: Game>(folder: &Path) -> String {
    let bindings = crate::game::Settings::of::<G>().bindings;
    let all = bindings.actions().iter().chain(bindings.axes());
    let lines: Vec<String> = all.map(|(name, sources)| format!("  {name:<14} {}", sources.join(", "))).collect();
    let shapes = &mut Shapes::default();
    let commands = crate::describe::examples(&G::Command::describe(shapes), shapes);
    let mut out = String::new();
    if !lines.is_empty() {
        out += &format!("\nkeys:\n{}\n", lines.join("\n"));
    }
    if !commands.is_empty() {
        out += &format!("\ncommands:\n  {}\n", commands.iter().map(Value::to_string).collect::<Vec<_>>().join("\n  "));
    }
    let scenes = Base::open::<G>(folder).map_or_else(|_| G::scenes(), |base| base.names());
    if !scenes.is_empty() {
        out += &format!("\nscenes: {}\n", scenes.join(", "));
    }
    out
}

/// `false` is a failure that was already told.
fn start<G: Game>(
    args: &Args,
    from: &[PathBuf],
    prepare: fn(),
    show: impl FnOnce(Host<G>, &Args) -> Result<bool>,
) -> Result<bool> {
    // Before anything that could have several.
    #[cfg(not(feature = "packaged"))]
    crate::versions::choose()?;
    let made = if from.is_empty() {
        prepare();
        None
    } else {
        let made = Arc::new(Made::new(from, &args.folder(), prepare));
        // It ends with the program: to stop watching just before that can take a second.
        std::mem::forget(made.clone());
        Some(made)
    };
    #[cfg(not(feature = "packaged"))]
    if args.cook_far {
        let base = Base::open::<G>(&args.folder())?;
        println!("{}", crate::distant::cook(&base, None)?);
        return Ok(true);
    }
    #[cfg(not(feature = "packaged"))]
    if let Some(name) = &args.cook_motions {
        println!("{}", crate::cook_motions(&args.folder(), name)?);
        return Ok(true);
    }
    #[cfg(all(feature = "voice", not(feature = "packaged")))]
    if let Some(options) = &args.voice {
        println!("{}", crate::net::voice::trial::run(options)?);
        return Ok(true);
    }
    #[cfg(all(not(feature = "voice"), not(feature = "packaged")))]
    if args.voice.is_some() {
        return Err(
            Fault::new("this game has no voice").fix("add \"voice\" to the features of agentengine-game in Cargo.toml")
        );
    }
    #[cfg(feature = "mods")]
    if let Some(asked) = &args.mods {
        // Of the installed game it is the folder of the player, and of this one that of a window of `cargo run`.
        let home = || match cfg!(feature = "packaged") {
            true => GameFolders { name: G::NAME, old: None }.place(),
            false => Ok(Some(args.folder().join(".x/saves"))),
        };
        println!("{}", crate::mods::told::<G>(asked, &args.folder(), home)?);
        return Ok(true);
    }
    #[cfg(not(feature = "mods"))]
    if args.mods.is_some() {
        let fix = if cfg!(feature = "packaged") {
            "only whoever makes the game can allow them"
        } else {
            "add \"mods\" to the features of agentengine-game in Cargo.toml, and allow them as docs/Mods.md says"
        };
        return Err(Fault::new("this game takes no mods").fix(fix));
    }
    #[cfg(not(feature = "packaged"))]
    if let Some(out) = &args.export {
        println!("{}", crate::export::export::<G>(&args.folder(), &std::path::absolute(out)?)?);
        return Ok(true);
    }
    #[cfg(not(feature = "packaged"))]
    if let Some(options) = &args.playtest {
        let answer = crate::playtest::program::<G>(&args.folder(), options, !args.no_gpu);
        println!("{answer}");
        return Ok(answer["fault"].is_null());
    }
    let replay = args.replay.as_deref().map(read_replay).transpose()?;
    if let Some(replay) = &replay
        && (args.again.is_some() || !args.hold && !args.window)
    {
        return fast_replay::<G>(replay, args);
    }
    let root = args.root.as_ref().map(std::path::absolute).transpose()?;
    // Players have their own folder, and nobody else may write into it.
    let profile =
        if cfg!(feature = "packaged") { Some(GameFolders { name: G::NAME, old: None }.open_game()?) } else { None };
    let reports = profile.as_ref().map(|profile| Reports::new(G::NAME, &args.folder(), profile.path()));
    crash::report_for(reports.clone());
    // Who plays is known before the first state, which may depend on it.
    let player = match (&args.player, &profile) {
        (Some(file), _) => Player::open(std::path::absolute(file)?),
        (None, Some(profile)) => Player::open(profile.path().join(player::FILE)),
        (None, None) if args.headless => Player::default(),
        (None, None) => Player::open(root.clone().unwrap_or_else(|| args.folder()).join(".x/saves").join(player::FILE)),
    };
    let begin = || {
        #[cfg(all(feature = "mods", not(feature = "packaged")))]
        if let Some(choices) = one_run(args) {
            return Session::<G>::selected(args.seed, args.scene.as_deref(), args.folder(), player, &choices);
        }
        Session::<G>::begin(args.seed, args.scene.as_deref(), args.folder(), player)
    };
    let mut session =
        guard(begin).map_err(|fault| Fault { cause: format!("{} in `Game::new`", fault.cause), ..fault })??;
    (session.files.prepare, session.files.made) = (prepare, made);
    #[cfg(not(feature = "packaged"))]
    if let Some(at) = args.echo_at {
        println!("{}", crate::sound::echo::measure(&mut session, at, args.bake.as_deref(), args.ticks)?);
        return Ok(true);
    }
    #[cfg(feature = "mods")]
    session.tell_unused_mods();
    session.talk();
    if let Some(root) = root {
        session.write_to(root);
    }
    if let Some(profile) = &profile {
        session.saves = shared(Saves::folder(profile.path().to_owned()));
        session.reports = reports;
    }
    if let Some(file) = &args.state {
        let bytes = std::fs::read(file).map_err(|e| Fault::from(e).at(file.display().to_string(), 0))?;
        session.load(&bytes)?;
    }
    if let Some(replay) = replay {
        session.play(replay)?;
    }
    let mut host = Host::new(session);
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    if std::env::var_os(agentengine_remote::NOTE).is_some() {
        host.session.leave_no_trace();
    }
    if args.no_gpu {
        host.without_card();
    }
    if cfg!(all(feature = "remote", not(feature = "packaged"))) && args.ticks.is_none() {
        host.remember();
    }
    match (args.headless, args.ticks) {
        (true, Some(ticks)) => Ok(sprint(host, ticks)),
        (true, None) => headless(host, args),
        _ => show(host, args),
    }
}

fn read_replay(file: &Path) -> Result<Replay> {
    let named = |fault: Fault| fault.at(file.display().to_string(), 0);
    let bytes = std::fs::read(file).map_err(|e| named(e.into()))?;
    Replay::from_bytes(&bytes).map_err(named)
}

/// Two runs of a recording are the same, but not the one that was recorded. Both are of one program, so something that
/// only changes from one start to the next would stay hidden.
#[cfg(not(feature = "packaged"))]
const SINCE: &str = "two runs are the same here, so the game, its files or the engine has changed since the recording, or \
                     it was made on another computer. Only what is different at each start of the program would not show, \
                     such as the environment";

/// The mods of `--with-mods`.
#[cfg(all(feature = "mods", not(feature = "packaged")))]
fn one_run(args: &Args) -> Option<crate::mods::Selection> {
    let active: Vec<_> = args.with_mods.iter().map(crate::mods::Choice::with_code).collect();
    (!active.is_empty()).then_some(crate::mods::Selection { active })
}

/// Only an explicit profile or `--with-mods` can opt a recording into installed layers.
fn replay_base<G: Game>(args: &Args) -> Result<Base> {
    let folder = args.folder();
    #[cfg(all(feature = "mods", not(feature = "packaged")))]
    if let Some(choices) = one_run(args) {
        let _stock = agentengine_core::table::Scope::enter(None);
        let home = args.player.as_ref().map(std::path::absolute).transpose()?;
        let home = home.as_deref().and_then(Path::parent);
        let files = Session::<G>::selected_files(&folder, home, &choices, &Settings::of::<G>());
        return files.map(|(base, _, _)| base);
    }
    #[cfg(feature = "mods")]
    if let Some(profile) = &args.player {
        let _stock = agentengine_core::table::Scope::enter(None);
        let settings = Settings::of::<G>();
        if settings.mods.any()
            && let Some(home) = std::path::absolute(profile)?.parent()
        {
            let choices = crate::mods::Selection::load(home, G::NAME)?;
            if !choices.active.is_empty() {
                return Session::<G>::selected_files(&folder, Some(home), &choices, &settings).map(|(base, _, _)| base);
            }
        }
    }
    let base = Base::open::<G>(&folder)?;
    Files::new(&folder, &Settings::of::<G>().tables).read(true);
    Ok(base)
}

/// Play a recording as fast as possible and compare. One line of JSON tells the result.
pub(crate) fn fast_replay<G: Game>(replay: &Replay, args: &Args) -> Result<bool> {
    let loaded = replay_base::<G>(args);
    #[cfg(feature = "mods")]
    let _selected =
        loaded.as_ref().ok().filter(|base| base.layers.is_some()).map(|base| (base.for_replay(), base.tables()));
    if let Some(out) = &args.again {
        let answer = loaded.and_then(|base| {
            let missing = missing_mods(replay, &base);
            let mut answer = again::<G>(replay, base, out)?;
            if !missing.is_empty() {
                answer["without_mods"] = json!(missing);
            }
            Ok(answer)
        });
        println!("{}", answer.as_ref().map_or_else(|fault| json!({"fault": fault.to_string()}), Value::clone));
        return Ok(answer.is_ok());
    }
    let base = loaded?;
    let began = Instant::now();
    let (played, course) = play::<G>(replay);
    let seconds = began.elapsed().as_secs_f64();
    let ticks = replay.until.0 - replay.from.0;
    let mut out = json!({"game": G::NAME, "ticks": ticks, "from": replay.from.0, "until": replay.until.0});
    let missing = missing_mods(replay, &base);
    if !missing.is_empty() {
        out["without_mods"] = json!(missing);
    }
    let mut ok = match played {
        Err(fault) => {
            out["fault"] = fault.to_string().into();
            false
        }
        Ok(difference) => match difference {
            None => true,
            // It was left by a panic, which did not come back.
            Some(difference) if difference.expected == UNFINISHED => {
                out["note"] = "the last tick had panicked and does not any more".into();
                true
            }
            Some(difference) => {
                out["same_until"] = json!(difference.agreed.map(|tick| tick.0));
                out["differs_at"] = json!(difference.tick.0);
                let as_then = same_scenes(replay, &base);
                out["fix"] = if as_then {
                    "the game has changed since the recording, or its step uses something that is not in its state"
                } else {
                    "the scene files have changed since the recording"
                }
                .into();
                // Which of the two it is. If that cannot be found out, both stand there.
                #[cfg(not(feature = "packaged"))]
                match blame::twice::<G>(replay, difference.tick) {
                    Ok(Some(blame)) => {
                        out["same_twice"] = false.into();
                        out["parts"] = blame.to_string().into();
                        out["fix"] = blame.fix(blame::HIDDEN).into();
                    }
                    Ok(None) => {
                        out["same_twice"] = true.into();
                        if as_then {
                            out["fix"] = SINCE.into();
                        }
                    }
                    Err(_) => {}
                }
                false
            }
        },
    };
    if !ok && let Some(own) = recorded_reason(replay, &base) {
        out["fix"] = format!("{}: {}", own.cause, own.fix).into();
    }
    course.tell(&mut out);
    if was_won(replay) {
        out["was_won"] = true.into();
        ok &= course.is_won();
    }
    out["ok"] = ok.into();
    out["seconds"] = json!(seconds);
    println!("{out}");
    Ok(ok)
}

/// Some ticks as fast as possible, without a window or a socket.
fn sprint<G: Game>(mut host: Host<G>, ticks: u64) -> bool {
    let began = Instant::now();
    let first = host.session.tick.0;
    while host.session.tick.0 - first < ticks && host.session.broken.is_none() && !host.session.quit {
        host.session.step();
        host.session.forget_told();
    }
    let (seconds, done) = (began.elapsed().as_secs_f64(), host.session.tick.0 - first);
    let mut out = json!({
        "game": G::NAME,
        "seed": host.session.seed,
        "tick": host.session.tick.0,
        "hash": format!("{:016x}", host.session.hash()),
        "seconds": seconds,
        "ticks_per_second": (done as f64 / seconds.max(1e-9)).round(),
    });
    let ok = host.session.broken.is_none();
    if let Some(fault) = &host.session.broken {
        out["fault"] = fault.to_string().into();
    }
    out["ok"] = ok.into();
    println!("{out}");
    ok
}

#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod socket {
    use super::*;
    use agentengine_remote::{Flow, Options, RenderPort, Server, SimPort};

    /// A headless game that nobody has asked anything for so long was forgotten.
    const FORGOTTEN: Duration = Duration::from_secs(2 * 60 * 60);

    /// The socket, for as long as this lives.
    pub struct Socket {
        sim: SimPort,
        render: RenderPort,
        server: Server,
    }

    impl Socket {
        pub fn open<G: Game>(host: &Host<G>, hold: bool) -> Result<Self> {
            // Tells a client whether the program is older than the code.
            let built = std::env::current_exe().and_then(|exe| exe.metadata()?.modified());
            let built = built.ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            let build = built.map_or_else(String::new, |time| time.as_secs().to_string());
            let options = Options { root: host.session.root.clone(), build, held: hold };
            let (server, sim, render) = Server::start(options, G::NAME)?;
            Ok(Self { sim, render, server })
        }
        /// Answer everybody. `true` if the world has to stand still.
        pub fn serve<G: Game>(&mut self, host: &mut Host<G>) -> bool {
            let flow = self.sim.serve(host);
            self.render.serve(host);
            flow == Flow::Hold
        }
        pub fn hold(&mut self, held: bool) {
            if held { self.sim.hold() } else { self.sim.release() }
        }
        pub fn is_held(&self) -> bool {
            self.sim.is_held()
        }
    }

    /// Play until somebody ends it, or until nobody has asked for anything and nobody was connected for as long as
    /// `forgotten`.
    fn alone<G: Game>(host: &mut Host<G>, speed: f64, forgotten: Option<Duration>) -> Result<()> {
        let mut socket = Socket::open(host, true)?;
        let mut clock = Clock::default();
        let mut last = Instant::now();
        while !host.session.quit {
            let held = socket.serve(host);
            host.session.forget_told();
            host.menu.sounds.clear();
            if held {
                (clock, last) = (Clock::default(), Instant::now());
                if forgotten.is_some_and(|limit| socket.server.idle() > limit) {
                    eprintln!("the game ends: nobody has asked for anything for {} s", socket.server.idle().as_secs());
                    break;
                }
                continue;
            }
            let now = Instant::now();
            let speed = speed * pace(&host.session);
            for _ in 0..clock.advance((now - last).mul_f64(speed)).steps {
                host.step();
            }
            last = now;
            // Short, so that nobody waits long for an answer.
            std::thread::sleep(clock.wait().div_f64(speed).min(Duration::from_millis(2)));
        }
        Ok(())
    }

    pub fn headless<G: Game>(mut host: Host<G>, args: &Args) -> Result<bool> {
        host.warm_as(|name| std::env::var_os(name));
        // The tool that has started the game says itself when it ends.
        let kept = std::env::var_os(agentengine_remote::KEEP).is_some();
        alone(&mut host, args.speed, (!kept).then_some(FORGOTTEN))?;
        // A panic was told to whoever has asked for the tick.
        Ok(true)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::prelude::*;
        use agentengine_remote::entries;

        const LIMIT: Duration = Duration::from_millis(400);

        #[derive(Clone, Reflect)]
        struct Quiet;
        impl Game for Quiet {
            const NAME: &str = "quiet";
            type Command = ();
            fn new(_: &mut Start) -> agentengine_core::Result<Self> {
                Ok(Self)
            }
            fn step(&mut self, _: &mut Step<()>) {}
        }

        /// Play the game alone while somebody else may talk to it. How long it took, and whether it was told to end.
        fn play(forgotten: Option<Duration>, client: impl FnOnce(&Path) + Send) -> (Duration, bool) {
            let folder = tempfile::tempdir().unwrap();
            let mut host = Host::new(Session::<Quiet>::new(1, None, folder.path().into()).unwrap());
            let began = Instant::now();
            let time = std::thread::scope(|scope| {
                scope.spawn(|| client(folder.path()));
                alone(&mut host, 1., forgotten).unwrap();
                began.elapsed()
            });
            (time, host.session.quit)
        }
        fn connect(root: &Path) -> agentengine_remote::Client {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                match entries(root).first().map(|entry| entry.connect()) {
                    Some(Ok(Some(client))) => return client,
                    _ if Instant::now() > until => panic!("there is no game"),
                    _ => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        }

        #[test]
        fn a_game_that_nobody_asks_ends_by_itself() {
            let (time, told) = play(Some(LIMIT), |_| {});
            assert!(time > LIMIT && !told, "{time:?}");
        }

        #[test]
        fn whoever_asks_or_is_connected_keeps_the_game() {
            let (time, told) = play(Some(LIMIT), |root| {
                for _ in 0..8 {
                    connect(root).call("hash", Value::Null).unwrap();
                    std::thread::sleep(LIMIT / 4);
                }
                let _silent = connect(root);
                std::thread::sleep(LIMIT * 2);
            });
            // It was there as long as the client.
            assert!(time > LIMIT * 4 && !told, "{time:?}");
        }

        /// As with `agentengine run --keep forever`.
        #[test]
        fn a_game_that_is_kept_waits() {
            let (_, told) = play(None, |root| {
                connect(root).call("hash", Value::Null).unwrap();
                std::thread::sleep(LIMIT * 2);
                _ = connect(root).call("quit", Value::Null);
            });
            assert!(told);
        }
    }
}
#[cfg(all(feature = "remote", not(feature = "packaged")))]
use socket::{Socket, headless};

#[cfg(not(all(feature = "remote", not(feature = "packaged"))))]
mod no_socket {
    use super::*;

    /// This build has none.
    pub struct Socket {
        held: bool,
    }
    impl Socket {
        pub fn open<G: Game>(_: &Host<G>, held: bool) -> Result<Self> {
            Ok(Self { held })
        }
        pub fn serve<G: Game>(&mut self, _: &mut Host<G>) -> bool {
            self.held
        }
        pub fn hold(&mut self, held: bool) {
            self.held = held;
        }
        pub fn is_held(&self) -> bool {
            self.held
        }
    }
    pub fn headless<G: Game>(_: Host<G>, _: &Args) -> Result<bool> {
        Err(Fault::new("this build has no socket, so nobody could steer a game without a window")
            .fix("build it with the feature `remote` and without `packaged`, or give --ticks"))
    }
}
#[cfg(not(all(feature = "remote", not(feature = "packaged"))))]
use no_socket::{Socket, headless};

/// How fast the game lets its time go. It never stands still, or no step could start it again.
fn pace<G: Game>(session: &Session<G>) -> f64 {
    #[cfg(feature = "mods")]
    let _tables = session.base().tables();
    let speed = session.state.game.speed();
    if speed.is_finite() { speed.clamp(0.01, 10.) } else { 1. }
}

fn window<G: Game>(host: Host<G>, args: &Args) -> Result<bool> {
    play_window(host, args, None)
}

/// Online drivers also see physical window events between ticks. A timed
/// playback supplies only a step and can never request a microphone.
pub(crate) trait LiveStep<G: Game> {
    fn step(&mut self, host: &mut Host<G>) -> Result;
    /// Whether the game stands still behind a page, so that its picture is the last tick and not one between two.
    fn waits(&self, _host: &Host<G>) -> bool {
        false
    }
    /// Where the player is now.
    fn place(&self) -> Place {
        Place::Alone
    }
    /// The player goes on with a game that they have played alone.
    fn goes_on(&mut self) {}
    #[cfg(all(feature = "voice", feature = "p2p"))]
    fn chat(&mut self) -> Option<&mut crate::net::Chat> {
        None
    }
}

impl<G: Game, F: FnMut(&mut Host<G>) -> Result> LiveStep<G> for F {
    fn step(&mut self, host: &mut Host<G>) -> Result {
        self(host)
    }
}

/// A live room supplies the tick and keeps exclusive control of the simulation.
pub(crate) fn play_window<G: Game>(host: Host<G>, args: &Args, live: Option<Box<dyn LiveStep<G>>>) -> Result<bool> {
    if live.is_some()
        && (args.hold || args.speed != 1. || args.proof.is_some() || args.state.is_some() || args.replay.is_some())
    {
        return Err(Fault::new("an online game runs continuously at the fixed tick rate")
            .fix("leave the room to pause, change speed, load or replay the game"));
    }
    let settings = &host.session.settings;
    let [width, height] = settings.size.map(f64::from);
    // In points: twice as many pixels on a screen with a high density.
    let attrs = WindowAttributes::default()
        .with_title(settings.title.clone())
        .with_inner_size(winit::dpi::LogicalSize::new(width, height));
    // `--export` has linked it in.
    #[cfg(all(windows, feature = "packaged"))]
    let attrs = {
        use winit::platform::windows::IconExtWindows;
        attrs.with_window_icon(winit::window::Icon::from_resource(1, None).ok())
    };
    #[cfg(all(target_os = "linux", feature = "packaged"))]
    let attrs = linux::window(attrs, &args.folder());
    let socket = if live.is_none() { Some(Socket::open(&host, args.hold)?) } else { None };
    let mut screen = Screen { socket, live, ..Screen::new(host, args)? };
    #[cfg(not(feature = "packaged"))]
    {
        // Nobody sits at a window that is measured.
        screen.host.notes.is_in_window = args.proof.is_none() && args.frame_log.is_none();
    }
    screen.host.session.smooth = true;
    screen.host.session.threads = Some(crate::threads::Threads::new());
    // A tick comes with every picture, and an agent waits longer than one.
    screen.host.session.files.pause = Duration::from_millis(25);
    if let Some(ticks) = screen.end {
        screen.end = Some(screen.host.session.tick.0 + ticks);
    }
    // Whoever says what to play is not asked.
    let asked = args.state.is_some() || args.replay.is_some() || args.scene.is_some() || args.ticks.is_some();
    if !asked && args.proof.is_none() && screen.live.as_ref().is_none_or(|live| live.place().is_free()) {
        screen.offer = Offer::of(&screen.host.session);
    }
    let failed = std::rc::Rc::new(std::cell::Cell::new(false));
    agentengine_platform::run(attrs, Outer { screen, failed: failed.clone() })?;
    Ok(!failed.get())
}

struct Output {
    /// The next picture of the window, which it has given already. It goes before the surface.
    next: Option<wgpu::SurfaceTexture>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    blitter: wgpu::util::TextureBlitter,
    gpu: Arc<Gpu>,
    stale: bool,
    /// How long the window let the last picture wait.
    waited: Duration,
}

impl Output {
    /// Wait until the window takes a picture. There is none while other windows cover it.
    fn acquire(&mut self, size: [u32; 2]) -> Result<()> {
        use wgpu::CurrentSurfaceTexture as Current;
        self.next = None;
        let size = self.gpu.frame_size(size);
        if std::mem::take(&mut self.stale) || [self.config.width, self.config.height] != size {
            [self.config.width, self.config.height] = size;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let asked = Instant::now();
        let found = self.gpu.next_of(&self.surface);
        self.waited = asked.elapsed();
        match found? {
            Current::Success(frame) => self.next = Some(frame),
            Current::Suboptimal(frame) => (self.next, self.stale) = (Some(frame), true),
            Current::Outdated | Current::Lost => self.stale = true,
            // The loop would run as fast as it can.
            Current::Occluded | Current::Timeout => std::thread::sleep(Duration::from_millis(8)),
            Current::Validation => self.gpu.check()?,
        }
        Ok(())
    }
}

/// Whether this is no card, but a program that draws in its place.
fn is_slow(gpu: &Gpu) -> bool {
    gpu.adapter.get_info().device_type == wgpu::DeviceType::Cpu
}

/// A game in its window. Everything happens on this thread, one after the other: wait until the window takes a
/// picture, read the input, answer agents, compute the ticks that are due, draw. So a key that goes down is in the
/// very next picture.
pub(crate) struct Screen<G: Game> {
    socket: Option<Socket>,
    pub(crate) live: Option<Box<dyn LiveStep<G>>>,
    speaker: Option<Speaker>,
    shaker: Shaker,
    pub(crate) host: Host<G>,
    surface: Option<Output>,
    clock: Clock,
    /// The moment that the last picture was drawn for.
    last: Instant,
    beat: Beat,
    /// When somebody has asked last how long the screen shows a picture, and the answer in seconds.
    screen: Option<(Instant, Option<f64>)>,
    speed: f64,
    slow: bool,
    once: bool,
    /// Which of the stages, from 1. 0 is none.
    overlays: usize,
    photo: bool,
    end: Option<u64>,
    frame_log: Option<FrameLog>,
    steering: Steering,
    proof: Option<Proof>,
    failed: bool,
    /// The game waits until the player has answered this.
    pub(crate) offer: Option<Offer>,
    again: Again,
}

/// Tells the end to whoever has started the window.
struct Outer<G: Game> {
    screen: Screen<G>,
    failed: std::rc::Rc<std::cell::Cell<bool>>,
}

impl<G: Game> Outer<G> {
    /// The window cannot go on, such as without its card. That ends the program, and here is still what was recorded.
    fn ends(&mut self, fault: Fault) -> Fault {
        let fault = self.screen.keep(fault);
        let session = &mut self.screen.host.session;
        if session.reports.is_none() {
            return fault;
        }
        crash::report_for(None);
        session.break_off(fault);
        session.broken.clone().expect("it was just broken off")
    }
}

impl<G: Game> App for Outer<G> {
    fn ready(&mut self, desktop: &mut Desktop) -> Result<()> {
        let opened = self.screen.open(&desktop.window).or_else(|fault| self.screen.lose(fault));
        opened.map_err(|fault| self.ends(fault))
    }
    fn wait(&mut self, desktop: &mut Desktop) -> Result<()> {
        let waited = self.screen.wait(desktop).or_else(|fault| self.screen.lose(fault));
        waited.map_err(|fault| self.ends(fault))
    }
    fn input(&mut self, event: Input) {
        self.screen.input(event);
    }
    fn draw(&mut self, desktop: &mut Desktop) -> Result<bool> {
        let drawn = self.screen.draw(desktop).or_else(|fault| self.screen.lose(fault).map(|()| true));
        let goes_on = drawn.map_err(|fault| self.ends(fault))?;
        self.failed.set(self.screen.failed);
        Ok(goes_on)
    }
}

impl<G: Game> Screen<G> {
    /// Before its window is open, and without a socket or a room.
    pub(crate) fn new(host: Host<G>, args: &Args) -> Result<Self> {
        Ok(Self {
            socket: None,
            live: None,
            speaker: (!args.mute).then(Speaker::new),
            host,
            shaker: Shaker::default(),
            surface: None,
            clock: Clock::default(),
            last: Instant::now(),
            beat: Beat::default(),
            screen: None,
            speed: args.speed,
            slow: false,
            once: false,
            overlays: 0,
            photo: false,
            end: args.ticks,
            frame_log: args.frame_log.as_deref().map(FrameLog::new).transpose()?,
            steering: Steering::default(),
            proof: args.proof.clone().map(Proof::new).transpose()?,
            failed: false,
            offer: None,
            again: Again::default(),
        })
    }

    /// Why there is no card any more, if it is gone. What somebody has met first can be a symptom of that.
    fn gone(&self) -> Option<Fault> {
        self.surface.as_ref()?.gpu.lost()
    }
    /// The card is gone. All that was on it goes too, and the window waits for the next one. The fault comes back when it
    /// is about something else, or when no other card would help.
    pub(crate) fn lose(&mut self, fault: Fault) -> Result<()> {
        let gone = self.gone().or_else(|| agentengine_gpu::is_lost(&fault).then(|| fault.clone()));
        // There is none to lose while none is open.
        let Some(gone) = gone.filter(|_| self.proof.is_none() && !self.again.waits()) else { return Err(fault) };
        let slow = self.surface.as_ref().is_some_and(|output| is_slow(&output.gpu));
        self.again.lost(gone, slow, Instant::now())?;
        // A window has one surface at a time, so this one goes before the next card opens.
        self.surface = None;
        self.host.close();
        Ok(())
    }
    /// Open the next card when it is time. `false` while there is none.
    fn open_again(&mut self, window: &Arc<Window>) -> Result<bool> {
        if self.again.is_due(Instant::now()) {
            let opened = self.open(window);
            if let Err(fault) = &opened {
                self.host.session.once(fault);
                self.surface = None;
                self.host.close();
            }
            self.again.tried(opened.is_ok(), Instant::now())?;
            // What does not fit now does not fit in a moment either.
            if let Err(fault) = opened
                && agentengine_gpu::is_full(&fault)
            {
                return Err(fault);
            }
        }
        Ok(!self.again.waits())
    }
    /// The window ends because of this. The game of the player is kept, and they read what to do.
    pub(crate) fn keep(&mut self, fault: Fault) -> Fault {
        // What they have tried is no game of theirs.
        #[cfg(not(feature = "packaged"))]
        self.host.end_trial();
        let ends = agentengine_gpu::is_lost(&fault) || agentengine_gpu::is_full(&fault);
        let gone = self.gone().or_else(|| ends.then(|| fault.clone()));
        let session = &mut self.host.session;
        let Some(gone) = gone else {
            // An author reads the cause. What was broken before is told and kept.
            let is_new = session.reports.is_some() && session.broken.is_none();
            return if is_new { unfinished::also(fault, &self.kept()) } else { fault };
        };
        session.fault(&gone);
        unfinished::told(&gone, &self.kept())
    }
    fn kept(&mut self) -> Result<Kept> {
        match &self.offer {
            // The one that they were asked about is still there.
            Some(_) => Ok(Kept::Offered),
            None => {
                let place = self.live.as_ref().map_or(Place::Alone, |live| live.place());
                self.host.session.keep_unfinished(place)
            }
        }
    }
    /// This state has no picture, whatever the card does. An author can still look at it. A player would only see that it is
    /// over, so their game is kept.
    pub(crate) fn has_no_picture(&mut self, fault: Fault) {
        let session = &mut self.host.session;
        // What they are asked about stays where it is, and how they answer is not known.
        let is_new = session.reports.is_some() && session.broken.is_none() && self.offer.is_none();
        session.has_no_picture(fault);
        if is_new && let Some(broken) = self.host.session.broken.take() {
            self.host.session.broken = Some(unfinished::also(broken, &self.kept()));
        }
    }

    fn open(&mut self, window: &Arc<Window>) -> Result<()> {
        let (gpu, surface) = if crate::overlays::rays::requested(self.host.session.state.game.world()) {
            Gpu::for_window_with_rays(window.clone())?
        } else {
            Gpu::for_window(window.clone())?
        };
        if self.again.refuses(is_slow(&gpu)) {
            return Err(Fault::new("warning: there is no graphics card yet, only a program that draws"));
        }
        self.host.open(gpu)?;
        let gpu = self.host.painter()?.gpu.clone();
        let able = surface.get_capabilities(&gpu.adapter);
        // The picture already has the curve of the screen.
        let format = able.formats.iter().copied().find(|f| !f.has_srgb_suffix()).or(able.formats.first().copied());
        let format = format.ok_or_else(|| Fault::new("the window has no format that can be drawn"))?;
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if self.proof.is_some() {
            usage |= wgpu::TextureUsages::COPY_SRC;
            if !able.usages.contains(usage) {
                return Err(Fault::new("this system does not let a program read its own window"));
            }
        }
        let config = wgpu::SurfaceConfiguration {
            usage,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: 0,
            height: 0,
            present_mode: wgpu::PresentMode::AutoVsync,
            // One picture in advance instead of two: a key is seen earlier.
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: Vec::new(),
        };
        let blitter = gpu.blitter(format);
        self.surface = Some(Output { next: None, surface, config, blitter, gpu, stale: true, waited: Duration::ZERO });
        self.last = Instant::now();
        Ok(())
    }

    /// The window lets a picture wait for the screen. What the player does meanwhile is in that picture if it waits
    /// before the input, and not after the drawing.
    fn wait(&mut self, desktop: &Desktop) -> Result<()> {
        if !self.open_again(&desktop.window)? {
            // A room goes on, and nothing else holds the loop back.
            std::thread::sleep(Duration::from_millis(8));
            return Ok(());
        }
        // A window that moves to another screen tells nothing.
        if self.screen.is_none_or(|(asked, _)| asked.elapsed() > Duration::from_secs(1)) {
            self.screen = Some((Instant::now(), desktop.refresh()));
        }
        let refresh = self.screen.and_then(|(_, refresh)| refresh).unwrap_or(1. / 60.);
        let Some(output) = self.surface.as_mut().filter(|_| !self.host.size.contains(&0)) else { return Ok(()) };
        let ahead = self.beat.ahead(refresh, output.waited);
        if std::mem::replace(&mut output.config.desired_maximum_frame_latency, ahead) != ahead {
            output.stale = true;
        }
        output.acquire(self.host.size)?;
        // No picture can come from a card that is gone, and a window that is covered has none either.
        if output.next.is_none() { self.gone().map_or(Ok(()), Err) } else { Ok(()) }
    }

    pub(crate) fn input(&mut self, mut event: Input) {
        if let Input::Move { delta, .. } = &mut event
            && (self.socket.as_ref().is_some_and(Socket::is_held) || self.again.is_pending())
        {
            // Or the view would jump when the game goes on.
            *delta = Default::default();
        }
        let event = &event;
        self.host.session.controls.notice(event);
        if let Some(offer) = &self.offer
            && !matches!(
                event,
                Input::Quit
                    | Input::Resize { .. }
                    | Input::Focus(_)
                    | Input::Leave
                    | Input::Pad { .. }
                    | Input::Modifiers { .. }
            )
        {
            if let Some(answer) = offer.answer(event) {
                self.answer(answer);
            }
            return;
        }
        // In a room too. Nothing is between the player and what they want to say.
        #[cfg(not(feature = "packaged"))]
        if self.host.note_window(event) {
            return;
        }
        #[cfg(all(feature = "voice", feature = "p2p"))]
        if let Some(chat) = self.live.as_mut().and_then(|live| live.chat())
            && chat.answer(event)
        {
            return;
        }
        // The panel for whoever makes the game comes first, then the interface. What the window is like concerns all.
        let used = (self.live.is_none() && self.host.panel_window(event))
            || !(self.host.session.controls.comes(event) && !self.host.menu.writes())
                && self.host.menu.window(&self.host.session.controls, event);
        #[cfg(all(feature = "voice", feature = "p2p"))]
        if let Some(chat) = self.live.as_mut().and_then(|live| live.chat())
            && chat.event(event, used)
        {
            return;
        }
        if used && !matches!(event, Input::Focus(_) | Input::Resize { .. } | Input::Quit) {
            self.host.session.controls.lets_go(event);
            return;
        }
        match event {
            Input::Quit => self.host.session.quit = true,
            Input::Resize { width, height, .. } if *width > 0 && *height > 0 => {
                self.host.size = [*width, *height];
                let canvas = self.host.session.settings.canvas;
                self.host.session.controls.resize(self.host.size, canvas.into());
                if let Some(output) = &mut self.surface {
                    output.stale = true;
                }
            }
            Input::Key { code, down: true, repeat: false, .. } if !self.host.session.controls.uses(*code) => {
                self.shortcut(*code);
            }
            _ => {}
        }
        self.host.session.controls.input(event);
    }

    fn answer(&mut self, answer: Answer) {
        self.offer = self.offer.take().and_then(|offer| offer.settle(answer, &mut self.host.session));
        if self.offer.is_none()
            && answer == Answer::GoOn
            && let Some(live) = &mut self.live
        {
            live.goes_on();
        }
        // What it took to load is not caught up.
        (self.clock, self.last) = (Clock::default(), Instant::now());
    }

    /// For people who make a game. Those that the game uses belong to it.
    fn shortcut(&mut self, code: u32) {
        use agentengine_platform::*;
        if code == KEY_F11 {
            let session = &mut self.host.session;
            let full = !session.preferences().is_full();
            session.player.change(|profile| profile.preferences.full = Some(full));
        }
        if cfg!(feature = "packaged") {
            return;
        }
        let Some(socket) = &mut self.socket else { return };
        match code {
            KEY_F3 => self.overlays = (self.overlays + 1) % (crate::picture::STAGES.len() + 1),
            KEY_F8 => self.slow = !self.slow,
            KEY_F9 => {
                let held = socket.is_held();
                socket.hold(!held);
            }
            KEY_F10 => {
                socket.hold(true);
                self.once = true;
            }
            KEY_F12 => self.photo = true,
            _ => {}
        }
    }

    fn draw(&mut self, desktop: &mut Desktop) -> Result<bool> {
        let held = if let Some(socket) = &mut self.socket {
            if let Some(held) = self.host.panel.hold.take() {
                socket.hold(held);
            }
            let held = socket.serve(&mut self.host);
            self.host.panel.held = held;
            self.host.tend();
            held
        } else {
            false
        };
        // Pictures begin at uneven moments, and the screen shows them at even ones.
        let now = self.beat.picture(Instant::now());
        let elapsed = now.saturating_duration_since(std::mem::replace(&mut self.last, now));
        // Animations go on while the game stands still.
        self.host.menu.clock += elapsed.as_secs_f64();
        #[cfg(not(feature = "packaged"))]
        let held = {
            let place = self.live.as_ref().map_or(Place::Alone, |live| live.place());
            self.host.tend_notes(place, elapsed) || held
        };
        if self.host.menu.waits && self.host.session.broken.is_none() {
            // What was clicked belongs to the next tick.
            let size = self.host.size;
            if let Err(fault) = self.host.describe_ui(size, false) {
                self.has_no_picture(fault);
            }
        }
        #[cfg(feature = "mods")]
        let tick = self.host.session.tick;
        self.advance(held, elapsed)?;
        #[cfg(feature = "mods")]
        {
            let session = &mut self.host.session;
            let stepped = session.tick != tick;
            session.pictured(elapsed.as_secs_f64(), stepped);
        }
        if std::mem::take(&mut self.host.session.played)
            && let Some(socket) = &mut self.socket
        {
            socket.hold(true);
        }
        #[cfg(not(feature = "packaged"))]
        self.host.tend_trial();
        let session = &mut self.host.session;
        let mut ends = session.quit;
        if let Some(proof) = &mut self.proof {
            self.failed = ends || !proof.ok;
            ends |= !proof.goes_on(&desktop.window)?;
        } else if ends || self.end.is_some_and(|end| session.tick.0 >= end) {
            self.failed = session.broken.is_some();
            ends = true;
        }
        #[cfg(not(feature = "packaged"))]
        let writes = self.host.notes.is_open();
        #[cfg(feature = "packaged")]
        let writes = false;
        if ends {
            #[cfg(not(feature = "packaged"))]
            self.host.end_notes();
            return Ok(false);
        }
        let session = &mut self.host.session;
        let wanted = if session.broken.is_some() {
            Mouse::Visible
        } else {
            #[cfg(feature = "mods")]
            let _tables = session.base().tables();
            session.state.game.mouse()
        };
        let is_shown = held || writes || self.offer.is_some();
        let mouse = if is_shown { Mouse::Visible } else { wanted };
        let mouse = if writes { mouse } else { self.host.panel.mouse(mouse) };
        self.host.session.controls.capture(mouse == Mouse::Captured);
        let menu = if self.host.panel.is_used() { &mut self.host.panel.menu } else { &mut self.host.menu };
        #[cfg(not(feature = "packaged"))]
        let menu = if writes { &mut self.host.notes.menu } else { menu };
        desktop.cursor(menu.cursor());
        desktop.text_field(menu.caret());
        if let Some(text) = menu.take_clipboard()
            && let Err(fault) = Clipboard::new().and_then(|mut clipboard| clipboard.set(&text))
        {
            self.host.session.once(&fault);
        }
        // A picture has the pointer of the game only while the game itself shows one.
        let is_drawn = self.host.session.settings.cursors.is_some()
            && self.host.session.broken.is_none()
            && wanted == Mouse::Visible;
        desktop.mouse_mode(match mouse {
            // The recording supplies the controls. A timed replay need not take the pointer from the person watching.
            _ if self.frame_log.is_some() && (self.host.session.is_played() || self.proof.is_some()) => {
                MouseMode::Visible
            }
            Mouse::Visible if is_drawn => MouseMode::Hidden,
            Mouse::Visible => MouseMode::Visible,
            Mouse::Hidden => MouseMode::Hidden,
            Mouse::Captured => MouseMode::Captured,
        });
        let full = self.host.session.preferences().is_full();
        if self.proof.is_none() && full != desktop.window.fullscreen().is_some() {
            desktop.fullscreen(full);
        }
        self.rumble(held, elapsed, desktop);
        self.present(held, &desktop.window)?;
        #[cfg(all(feature = "voice", feature = "p2p"))]
        {
            let chat = self.live.as_mut().and_then(|live| live.chat());
            if let Some(chat) = chat {
                chat.poll(|| self.speaker.as_mut().map(Speaker::tap));
                if let Some(speaker) = &mut self.speaker {
                    speaker.voices(Some(chat.voices()));
                }
            } else if let Some(speaker) = &mut self.speaker {
                speaker.voices(None);
            }
        }
        if let Some(speaker) = &mut self.speaker {
            let session = &self.host.session;
            let wanted = session.preferences();
            session.heard_by(&self.host.ears, |around| speaker.update(around, &wanted, &self.host.composer.library));
        }
        Ok(true)
    }

    /// Let the gamepads shake as the ticks have asked. A game that stands still lets them rest.
    fn rumble(&mut self, held: bool, elapsed: Duration, desktop: &mut Desktop) {
        let session = &mut self.host.session;
        let new = std::mem::take(&mut session.rumbles);
        if held || session.broken.is_some() {
            self.shaker.stop();
        }
        let share = session.preferences().rumble;
        self.shaker.go_on(new, elapsed.as_secs_f64());
        desktop.rumble(None, self.shaker.of(None).map(|motor| motor * share));
        for who in session.controls.players() {
            if let Some(pad) = session.controls.pad_for(who) {
                desktop.rumble(Some(pad), self.shaker.of(Some(who)).map(|motor| motor * share));
            }
        }
    }

    /// The ticks that are due.
    pub(crate) fn advance(&mut self, held: bool, elapsed: Duration) -> Result {
        let host = &mut self.host;
        let held = held || self.offer.is_some() || self.again.is_pending();
        let waits = host.session.settings.pauses && !host.session.controls.focused();
        // A room goes on for the others while there is no card.
        let (asks, pending) = (self.offer.is_some(), self.again.is_pending());
        #[cfg(not(feature = "packaged"))]
        let pending = pending || host.notes.is_open();
        let stands = |place| asks || pending && place == Place::Alone;
        // What spoken lines keep time with.
        let lines;
        if let Some(live) = self.live.as_mut().filter(|live| !stands(live.place())) {
            for _ in 0..self.clock.advance(elapsed).steps {
                if host.session.quit || self.end.is_some_and(|end| host.session.tick.0 >= end) {
                    break;
                }
                live.step(host)?;
            }
            lines = if live.waits(host) { 0. } else { 1. };
        } else if self.proof.is_some() {
            lines = 0.;
            // The same picture all the time, whenever somebody looks.
            while self.end.is_some_and(|end| host.session.tick.0 < end) && host.session.broken.is_none() {
                host.step();
            }
        } else if held || waits {
            // This time is not caught up, and the picture is the last tick and not one between two.
            lines = 0.;
            self.clock = Clock::default();
            if std::mem::take(&mut self.once) {
                host.step();
            }
        } else {
            let speed = self.speed * if self.slow { 0.25 } else { 1. } * pace(&host.session);
            lines = speed as f32;
            #[cfg(feature = "mods")]
            host.session.state.mods_watch();
            for _ in 0..self.clock.advance(elapsed.mul_f64(speed)).steps {
                if host.session.quit || self.end.is_some_and(|end| host.session.tick.0 >= end) {
                    break;
                }
                host.step();
            }
        }
        // A hold can present many pictures without a tick. Only the ordinary clock pauses for a hold or loss of focus.
        let paused = match &self.live {
            Some(live) => stands(live.place()) || live.waits(&self.host),
            None => self.proof.is_none() && (held || waits),
        };
        let session = &mut self.host.session;
        if let Some(motion) = session.now.motion.as_deref() {
            motion.hold(session.broken.is_some() || paused);
        }
        let library = &self.host.composer.library;
        let (mut sounds, stingers) = (std::mem::take(&mut session.sounds), std::mem::take(&mut session.stingers));
        sounds.extend(self.host.menu.sounds.drain(..).map(|sound| Cue::plain(sound, library)));
        if let Some(speaker) = &mut self.speaker {
            speaker.pace(if session.broken.is_some() { 0. } else { lines });
            session.heard_by(&self.host.ears, |around| speaker.play(sounds, around, library));
            speaker.music(session.now.tune.as_ref(), stingers, library);
        }
        Ok(())
    }

    pub(crate) fn shot(&self, held: bool) -> Shot {
        let session = &self.host.session;
        let mut shot = Shot::new(self.host.size);
        shot.exact = false;
        let waits = self.live.is_none() && session.settings.pauses && !session.controls.focused();
        let stands = self.live.as_ref().is_some_and(|live| live.waits(&self.host));
        if !held && !stands && self.proof.is_none() {
            shot.weight = self.clock.fraction();
            if !waits && session.broken.is_none() && !session.is_played() {
                shot.motion = session.controls.unseen(shot.weight);
            }
        }
        if let Some(stage) = self.overlays.checked_sub(1).and_then(|n| crate::picture::STAGES.get(n)) {
            shot.overlays = stage.iter().map(|name| (*name).to_owned()).collect();
            shot.overlays.extend(session.settings.overlays.iter().cloned());
        }
        let speed = self.speed * if self.slow { 0.25 } else { 1. };
        #[cfg(not(feature = "packaged"))]
        let held = held && !self.host.notes.is_open();
        if held && session.broken.is_none() {
            shot.caption = format!("held at tick {} (F9 goes on, F10 one tick)", session.tick.0);
        } else if speed != 1. && session.broken.is_none() {
            shot.caption = format!("speed {speed}");
        }
        shot.notice = self.offer.as_ref().map(Offer::text).or_else(|| session.notice()).unwrap_or_default();
        shot
    }

    fn present(&mut self, held: bool, window: &Window) -> Result<()> {
        let Some(output) = &mut self.surface else { return Ok(()) };
        let size = output.gpu.frame_size(self.host.size);
        if output.next.as_ref().is_some_and(|frame| [frame.texture.width(), frame.texture.height()] != size) {
            // The size has changed meanwhile.
            output.acquire(self.host.size)?;
        }
        let next = output.next.take();
        let mut shot = self.shot(held);
        #[cfg(all(feature = "voice", feature = "p2p"))]
        let question = self
            .live
            .as_mut()
            .and_then(|live| live.chat())
            .and_then(|chat| chat.notice())
            .filter(|_| next.is_some() && shot.notice.is_empty());
        #[cfg(all(feature = "voice", feature = "p2p"))]
        if let Some(notice) = question {
            shot.notice = notice.to_owned();
        }
        shot.size = size;
        shot.steered = self.steering.part();
        let mut timing = None;
        let shown = if next.is_none() {
            self.host.session.motion_history.missed();
            self.host.prepare(&shot).map(|_| None)
        } else if self.frame_log.is_some() {
            let (shown, cpu) = crate::pace::measure(|| self.host.show(&shot));
            timing = Some(cpu);
            shown.map(Some)
        } else {
            self.host.show(&shot).map(Some)
        };
        let shown = match shown {
            Ok(shown) => shown,
            Err(fault) => {
                if let Some(gone) = self.gone() {
                    return Err(gone);
                }
                if self.host.session.reports.is_some() && agentengine_gpu::is_full(&fault) {
                    return Err(fault);
                }
                self.has_no_picture(fault);
                return Ok(());
            }
        };
        self.steer(shown.is_some())?;
        let motion = if shown.is_some() { self.host.painter()?.take_motions() } else { Vec::new() };
        if std::mem::take(&mut self.photo) {
            self.photograph(&shot);
        }
        if shown.is_none() {
            let covered = self.again.covered(Instant::now());
            self.goes_on(covered);
        }
        let (Some(output), Some(shown), Some(frame)) = (&mut self.surface, shown, next) else { return Ok(()) };
        let mut encoder = output.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let target = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        output.blitter.copy(&output.gpu.device, &mut encoder, &shown, &target);
        output.gpu.submit(encoder)?;
        let wanted = self.proof.as_mut().is_some_and(|proof| proof.wants(size));
        let shown = wanted.then(|| output.gpu.arrived(output.gpu.bring(&frame.texture)?)).transpose()?;
        output.gpu.queue.present(frame);
        if !motion.is_empty() {
            motion.into_iter().for_each(|view| view.presented());
            self.host.painter()?.presented_at(Instant::now());
            self.host.session.motion_history.presented();
        } else {
            self.host.session.motion_history.missed();
        }
        let back = self.again.shown(Instant::now());
        #[cfg(all(feature = "voice", feature = "p2p"))]
        if question.is_some()
            && let Some(chat) = self.live.as_mut().and_then(|live| live.chat())
        {
            chat.presented();
        }
        if let (Some(log), Some(cpu)) = (&mut self.frame_log, timing) {
            log.presented(
                Instant::now(),
                Picture {
                    tick: self.host.session.tick.0,
                    weight: shot.weight,
                    size,
                    scene: self.host.painter()?.last_scene_size(),
                    waited: output.waited,
                    refresh: self.screen.and_then(|(_, seconds)| seconds),
                    ahead: output.config.desired_maximum_frame_latency,
                    cpu,
                },
            )?;
        }
        if let (Some(mut rgba), Some(proof)) = (shown, &mut self.proof) {
            if matches!(output.config.format, wgpu::TextureFormat::Bgra8Unorm) {
                rgba.chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
            }
            let shot = Shot::new(self.host.size);
            let told = self.host.take(&shot)?;
            proof.compare(window, &Pixels { width: size[0], height: size[1], rgba }, &told)?;
        }
        self.goes_on(back);
        Ok(())
    }

    /// The next card is in place of the one that was gone for so long.
    fn goes_on(&mut self, after: Option<Duration>) {
        let Some(after) = after else { return };
        let told =
            format!("warning: the graphics card was gone, and the window goes on with the next one after {after:.1?}");
        self.host.session.fault(&Fault::new(told));
        // The player has seen nothing of that time.
        (self.clock, self.last) = (Clock::default(), Instant::now());
    }

    /// How many rows the scene gets in the next picture, by the time of the card.
    fn steer(&mut self, shown: bool) -> Result<()> {
        // A window that is compared with a picture of its own has to be the same in each. Without a scene, as on a page
        // that hides it, all stays as it is.
        let Some(lowest) = self.host.lowest.filter(|_| shown && self.proof.is_none()) else { return Ok(()) };
        let refresh = self.screen.and_then(|(_, refresh)| refresh).unwrap_or_default();
        let painter = self.host.painter()?;
        if let Some(whole) = painter.window_time.take() {
            self.steering.saw(whole, lowest, refresh, painter.is_streaming());
        }
        Ok(())
    }

    /// What the player sees, as a file.
    fn photograph(&mut self, shot: &Shot) {
        let folder = self.host.session.root.join(".x/shots");
        let file = folder.join(format!("{}-{}.png", G::NAME, self.host.session.tick.0));
        let done = std::fs::create_dir_all(&folder).map_err(Fault::from).and_then(|()| self.host.take(shot));
        match done.and_then(|picture| picture.write_png(&file)) {
            Ok(()) => println!("{}", file.display()),
            Err(fault) => self.host.session.fault(&fault),
        }
    }
}
