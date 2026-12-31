//! What a game is told when it starts.
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::closest;
use std::path::{Path, PathBuf};

/// The arguments of every game. `--help` prints them.
#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    /// No window. The game stands still at its first tick and answers on the socket until `quit`.
    pub headless: bool,
    /// Without a window, and nobody can take a picture. The graphics card is never opened.
    pub no_gpu: bool,
    /// Stand still at the first tick, in a window too.
    pub hold: bool,
    pub seed: u64,
    /// Go on from a saved state.
    pub state: Option<PathBuf>,
    /// The settings, keys and progress of a player are read from this file and written there. Without it a window has
    /// `.x/saves/player.profile.json`, and a game without one a new player who is forgotten.
    pub player: Option<PathBuf>,
    pub scene: Option<String>,
    /// Run with these mods and their code, whatever the player has chosen. Nobody keeps that. Not in a program for players.
    pub with_mods: Vec<String>,
    /// Play a recording and check that it gives the same states. With `window` it is shown, with `hold` looked into.
    pub replay: Option<PathBuf>,
    /// With `replay`: play its commands in the game as it is now, and write a new recording into this file.
    pub again: Option<PathBuf>,
    /// `--window` was given, which is the default for all but a recording.
    pub window: bool,
    /// End after this many ticks.
    pub ticks: Option<u64>,
    /// Record the timing of pictures submitted to a window to a new CSV file.
    pub frame_log: Option<PathBuf>,
    /// Where `.x` goes: the socket, saves and recordings.
    pub root: Option<PathBuf>,
    pub speed: f64,
    pub mute: bool,
    /// Build the game for players into this folder, and end.
    pub export: Option<PathBuf>,
    /// Build the distant views of the maps and print their sizes.
    pub cook_far: bool,
    /// Make the search table of one set of movements, or all sets for `*`.
    pub cook_motions: Option<String>,
    /// What `agentengine voice` asks for, as JSON.
    pub voice: Option<String>,
    /// What `agentengine mod` asks for, as JSON.
    pub mods: Option<String>,
    /// Tell how the scene sounds at this point, and end. After at least `ticks`, and once its map is there.
    pub echo_at: Option<Vec3>,
    /// With `echo_at`: write that echo into `assets/echo` under this name.
    pub bake: Option<String>,
    /// The folder with the files of the game, if the program knows a better one than that of its `Cargo.toml`.
    pub files: Option<PathBuf>,
    /// Let bots play, with these options as JSON, and print the result as one line of JSON. `agentengine playtest` asks
    /// for it.
    pub playtest: Option<String>,
    /// For the tests of this crate, and not in `--help`: a window compares itself with `shot`, and ends.
    pub proof: Option<PathBuf>,
    pub help: bool,
}

impl Default for Args {
    fn default() -> Self {
        Self {
            headless: false,
            no_gpu: false,
            hold: false,
            seed: 1,
            state: None,
            player: None,
            scene: None,
            with_mods: Vec::new(),
            replay: None,
            again: None,
            window: false,
            ticks: None,
            frame_log: None,
            root: None,
            speed: 1.,
            mute: false,
            export: None,
            cook_far: false,
            cook_motions: None,
            voice: None,
            mods: None,
            echo_at: None,
            bake: None,
            files: None,
            playtest: None,
            proof: None,
            help: false,
        }
    }
}

const NAMES: [&str; 25] = [
    "--headless",
    "--no-gpu",
    "--window",
    "--hold",
    "--seed",
    "--state",
    "--player",
    "--scene",
    "--with-mods",
    "--replay",
    "--again",
    "--ticks",
    "--frame-log",
    "--root",
    "--speed",
    "--mute",
    "--export",
    "--cook-far",
    "--cook-motions",
    "--voice",
    "--mod",
    "--echo-at",
    "--bake",
    "--playtest",
    "--help",
];

