//! A fixed game route, one JSON record per line. Redirect stdout to keep every timing.
//! Use the same seed and tick numbers to compare changes at identical camera poses.
#[path = "../../../scene/examples/worlds/fixture/mod.rs"]
mod fixture;
mod geometry;
#[path = "../common/processor.rs"]
mod processor;
mod proof;
mod report;

use agentengine_game::prelude::*;
use fixture::{Action, HZ, Kind, Leg};
use serde_json::json;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

// The settings callback runs before the game is created.
static OPTIONS: std::sync::OnceLock<Options> = std::sync::OnceLock::new();
const SEED: u64 = 7;
const SIZE: [u32; 2] = [1920, 1080];
const WINDOW_POINTS: [u32; 2] = [1280, 720];
const SETTLE: u64 = 46;

#[derive(Clone, Reflect)]
struct Visit {
    world: World,
    player: Entity,
    physics: Physics,
    navigation: Navigation,
}

#[derive(Clone, Reflect)]
struct Move {
    pose: Transform,
    cut: bool,
}

impl Move {
    fn along(leg: &Leg, i: u32) -> Self {
        Self { pose: leg.pose(i), cut: leg.action == Action::Teleport }
    }
}

impl Game for Visit {
    const NAME: &str = "world-walk";
    type Command = Move;

    fn settings(settings: &mut Settings) {
        settings.size = OPTIONS.get().map_or(SIZE, Options::size);
    }
    fn new(start: &mut Start) -> Result<Self> {
        let world = start.load("plain-all")?;
        let player = world.find("player").ok_or_else(|| Fault::new("missing player").fix("generate the walk again"))?;
        Ok(Self { world, player, physics: Physics::new(), navigation: Navigation::default() })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Move>) {
        advance(&mut self.world, self.player, &mut self.navigation, &mut self.physics, step);
    }
}

trait Route: Game<Command = Move> {
    fn changed(&self) -> [usize; 2] {
        [0, 0]
    }
}

impl Route for Visit {}

#[derive(Clone, Reflect)]
struct Streamed {
    map: Map,
    player: Entity,
    physics: Physics,
    navigation: Navigation,
    /// Only the reporter reads this. Includes departures first booked on this very tick.
    #[reflect(skip)]
    changes: [usize; 2],
}

impl Route for Streamed {
    fn changed(&self) -> [usize; 2] {
        self.changes
    }
}

impl Game for Streamed {
    const NAME: &str = Visit::NAME;
    type Command = Move;

    fn settings(settings: &mut Settings) {
        Visit::settings(settings);
        settings.map_navigation = Some(Default::default());
        if let Some(options) = OPTIONS.get() {
            settings.piece_detail = options.geometry.detail;
            settings.cull_rooms = options.rooms != Some(false);
            settings.map_occlusion = options.depth;
        }
    }
    fn new(start: &mut Start) -> Result<Self> {
        let map = start.map("plain")?;
        let player =
            map.world.find("player").ok_or_else(|| Fault::new("missing player").fix("check the permanent scene"))?;
        Ok(Self { map, player, physics: Physics::new(), navigation: Navigation::default(), changes: [0, 0] })
    }
    fn map(&self) -> Option<&Map> {
        Some(&self.map)
    }
    fn map_mut(&mut self) -> Option<&mut Map> {
        Some(&mut self.map)
    }
    fn step(&mut self, step: &mut Step<Move>) {
        self.changes = [0, 0];
        for batch in step.cell_batches() {
            self.changes[usize::from(!batch.arriving)] += 1;
        }
        advance(&mut self.map.world, self.player, &mut self.navigation, &mut self.physics, step);
    }
}

fn advance(
    world: &mut World,
    player: Entity,
    navigation: &mut Navigation,
    physics: &mut Physics,
    step: &mut Step<Move>,
) {
    for command in step.commands {
        world.with(player, command.pose);
        if command.cut {
            step.cut(player);
        }
    }
    step.navigate(world, navigation, physics);
    step.physics(world, physics);
}