pub const HELP: &str = "\
--window          play in a window (the default)
--headless        no window: hold at the first tick and answer on the socket until `quit`
--no-gpu          as --headless, and without the graphics card: nothing is drawn, all else is the same
--hold            hold at the first tick, also in a window
--seed N          for everything that is random (default 1)
--scene NAME      start with this scene of the game
--state FILE      go on from a saved state
--player FILE     the settings, keys and progress of the player are in this file. A window has one by itself, and
                  without a window it is a new player each time
--with-mods A,B   run with these mods and their code, in this order. Only this once, and the player is not asked
--replay FILE     play a recording, check it, and print the result as JSON; the exit code is 0 or 1.
                  With --window it is shown instead, and with --hold an agent can look into it tick by tick
--again FILE      with --replay: play the same commands in the game as it is now, whatever comes out, write that as
                  a new recording into this file, and print as JSON what is different
--ticks N         end after N ticks. With --headless as fast as possible, and prints the result as JSON
--frame-log FILE  record ticks, sizes and gaps between submissions to the window in a new CSV file
                  use --window for a replay. These are application times, before the monitor shows each picture
--speed X         how fast the game runs (default 1)
--root FOLDER     where `.x` goes, with the socket, saves and recordings. The files of the game are then in the
                  present folder, and without this both are in that of its Cargo.toml
--mute            no sound
--playtest JSON   let bots play and look for mistakes, and print what they found as JSON. `agentengine playtest` is
                  the easy way to it
--cook-far        prepare distant scenery for every map, without a window
--cook-motions NAME  prepare one set of movements. Use `agentengine motions` for all sets
--voice JSON      send speech from a file over a simulated line. Use `agentengine voice --from a.wav`
--mod JSON        list, check or pack the mods of this game. `agentengine mod` is easier
--echo-at X,Y,Z   print how the scene sounds at a point, after at least --ticks. `agentengine echo` is easier
--bake NAME       with --echo-at: write that echo into assets/echo/NAME.echo for a room
--export FOLDER   build the game for players into this folder: `cargo run -- --export dist`. `icon.png` beside
                  Cargo.toml becomes its icon";