const USAGE: &str = "world_walk plain|town [--map] [--rooms|--no-rooms] [--no-depth] [--every TICKS] [--detail TICK,TICK,...] [--pictures FOLDER] [--until TICK|--ticks COUNT] [--hashes FILE [--delay]] [--hall MODE] [--scan MODE] [--focus hall|scan|approach] [--piece-detail shaded|pixel|half|original] [--paced|--hz RATE] [--window --frame-log FILE [--window-size WIDTHxHEIGHT]] [--write FILE] [--against FILE] [--crossings COUNT] [--edits COUNT] [--reload COUNT]";

struct Options {
    kind: Kind,
    geometry: geometry::Study,
    map: bool,
    rooms: Option<bool>,
    depth: bool,
    hashes: Option<PathBuf>,
    delay: bool,
    hz: Option<u32>,
    frame_log: Option<PathBuf>,
    window_points: Option<[u32; 2]>,
    write: Option<PathBuf>,
    against: Option<Value>,
    crossings: u32,
    edits: u32,
    reload: u32,
    every: u32,
    detail: Vec<u32>,
    pictures: Option<PathBuf>,
    until: u32,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let bad = || Fault::new("invalid walk arguments").fix(USAGE);
        let number = |s: &str| s.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(bad);
        let kind = match args.next().as_deref() {
            Some("plain") => Kind::Plain,
            Some("town") => Kind::Town,
            _ => return Err(bad()),
        };
        let mut options = Self {
            kind,
            geometry: geometry::Study::default(),
            map: false,
            rooms: None,
            depth: true,
            hashes: None,
            delay: false,
            hz: None,
            frame_log: None,
            window_points: None,
            write: None,
            against: None,
            crossings: 0,
            edits: 0,
            reload: 0,
            every: HZ,
            detail: Vec::new(),
            pictures: None,
            until: u32::MAX,
        };
        let mut window = false;
        let mut every = None;
        while let Some(flag) = args.next() {
            if flag == "--map" {
                options.map = true;
                continue;
            }
            if flag == "--no-depth" {
                options.depth = false;
                continue;
            }
            if flag == "--delay" {
                options.delay = true;
                continue;
            }
            if flag == "--window" {
                window = true;
                continue;
            }
            if flag == "--paced" && options.hz.is_none() {
                options.hz = Some(HZ);
                continue;
            }
            if matches!(flag.as_str(), "--rooms" | "--no-rooms") {
                if options.rooms.replace(flag == "--rooms").is_some() {
                    return Err(bad());
                }
                continue;
            }
            let value = args.next().ok_or_else(bad)?;
            match flag.as_str() {
                "--hall" => options.geometry.hall = value.parse()?,
                "--scan" => options.geometry.scan = value.parse()?,
                "--focus" => options.geometry.focus = Some(value.parse()?),
                "--piece-detail" => {
                    options.geometry.detail = match value.as_str() {
                        "shaded" => PieceDetail::Shaded,
                        "pixel" => PieceDetail::Pixel,
                        "half" => PieceDetail::HalfPixel,
                        "original" => PieceDetail::Original,
                        _ => return Err(bad()),
                    }
                }
                "--hashes" => options.hashes = Some(PathBuf::from(value)),
                "--hz" if options.hz.is_none() => options.hz = Some(number(&value)?),
                "--every" if every.is_none() => every = Some(number(&value)?),
                "--frame-log" if options.frame_log.is_none() => options.frame_log = Some(value.into()),
                "--window-size" if options.window_points.is_none() => {
                    let (width, height) = value.split_once('x').ok_or_else(bad)?;
                    let points = [number(width)?, number(height)?];
                    if points.iter().any(|&n| n > 16_384) {
                        return Err(Fault::new("the requested window is too large")
                            .fix("choose a window no larger than 16384 points on either side"));
                    }
                    options.window_points = Some(points);
                }
                "--write" if options.write.is_none() => options.write = Some(value.into()),
                "--against" if options.against.is_none() => options.against = Some(report::read(Path::new(&value))?),
                "--crossings" => options.crossings = number(&value)?,
                "--edits" => options.edits = number(&value)?,
                "--reload" => options.reload = number(&value)?,
                "--detail" => options.detail = value.split(',').map(number).collect::<Result<Vec<_>>>()?,
                "--pictures" => options.pictures = Some(PathBuf::from(value)),
                "--until" | "--ticks" if options.until == u32::MAX => options.until = number(&value)?,
                _ => return Err(bad()),
            }
        }
        if window != options.frame_log.is_some() {
            return Err(Fault::new("a window walk needs its submission log")
                .fix("give both --window and --frame-log FILE, or omit both for exact pictures"));
        }
        options.every = every.unwrap_or(if window { 1 } else { HZ });
        if window {
            if options.hz.is_some_and(|hz| hz != HZ) || options.every != 1 {
                return Err(Fault::new("the window draws at the display rate with 60 simulation ticks per second")
                    .fix("omit --every and --hz or use --hz 60 --every 1"));
            }
            options.hz = Some(HZ);
            // A request larger than the desktop can be resized differently on each run.
            options.window_points.get_or_insert(WINDOW_POINTS);
        } else if options.window_points.is_some() {
            return Err(Fault::new("--window-size needs a window")
                .fix("add --window --frame-log FILE or omit --window-size for exact pictures"));
        }
        if window || options.write.is_some() || options.against.is_some() {
            if !options.timing() {
                return Err(Fault::new("a capture, edit or state trace would disturb the timing comparison")
                    .fix("use --window, --write or --against on a separate walk"));
            }
            if let Some(file) = &options.write
                && Some(file) == options.frame_log.as_ref()
            {
                return Err(Fault::new("two outputs share a file").fix("give --write its own file"));
            }
        }
        options.geometry.check(options.kind, options.map)?;
        if options.geometry.focus.is_some() {
            options.every = 1;
            if options.pictures.is_some() && options.detail.is_empty() {
                options.detail = (1..=options.geometry.poses().min(options.until)).collect();
            }
        }
        if options.rooms.is_some() && (!options.map || options.geometry.focus.is_some()) {
            return Err(Fault::new("room comparison needs a walk with houses").fix("use --map without --focus"));
        }
        if options.delay && options.hashes.is_none() {
            return Err(Fault::new("the delay would affect timings").fix("use --delay only with --hashes"));
        }
        if options.hashes.is_some() && (!options.detail.is_empty() || options.pictures.is_some()) {
            return Err(Fault::new("a state trace draws no pictures").fix("use --detail in a separate run"));
        }
        proof::validate(&options)?;
        Ok(options)
    }

    fn size(&self) -> [u32; 2] {
        self.window_points.unwrap_or(SIZE)
    }

    /// Record the request in points for a window. Only the log knows its physical size.
    fn description(&self) -> Value {
        let mut row = json!({
            "world":self.kind.name(), "map":self.map, "seed":SEED, "every":self.every,
            "models":self.geometry.description(), "rooms":self.rooms, "depth":self.map && self.depth,
            "window":self.frame_log.is_some(),
        });
        if let Some(points) = self.window_points {
            row["window_points"] = json!(points);
        } else {
            row["size"] = json!(SIZE);
        }
        row
    }

    fn picture(&self, tick: u32, end: bool) -> bool {
        tick.is_multiple_of(self.every) || end || tick == 1 || tick == self.until
    }

    fn timing(&self) -> bool {
        self.hashes.is_none()
            && self.pictures.is_none()
            && self.detail.is_empty()
            && self.edits == 0
            && self.reload == 0
            && self.geometry.focus.is_none()
    }
}