impl Args {
    /// Without the name of the program.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut out = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            // `--seed=3` is the same as `--seed 3`.
            let (name, mut given) = match arg.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None => (arg, None),
            };
            let mut value = |what: &str| {
                given.take().or_else(|| args.next()).ok_or_else(|| {
                    Fault::new(format!("`{name}` needs {what}")).fix(format!("write {name} and then it"))
                })
            };
            fn number<T: std::str::FromStr>(name: &str, text: String) -> Result<T> {
                text.parse().map_err(|_| Fault::new(format!("`{name}` needs a number, not `{text}`")))
            }
            match name.as_str() {
                "--headless" => out.headless = true,
                "--no-gpu" => (out.headless, out.no_gpu) = (true, true),
                "--window" => out.window = true,
                "--hold" => out.hold = true,
                "--mute" => out.mute = true,
                "--help" | "-h" => out.help = true,
                "--seed" => out.seed = number(&name, value("a number")?)?,
                "--ticks" => out.ticks = Some(number(&name, value("a number")?)?),
                "--speed" => {
                    out.speed = number(&name, value("a number")?)?;
                    if !(out.speed.is_finite() && out.speed > 0.) {
                        return Err(Fault::new("`--speed` needs a number above 0").fix("use --hold to stand still"));
                    }
                }
                "--frame-log" => out.frame_log = Some(value("a new CSV file")?.into()),
                "--state" => out.state = Some(value("a file")?.into()),
                "--player" => out.player = Some(value("a file")?.into()),
                "--with-mods" => {
                    let text = value("the names of mods, such as lights,fog")?;
                    if cfg!(feature = "packaged") {
                        return Err(Fault::new("a program for players lets only the player choose the mods")
                            .fix("choose them in the game"));
                    }
                    if !cfg!(feature = "mods") {
                        return Err(Fault::new("this game was built without mods")
                            .fix("add the feature `mods` to `agentengine-game` in its Cargo.toml"));
                    }
                    let names = text.split(',').map(|name| name.trim().to_owned());
                    out.with_mods.extend(names.filter(|name| !name.is_empty()));
                }
                "--scene" => out.scene = Some(value("the name of a scene")?),
                "--replay" => out.replay = Some(value("a file")?.into()),
                "--again" => out.again = Some(value("a file")?.into()),
                "--export" => out.export = Some(value("a folder")?.into()),
                "--cook-far" if !cfg!(feature = "packaged") => {
                    if given.is_some() || out.cook_far {
                        return Err(Fault::new("--cook-far takes no value and can appear only once")
                            .fix("run the game with only --cook-far"));
                    }
                    out.cook_far = true;
                }
                "--cook-motions" if !cfg!(feature = "packaged") => {
                    let set = value("the name of a motion set")?;
                    if out.cook_motions.is_some() || set.is_empty() || set.starts_with('-') {
                        return Err(Fault::new("expected one motion set").fix("use `agentengine motions walks`"));
                    }
                    out.cook_motions = Some(set);
                }
                "--voice" if !cfg!(feature = "packaged") => out.voice = Some(value("its options as JSON")?),
                "--mod" => out.mods = Some(value("what to tell, as JSON")?),
                "--echo-at" if !cfg!(feature = "packaged") => {
                    let text = value("a point X,Y,Z")?;
                    let numbers = text.split(',').map(|x| x.trim().parse().ok().filter(|x: &f32| x.is_finite()));
                    let [Some(x), Some(y), Some(z)] = numbers.collect::<Vec<_>>()[..] else {
                        return Err(Fault::new(format!("`--echo-at` needs a point X,Y,Z, not `{text}`"))
                            .fix("write three numbers, such as --echo-at 0,1.6,3"));
                    };
                    (out.echo_at, out.headless) = (Some(Vec3::new(x, y, z)), true);
                }
                "--bake" if !cfg!(feature = "packaged") => {
                    let name = value("a name")?;
                    let fits = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
                    if name.is_empty() || name.starts_with('-') || !name.bytes().all(fits) {
                        return Err(Fault::new(format!("`{name}` is no name for a bake"))
                            .fix("use letters, digits, - and _ without a folder or an ending, such as stone-room"));
                    }
                    out.bake = Some(name);
                }
                "--playtest" => out.playtest = Some(value("its options, such as {}")?),
                "--proof" => out.proof = Some(value("a folder")?.into()),
                "--root" => out.root = Some(value("a folder")?.into()),
                other => {
                    return Err(Fault::new(format!("there is no argument `{other}`"))
                        .fix(format!("{}\n{HELP}", closest(other, NAMES.into_iter()))));
                }
            }
        }
        if out.cook_far && (out.export.is_some() || out.playtest.is_some() || out.replay.is_some() || out.window) {
            return Err(Fault::new("cooking distant scenery runs on its own").fix("run the game with only --cook-far"));
        }
        if out.cook_motions.is_some()
            && (out.cook_far || out.export.is_some() || out.playtest.is_some() || out.replay.is_some() || out.window)
        {
            return Err(Fault::new("cooking motions runs on its own").fix("run the game with only --cook-motions NAME"));
        }
        if out.again.is_some() && out.replay.is_none() {
            return Err(Fault::new("`--again` needs the recording to play").fix("add --replay FILE"));
        }
        let others = [
            (out.replay.is_some(), "--replay"),
            (out.playtest.is_some(), "--playtest"),
            (out.export.is_some(), "--export"),
            (out.cook_far, "--cook-far"),
            (out.cook_motions.is_some(), "--cook-motions"),
            (out.voice.is_some(), "--voice"),
            (out.mods.is_some(), "--mod"),
            (out.state.is_some(), "--state"),
        ];
        if out.echo_at.is_some()
            && let Some((_, other)) = others.iter().find(|(is_given, _)| *is_given)
        {
            return Err(Fault::new(format!("`--echo-at` does not go together with `{other}`"))
                .fix("add only --bake, --scene, --seed or --ticks to --echo-at X,Y,Z"));
        }
        let alone =
            [(out.playtest.is_some(), "--playtest"), (out.export.is_some(), "--export"), (out.mods.is_some(), "--mod")];
        let alone =
            alone.into_iter().chain([(out.cook_far, "--cook-far"), (out.cook_motions.is_some(), "--cook-motions")]);
        if let Some((_, other)) = alone.into_iter().find(|(is_given, _)| *is_given && !out.with_mods.is_empty()) {
            return Err(Fault::new(format!("`--with-mods` does not go together with `{other}`")).fix("leave one out"));
        }
        if out.bake.is_some() && out.echo_at.is_none() {
            return Err(Fault::new("`--bake` needs the point to measure").fix("add --echo-at X,Y,Z"));
        }
        if out.no_gpu && out.window {
            return Err(Fault::new("a window needs the graphics card").fix("leave out --window or --no-gpu"));
        }
        if out.headless && out.window {
            return Err(Fault::new("a game has a window or not").fix("leave out --headless or --window"));
        }
        if out.frame_log.is_some()
            && (out.headless
                || out.export.is_some()
                || out.cook_far
                || out.cook_motions.is_some()
                || out.playtest.is_some()
                || out.again.is_some()
                || (out.replay.is_some() && !out.window && !out.hold))
        {
            return Err(Fault::new("`--frame-log` needs a game in a window")
                .fix("use --window --frame-log walk.csv with the game or its replay, or leave out --frame-log"));
        }
        Ok(out)
    }

    /// The folder with the files of the game. A tool that names a root starts the game there, and can itself have
    /// been started by cargo for another package.
    pub(crate) fn folder(&self) -> PathBuf {
        if cfg!(feature = "packaged")
            && let Some(folder) = beside()
        {
            return folder;
        }
        if let Some(folder) = &self.files {
            return folder.clone();
        }
        let here = std::env::current_dir().unwrap_or_default();
        let cargo = std::env::var_os("CARGO_MANIFEST_DIR").filter(|_| self.root.is_none()).map(PathBuf::from);
        // Started without cargo, for example from `target/debug` in the folder of the game.
        let above = || here.ancestors().find(|folder| folder.join("Cargo.toml").is_file()).map(PathBuf::from);
        cargo.or_else(above).unwrap_or(here.clone())
    }
}