/// Resident bytes, sampled away from the timers. Absent when ps cannot tell them.
fn rss() -> Option<u64> {
    let output =
        std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
    let kib: u64 = std::str::from_utf8(&output.stdout).ok()?.trim().parse().ok()?;
    kib.checked_mul(1024)
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1e3
}

fn check(play: &Play<impl Game>) -> Result {
    let messages = play.log();
    if let Some(error) = messages.iter().find(|line| line.starts_with("error:")) {
        return Err(Fault::new(error).fix("check the world and its generated models"));
    }
    for message in messages.iter().take(3) {
        eprintln!("{message}");
    }
    Ok(())
}

fn walk(play: &mut Play<impl Route>, legs: &[Leg], options: &Options) -> Result {
    let mut changes = proof::Changes::default();
    let mut report = report::Report::default();
    let clock = Instant::now();
    let mut since = play.tick().next();
    let mut tick = 0;
    for (index, leg) in legs.iter().enumerate() {
        let mut steps = Vec::new();
        let first = tick + 1;
        let leg_start = Instant::now();
        for i in 1..=leg.ticks {
            if let Some(hz) = options.hz {
                let due = std::time::Duration::from_secs_f64(f64::from(tick) / f64::from(hz));
                if let Some(remaining) = due.checked_sub(clock.elapsed()) {
                    std::thread::sleep(remaining);
                }
            }
            tick += 1;
            play.send(Move::along(leg, i));
            let start = Instant::now();
            play.step(1);
            let step_ms = ms(start);
            if tick == 1 || tick == options.until || (index + 1 == legs.len() && i == leg.ticks) {
                report.deadline(tick, start - clock);
            }
            steps.push(step_ms);
            let [arrivals, departures] = play.game().changed();
            report.step(step_ms, arrivals + departures > 0);
            if options.edits > 0 && (tick == 1 || arrivals > 0) {
                changes.edit(play, options.edits as usize)?;
            }
            if options.map && (i.is_multiple_of(HZ) || i == leg.ticks || tick == options.until) {
                report.waits += proof::waits(play, since);
                since = play.tick().next();
            }
            if arrivals + departures > 0 {
                println!(
                    "{}",
                    json!({"tick":tick, "scheduled_ms":step_ms, "arrivals":arrivals,"departures":departures})
                );
            }
            let focus = options.geometry.focus.is_some();
            if options.picture(tick, i == leg.ticks) {
                // Read indirect counts after the timers stop. The ordinary
                // timing run avoids the extra readback between pictures.
                let capture = options.pictures.as_ref().filter(|_| options.detail.is_empty());
                let frame = play.time_picture(focus || capture.is_some(), false)?;
                report.picture(&frame)?;
                println!("{}", json!({"tick":tick, "frame":frame}));
                if let Some(folder) = capture {
                    play.shot(folder.join(format!("{}-{tick:05}.png", options.kind.name())))?;
                }
            }
            if options.detail.contains(&tick) {
                if !focus {
                    let detail = play.time_picture(true, true)?;
                    println!("{}", json!({"tick":tick, "detail":detail}));
                }
                if let Some(folder) = &options.pictures {
                    play.shot(folder.join(format!("{}-{tick:05}.png", options.kind.name())))?;
                }
            }
            if tick == options.until {
                break;
            }
        }
        println!(
            "{}",
            json!({
                "leg":index, "action":leg.action.name(), "door":leg.action.door(),
                "first":first, "last":tick, "step_ms":steps, "leg_ms":ms(leg_start), "rss":rss()
            })
        );
        if tick == options.until {
            break;
        }
    }
    if play.tick().0 != SETTLE + u64::from(tick) {
        return Err(Fault::new("the game stopped during the walk").fix("check the game log"));
    }
    check(play)?;
    let save = play.save_bytes();
    let hash = play.hash();
    if options.edits > 0 {
        changes.verify(play, options.edits as usize, &save, hash)?;
    }
    println!("{}", json!({"ticks":tick, "save_bytes":save.len(), "hash":hash}));
    if options.timing() {
        report.finish(options, tick, hash)?;
    }
    Ok(())
}