/// The files of a program for players. It is started from anywhere, and they lie beside it.
pub(crate) fn beside() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(files_of(exe.parent()?))
}

/// In an application for the Mac only the program itself lies in its folder.
fn files_of(program: &Path) -> PathBuf {
    let contents = program.parent().filter(|_| program.ends_with("Contents/MacOS"));
    contents.map_or(program.to_owned(), |contents| contents.join("Resources"))
}

#[test]
fn an_application_for_the_mac_has_its_files_in_its_resources() {
    assert_eq!(files_of(Path::new("/a/Hop.app/Contents/MacOS")), Path::new("/a/Hop.app/Contents/Resources"));
    assert_eq!(files_of(Path::new("/a/dist")), Path::new("/a/dist"));
}

#[test]
#[cfg(not(feature = "packaged"))]
fn a_far_cook_has_its_own_entry_point() {
    let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
    assert!(parse("--cook-far").unwrap().cook_far);
    for mode in ["--cook-far --cook-far", "--cook-far=1", "--export out --cook-far", "--cook-far --window"] {
        assert!(parse(mode).is_err());
    }
}

#[test]
#[cfg(not(feature = "packaged"))]
fn cooking_motions_selects_a_set_or_all_sets() {
    let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
    for name in ["*", "walks", "people/walks"] {
        assert_eq!(parse(&format!("--cook-motions {name}")).unwrap().cook_motions.as_deref(), Some(name));
    }
    for wrong in ["", "=", " --window", " walks --cook-far", " a --cook-motions b", " a --export out"] {
        assert!(parse(&format!("--cook-motions{wrong}")).is_err());
    }
}

#[test]
fn a_frame_log_needs_a_window() {
    let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
    assert!(parse("--frame-log").is_err());
    for mode in
        ["--headless", "--no-gpu", "--playtest {}", "--replay a", "--export dist", "--replay a --again b --window"]
    {
        assert!(parse(&format!("{mode} --frame-log out.csv")).unwrap_err().fix.contains("--window"));
    }
    for mode in ["", "--window --replay a", "--ticks 30"] {
        assert_eq!(
            parse(&format!("{mode} --frame-log=out.csv")).unwrap().frame_log.as_deref(),
            Some(Path::new("out.csv"))
        );
    }
}

#[test]
fn arguments_are_read_and_mistakes_named() {
    let parse = |line: &str| Args::parse(line.split_whitespace().map(str::to_owned));
    let args = parse("--headless --seed=7 --ticks 60 --speed 2.5 --scene cave").unwrap();
    assert!(args.headless && args.seed == 7 && args.ticks == Some(60) && args.speed == 2.5);
    assert_eq!(args.scene.as_deref(), Some("cave"));
    assert!(parse("--sed 3").unwrap_err().fix.contains("`--seed`"));
    assert!(parse("--seed three").unwrap_err().cause.contains("three"));
    let blind = parse("--no-gpu").unwrap();
    assert!(blind.no_gpu && blind.headless && parse("--no-gpu --window").unwrap_err().cause.contains("window"));
    assert!(parse("--ticks").is_err() && parse("--speed 0").is_err() && parse("--window --headless").is_err());
}

#[cfg(not(feature = "packaged"))]
#[test]
fn an_echo_has_a_point_and_a_plain_name() {
    let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
    let args = parse("--echo-at -2,1.5,3 --bake stone-room --scene hall").unwrap();
    assert_eq!((args.echo_at, args.bake.as_deref()), (Some(Vec3::new(-2., 1.5, 3.)), Some("stone-room")));
    assert!(args.headless);
    for wrong in ["1,2", "1,2,3,4", "1,x,3", "1,2,inf", "1,2,3 --window"] {
        assert!(!parse(&format!("--echo-at {wrong}")).unwrap_err().fix.is_empty(), "{wrong}");
    }
    for wrong in ["../hall", "a/b", "hall.wav", "c:hall", "--scene"] {
        assert!(parse(&format!("--echo-at 1,2,3 --bake {wrong}")).unwrap_err().cause.contains("no name"), "{wrong}");
    }
    assert!(parse("--bake hall").unwrap_err().fix.contains("--echo-at"));
    for other in [
        "--replay a",
        "--playtest {}",
        "--export a",
        "--cook-far",
        "--cook-motions a",
        "--voice {}",
        "--mod {}",
        "--state a",
    ] {
        let fault = parse(&format!("--echo-at 1,2,3 {other}")).unwrap_err();
        assert!(fault.cause.contains(other.split(' ').next().unwrap()) && fault.fix.contains("--echo-at"), "{fault}");
    }
}

#[test]
#[cfg(all(feature = "mods", not(feature = "packaged")))]
fn mods_for_one_run_are_named() {
    let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
    assert_eq!(parse("--with-mods lights,fog --ticks 5").unwrap().with_mods, ["lights", "fog"]);
    assert!(parse("--with-mods").unwrap_err().cause.contains("needs the names of mods"));
    assert!(parse("--with-mods fog --export dist").unwrap_err().cause.contains("`--export`"));
    assert!(parse("--with-mods fog --mod {}").unwrap_err().cause.contains("`--mod`"));
}