/// A separate run so hashing the state never changes the time available to a worker.
fn trace(play: &mut Play<impl Game<Command = Move>>, legs: &[Leg], options: &Options, file: &Path) -> Result {
    let mut output = BufWriter::new(std::fs::File::create(file)?);
    let mut random = Random::new(SEED);
    let mut one = |movement: Option<Move>| -> Result {
        if options.delay && play.tick().0.is_multiple_of(31) {
            let delay = random.whole(1, 7) as u64;
            drop(agentengine_core::jobs::Pending::loading(play.tick(), move || {
                std::thread::sleep(std::time::Duration::from_millis(delay))
            }));
        }
        if let Some(movement) = movement {
            play.send(movement);
        }
        let next = play.tick().next();
        play.step(1);
        if play.tick() != next {
            check(play)?;
            return Err(Fault::new("the game stopped during the trace").fix("check the game log"));
        }
        output.write_all(&play.hash().to_le_bytes())?;
        Ok(())
    };
    for _ in 0..SETTLE {
        one(None)?;
    }
    let mut tick = 0;
    'route: for leg in legs {
        for i in 1..=leg.ticks {
            one(Some(Move::along(leg, i)))?;
            tick += 1;
            if tick == options.until {
                break 'route;
            }
        }
    }
    output.flush()?;
    check(play)?;
    println!("{}", json!({"hashes":play.tick().0, "hash":play.hash()}));
    Ok(())
}

fn main() -> Result {
    if std::env::args().nth(1).as_deref() == Some("--help") {
        println!(
            "{USAGE}\nAdvance every tick. Draw every second by default and at leg ends.\n\
             Detail draws again for counts and a visibility estimate.\n\
             --pictures saves those poses, or all samples, with indirect triangle counts.\n\
             --rooms and --no-rooms mark the same interiors and switch room clipping on and off.\n\
             --no-depth disables the current camera's small occlusion map.\n\
             The first route tick is 1 after {SETTLE} setup ticks.\n\
             Use --map to stream, or --hashes to write one little-endian u64 per tick without drawing.\n\
             --delay adds variable sleeps to the worker pool during a state trace.\n\
             Town models take --hall and --scan with full, default, halves or pieces (pieces needs --map).\n\
             --focus keeps one model and its ground for 100 views, or 60 for the slow approach to the scan.\n\
             --piece-detail sets the error budget for pieces in the camera and shadow maps.\n\
             --hz RATE paces tick starts. --paced is --hz 60. --every 1 draws every tick.\n\
             --ticks COUNT (or --until TICK) stops after this many route ticks, excluding setup.\n\
             --window --frame-log FILE plays the same commands in a window and estimates missed refreshes.\n\
             --window-size WIDTHxHEIGHT requests a window in points (default 1280x720). Exact pictures are 1920x1080 pixels.\n\
             --write FILE saves a timing summary. --against FILE compares at matching processor rates.\n\
             --crossings repeats the longest plain sprint.\n\
             --edits recolors distinct cell entities and checks the save. --reload measures a live file edit."
        );
        return Ok(());
    }
    let options = Options::parse(std::env::args().skip(1))?;
    for file in options.write.iter().chain(&options.frame_log) {
        if file.exists() {
            return Err(Fault::new("the output already exists")
                .at(file.display().to_string(), 0)
                .fix("give --write and --frame-log new file names"));
        }
    }
    let options = OPTIONS.get_or_init(|| options);
    let mut fixture = fixture::generate(options.kind, SEED, !options.map);
    options.geometry.prepare(&mut fixture);
    if options.rooms.is_some() {
        let house = fixture.assets.get_mut("prefabs/house.toml").unwrap();
        *house = house.replace("[parts.door]", "[parts.door]\nopening = { size = [2.1, 2.5] }");
        fixture
            .assets
            .get_mut("prefabs/rooms.toml")
            .unwrap()
            .push_str("\n[parts.sight]\nat = [0, 1.65, -7]\nroom = { size = [10.2, 3.7, 14.5], level = 0 }\n");
    }
    proof::prepare(&mut fixture, options)?;
    let total: u32 = fixture.walk.iter().map(|leg| leg.ticks).sum();
    report::check_route(options, total.min(options.until))?;
    if options.detail.iter().any(|t| *t > total.min(options.until)) {
        return Err(Fault::new("detail tick lies outside the walk").fix("choose a tick on the measured route"));
    }
    let folder = tempfile::tempdir()?;
    fixture.write(&folder.path().join("assets"))?;
    if options.map {
        run::<Streamed>(folder.path(), &fixture.walk, options)
    } else {
        run::<Visit>(folder.path(), &fixture.walk, options)
    }
}

fn run<G: Route>(folder: &Path, legs: &[Leg], options: &Options) -> Result {
    let name = options.kind.name();
    let scene = if options.map { name.to_owned() } else { format!("{name}-all") };
    let start = Instant::now();
    let play = Play::<G>::in_folder(folder, SEED, Some(&scene))?;
    if options.reload > 0 {
        return proof::reload(play, folder, options);
    }
    let mut play = play.as_player();
    if let Some(file) = &options.hashes {
        return trace(&mut play, legs, options, file);
    }
    let load = ms(start);
    let mut header = options.description();
    header["hz"] = HZ.into();
    header["pace_hz"] = options.hz.into();
    header["load_ms"] = load.into();
    header["entities"] = play.game().world().map(World::len).into();
    header["rss"] = rss().into();
    println!("{header}");
    if let Some(file) = &options.frame_log {
        let mut commands = vec![Vec::new(); SETTLE as usize];
        let route = legs.iter().flat_map(|leg| (1..=leg.ticks).map(move |i| vec![Move::along(leg, i)]));
        commands.extend(route.take(options.until as usize));
        let ticks = (commands.len() - SETTLE as usize) as u32;
        let hash = play.time_window(file, commands)?;
        return report::Report::window(file)?.finish(options, ticks, hash);
    }
    let start = Instant::now();
    play.step(1);
    let initial = ms(start);
    println!("{}", json!({"first_step_ms":initial, "rss":rss()}));
    check(&play)?;
    play.step(SETTLE - 1);
    let first = play.time_picture(false, false)?;
    println!("{}", json!({"first_picture":first, "rss":rss()}));
    check(&play)?;
    let warm = play.time_picture(true, false)?;
    println!("{}", json!({"warm":warm, "rss":rss()}));
    if options.geometry.focus.is_some() && options.pictures.is_none() {
        // Bring the device up to sustained speed after cooking. Picture
        // comparisons run separately, with no timing decisions from them.
        for _ in 0..120 {
            play.time_picture(false, false)?;
        }
    }
    walk(&mut play, legs, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_and_counting_leave_the_tick_and_the_game_unchanged() -> Result {
        let folder = tempfile::tempdir()?;
        let scenes = folder.path().join("assets/scenes");
        std::fs::create_dir_all(&scenes)?;
        std::fs::write(
            scenes.join("plain-all.toml"),
            r#"
[entities.player]
at = [0, 0, 0]
camera.fov = 65
camera.far = 10
[entities.near]
at = [0, 0, -3]
mesh.box.size = [2, 2, 0.1]
[entities.far]
at = [0, 0, -8]
mesh.box.size = [1, 1, 1]
[entities.beyond]
at = [0, 0, -12]
mesh.box.size = [2, 2, 1]
"#,
        )?;
        let mut play = Play::<Visit>::in_folder(folder.path(), SEED, None)?.as_player();
        play.step(1);
        let before = (play.tick(), play.save_bytes());
        let detail = play.time_picture(true, true)?;
        assert!(!detail["cpu_ms"].as_array().unwrap().is_empty());
        assert_eq!(detail["coverage"]["hidden_items"], 1);
        assert_eq!(detail["coverage"]["items"], 2);
        assert_eq!(detail["drawn"]["triangle_counts"], "including_assemblies");
        let regular = play.time_picture(false, false)?;
        assert!(regular.get("coverage").is_none() && regular.get("cpu_ms").is_none());
        let image = play.pixels()?;
        assert_eq!([image.width, image.height], SIZE);
        assert!(play.log_since(play.tick().next()).is_empty());
        assert_eq!((play.tick(), play.save_bytes()), before);
        play.step(1);
        assert_ne!(play.tick(), before.0);
        play.load_bytes(&before.1)?;
        assert_eq!((play.tick(), play.save_bytes()), before);
        Ok(())
    }

    #[test]
    fn repeated_crossings_return_to_the_same_pose_and_leave_the_first_cell_in_place() -> Result {
        let args = |s: &str| Options::parse(s.split_whitespace().map(str::to_owned));
        let options = args("plain --map --crossings 20")?;
        let mut world = fixture::generate(Kind::Plain, SEED, false);
        proof::prepare(&mut world, &options)?;
        assert_eq!(world.walk.len(), 20);
        assert!(world.walk.iter().all(|l| l.action == Action::Sprint && l.ticks == 19_800));
        assert!(world.walk.windows(2).all(|p| p[0].to == p[1].from && p[0].yaw == -p[1].yaw));
        assert!(world.assets["scenes/plain-always.toml"].contains("at = [-1980, 1.6, 125]"));
        assert_eq!(world.walk[9], world.walk[19]);
        assert!(args("town --map --crossings 3").is_err());
        assert!(args("plain --edits 1").is_err());
        assert!(args("plain --reload 1 --paced").is_err());
        assert!(args("town --map --paced --hashes out").is_err());
        Ok(())
    }

    #[test]
    fn every_leg_end_including_the_teleport_is_drawn_on_the_same_tick() {
        for (name, ticks) in [("plain", 50_701), ("town", 24_881)] {
            let options = Options::parse([name.to_owned()].into_iter()).unwrap();
            let mut tick = 0;
            let mut visits = 0;
            let mut cuts = 0;
            for leg in fixture::generate(options.kind, SEED, true).walk {
                tick += leg.ticks;
                assert!(options.picture(tick, true));
                assert_eq!(leg.pose(leg.ticks).position, leg.to);
                visits += usize::from(matches!(leg.action, Action::Enter(_)));
                cuts += usize::from(leg.action == Action::Teleport);
            }
            assert_eq!((tick, visits, cuts), (ticks, 20, 1));
        }
    }

    #[test]
    fn approach_saves_sixty_poses_at_walking_speed() -> Result {
        let args =
            ["town", "--map", "--focus", "approach", "--scan", "pieces", "--piece-detail", "half", "--pictures", "out"];
        let options = Options::parse(args.map(str::to_owned).into_iter())?;
        assert_eq!(options.geometry.detail, PieceDetail::HalfPixel);
        assert_eq!(options.detail, (1..=60).collect::<Vec<_>>());
        let mut fixtures = fixture::generate(Kind::Town, SEED, false);
        options.geometry.prepare(&mut fixtures);
        assert_eq!(fixtures.walk[0].ticks, 60);
        assert_eq!(fixtures.models[0].file(), "models/scan.glb");
        assert!((fixtures.walk[0].pose(30).position.z + 0.47).abs() < 1e-5);
        Ok(())
    }

    #[test]
    fn each_comparison_keeps_just_the_selected_cell_and_its_hundred_poses() -> Result {
        for name in ["hall", "scan"] {
            let rule = format!("--{name}");
            let options =
                Options::parse(["town", "--map", "--focus", name, &rule, "pieces"].map(str::to_owned).into_iter())?;
            let mut fixtures = fixture::generate(Kind::Town, SEED, false);
            options.geometry.prepare(&mut fixtures);
            assert_eq!(fixtures.walk.len(), 1);
            assert_eq!(fixtures.walk[0].ticks, 100);
            assert_eq!(fixtures.models.len(), 1);
            assert_eq!(fixtures.models[0].file(), format!("models/{name}.glb"));
            assert!(fixtures.assets["assets.toml"].contains("pieces = true"));
            assert_eq!(fixtures.assets.keys().filter(|k| k.starts_with("scenes/town/")).count(), 1);
            assert!((1..=100).all(|t| options.picture(t, false)));
        }
        Ok(())
    }
}
