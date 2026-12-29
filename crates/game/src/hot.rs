//! Where the time of ticks or pictures goes, as text for whoever has no window to look at. Another thread looks many
//! times a second where this one is, and each look weighs what the thread has run since the one before, so other
//! programs on the computer change nothing. The threads that share a large step of the physics are looked at too. How often it did not run is told beside that, and why. `atos` of the system knows the names and the lines.
use crate::game::Game;
use crate::host::{Host, known, size};
use crate::work::WARM;
use agentengine_core::{Fault, Result, jobs};
use agentengine_platform::{Helper, Sample, Samples, sample};
use agentengine_reflect::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{ErrorKind, Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// So many ticks or pictures come after each return to the state.
const TICKS: u64 = 100;
const PICTURES: u64 = 10;
/// How many lines each list has.
const OWN: usize = 16;
const WITH_CALLS: usize = 18;
/// How long the tool may take that knows the names.
const NAMES: Duration = Duration::from_secs(30);
/// With fewer looks a share of a few percent is chance.
const FEW: usize = 200;

impl<G: Game> Host<G> {
    /// `{"of": "tick", "seconds": 2, "size": [1920, 1080]}`, or `of` a `picture`. The answer is some forty lines of text.
    pub(crate) fn hot_verb(&mut self, args: &Value) -> Result<Value> {
        known(args, "hot", &["of", "seconds", "size"])?;
        let is_picture = match args["of"].as_str() {
            None if args["of"].is_null() => false,
            Some("tick") => false,
            Some("picture") => true,
            _ => return Err(Fault::new(format!("`of` is no {}", args["of"])).fix("use `tick` or `picture`")),
        };
        let seconds = match &args["seconds"] {
            Value::Null => 2.,
            value => value
                .as_f64()
                .filter(|value| (0.1..=60.).contains(value))
                .ok_or_else(|| Fault::new(format!("`seconds` is {value}")).fix("use a number from 0.1 to 60"))?,
        };
        if is_picture {
            self.can_draw()?;
        }
        let size = size(args)?.unwrap_or(self.size);
        let long = Duration::from_secs_f64(seconds);
        let helpers: Vec<_> = jobs::each_of_team(Helper::here).into_iter().flatten().collect();
        let (count, samples) = self.as_played(|host, live| {
            if is_picture {
                // The first ones compile shaders, which can take longer than all looks.
                for _ in 0..WARM {
                    host.one_tick()?;
                    host.one_picture(size)?;
                    host.drawn_in()?;
                }
            }
            let (done, samples) = sample(long * 2, &helpers, |switch| -> Result<usize> {
                let (began, mut count) = (Instant::now(), 0);
                while count == 0 || began.elapsed() < long {
                    host.again(live)?;
                    // The first ones make what the later ones use.
                    for i in 0..if is_picture { PICTURES } else { TICKS } {
                        switch.set(!is_picture && i >= WARM);
                        host.one_tick()?;
                        if is_picture {
                            switch.set(i >= WARM);
                            host.one_picture(size)?;
                            switch.set(false);
                            host.drawn_in()?;
                        }
                        count += usize::from(i >= WARM);
                    }
                    switch.set(false);
                }
                Ok(count)
            });
            Ok((done?, samples))
        })?;
        let Some(samples) = samples else {
            return Err(Fault::new("this system has no samples of a running program")
                .fix("only a Mac with an arm64 processor has them; `film` and `pace` tell times everywhere"));
        };
        let what = if is_picture { "picture" } else { "tick" };
        let game = std::any::type_name::<G>();
        Ok(told(&samples, &names(&samples, &crate_of(game))?, count, what).into())
    }
}

/// Where an address lies. Several functions can lie in each other there, see `of_code`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Place {
    /// Of the function that was called, without the types it was made for.
    name: String,
    /// In the innermost code there that is of the game or the engine, if the program knows its lines. With
    /// `--profile measure` only the crates have them that depend on the type of the game, with `--release` all.
    line: Option<String>,
    /// Whether the function itself is such code.
    is_ours: bool,
    is_system: bool,
}

/// Every address that the samples know. What returns to an address has called something just before it.
fn addresses(one: &Sample) -> impl Iterator<Item = u64> {
    [one.at, one.link.saturating_sub(4)].into_iter().chain(one.frames.iter().map(|back| back.saturating_sub(4)))
}

fn names(samples: &Samples, game: &str) -> Result<HashMap<u64, Place>> {
    let all: BTreeSet<u64> = samples.all.iter().chain(&samples.helpers).flat_map(addresses).collect();
    let mut found = HashMap::new();
    let (mut own, mut system) = (Vec::new(), Vec::new());
    for address in all {
        match samples.of_system(address) {
            Some(name) => system.push((address, name)),
            None => own.push(address),
        }
    }
    let list: String = system.iter().map(|(_, name)| format!("{name}\n")).collect();
    let text = tool(&mut Command::new("c++filt"), &list)?;
    found.extend(system.iter().zip(text.lines()).map(|((address, _), name)| {
        let name = name.split('(').next().unwrap_or_default().chars().take(50).collect();
        (*address, Place { name, is_system: true, ..Place::default() })
    }));
    let list: String = own.iter().map(|address| format!("{address:#x}\n")).collect();
    let program = std::env::current_exe()?;
    let text = tool(
        Command::new("atos")
            .arg("-o")
            .arg(program)
            .args(["-arch", "arm64", "-i", "-fullPath", "-l"])
            .arg(format!("{:#x}", samples.base)),
        &list,
    )?;
    let text = tool(&mut Command::new("c++filt"), &text)?;
    // An empty line follows each address.
    found.extend(own.into_iter().zip(text.split("\n\n").map(|text| of_code(text, game))));
    Ok(found)
}

/// Give a tool this text and take what it writes. It is ended if it hangs.
fn tool(command: &mut Command, input: &str) -> Result<String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let mut run = || -> std::io::Result<String> {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let (stdin, stdout, input) = (child.stdin.take(), child.stdout.take(), input.to_owned());
        // It ends early if the tool does.
        std::thread::spawn(move || stdin.map(|mut pipe| pipe.write_all(input.as_bytes())));
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let read = stdout.map_or(Ok(0), |mut pipe| pipe.read_to_string(&mut text));
            let _ = send.send(read.map(|_| text));
        });
        let text = receive.recv_timeout(NAMES).unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()));
        let _ = child.kill();
        child.wait()?;
        text
    };
    run().map_err(|e| Fault::new(format!("`{name}`: {e}")).fix("`xcode-select --install` brings it"))
}

/// What `atos` says about one address: a line for each function that lies there, the innermost first, such as
/// `NAME (in PROGRAM) (FILE:LINE)`.
fn of_code(text: &str, game: &str) -> Place {
    let parts = |line: &str| -> (String, Option<String>) {
        let (name, rest) = line.rsplit_once(" (in ").unwrap_or((line, ""));
        let file = rest.split_once(") (").and_then(|(_, file)| file.strip_suffix(')'));
        (name.to_owned(), file.map(str::to_owned))
    };
    let all: Vec<_> = text.lines().filter(|line| !line.is_empty()).map(parts).collect();
    let is_ours = |file: &str| !["/.cargo/registry/", "/library/", "/rustc/"].iter().any(|other| file.contains(other));
    let line = all.iter().filter_map(|(_, file)| file.as_deref()).find(|file| is_ours(file)).map(|file| {
        // The crate and the file in it.
        let parts: Vec<_> = file.split('/').collect();
        parts[parts.len().saturating_sub(3)..].join("/")
    });
    let Some((name, file)) = all.last() else { return Place::default() };
    // Without lines the name of its crate has to tell it. Those of a game often begin alike.
    let of = crate_of(&plain(name));
    let is_ours = file.as_deref().map_or(of.starts_with("agentengine") || of.starts_with(game), is_ours);
    Place { name: plain(name), line, is_ours, is_system: false }
}

/// The path of a function without the types that it was made for: `<a::B<c::D> as e::F>::go::<u32>` is `a::B::go`.
fn plain(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name.trim();
    if let Some(inner) = rest.strip_prefix('<')
        && let Some(end) = closing(inner)
    {
        let own = &inner[..end];
        let own = outside(own, " as ").map_or(own, |at| &own[..at]);
        let own = own.trim_start_matches(['&', '*']);
        out = plain(["mut ", "dyn ", "const "].iter().fold(own, |own, word| own.strip_prefix(word).unwrap_or(own)));
        rest = &inner[end + 1..];
    }
    while let Some(begin) = rest.find('<') {
        out += rest[..begin].trim_end_matches("::");
        let Some(end) = closing(&rest[begin + 1..]) else { return out };
        rest = &rest[begin + end + 2..];
    }
    out + rest
}
/// Where the bracket ends whose inside this begins with. An arrow has none.
fn closing(text: &str) -> Option<usize> {
    let mut open = 1;
    for (i, c) in text.char_indices() {
        match c {
            '<' => open += 1,
            '>' if !text[..i].ends_with('-') => open -= 1,
            _ => {}
        }
        if open == 0 {
            return Some(i);
        }
    }
    None
}
/// Where `word` stands outside of all brackets.
fn outside(text: &str, word: &str) -> Option<usize> {
    text.match_indices(word).map(|(at, _)| at).find(|at| {
        let count = |c| text[..*at].matches(c).count();
        count('<') + text[..*at].matches("->").count() == count('>')
    })
}
fn crate_of(name: &str) -> String {
    let name = name.trim_start_matches(['<', '&', '*', '(', '[']);
    name.split("::").next().filter(|_| name.contains("::")).unwrap_or("other").to_owned()
}

/// Whether a thread of Rayon was given something. If not, it turned around in search of work.
fn is_given(stack: &[&Place]) -> bool {
    stack.iter().any(|place| place.name.starts_with("rayon_core::job::") && place.name.ends_with("::execute"))
}

/// The report. `count` is how many ticks or pictures there were.
fn told(samples: &Samples, names: &HashMap<u64, Place>, count: usize, what: &str) -> String {
    let nowhere = Place::default();
    let stack = |one| -> Vec<&Place> { addresses(one).map(|at| names.get(&at).unwrap_or(&nowhere)).collect() };
    let helpers: Vec<_> = samples.helpers.iter().filter(|one| is_given(&stack(one))).collect();
    let sum = |all: &[&Sample]| all.iter().map(|one| one.instructions).sum::<u64>();
    let here: Vec<_> = samples.all.iter().collect();
    let (seen, helped) = (sum(&here), sum(&helpers));
    let total = seen + helped;
    let part = |sum: u64| sum as f64 / total.max(1) as f64 * 100.;
    let (mut crates, mut own, mut with) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for one in here.iter().chain(&helpers) {
        let mut stack = stack(one);
        // The link leads to the caller only if the function has no frame. Otherwise it lies in the function itself, or is
        // what the first frame says too.
        let is_known = |i: usize| stack.get(i).is_some_and(|other| other.name == stack[1].name);
        if is_known(0) || is_known(2) {
            stack.remove(1);
        }
        let leaf = stack[0];
        let ours = stack.iter().find(|place| place.is_ours);
        let line = ours.and_then(|place| place.line.as_deref()).unwrap_or_default();
        let name = match ours {
            Some(ours) if !leaf.is_ours => format!("{}, for {}", leaf.name, ours.name),
            _ => leaf.name.clone(),
        };
        let owner = if leaf.is_system { "system".to_owned() } else { crate_of(&leaf.name) };
        *crates.entry(owner).or_insert(0) += one.instructions;
        let (sum, lines) = own.entry(name).or_insert_with(|| (0, BTreeMap::new()));
        *sum += one.instructions;
        *lines.entry(line).or_insert(0) += one.instructions;
        let mut seen = BTreeSet::new();
        for (depth, place) in stack.iter().enumerate().filter(|(_, place)| place.is_ours) {
            // What calls itself is there several times.
            if seen.insert(&place.name) {
                let (sum, depths) = with.entry(&place.name).or_insert((0, 0));
                (*sum, *depths) = (*sum + one.instructions, *depths + depth);
            }
        }
    }
    let looks = samples.all.len();
    let all = samples.own;
    let ran = all.ran.as_secs_f64() / all.time.as_secs_f64().max(1e-9) * 100.;
    let waited = samples.waited as f64 / samples.looks.max(1) as f64 * 100.;
    let mut out = format!(
        "{looks} looks at this thread in {count} {what}s, {:.0} thousand instructions each. It ran in {ran:.0} % of the \
         time, waited in {waited:.0} %, and in {:.0} % others had the processor.\nThe looks have seen {:.0} % of what it \
         ran{}{}\nby crate: ",
        all.instructions as f64 / count.max(1) as f64 / 1e3,
        (100. - ran - waited).max(0.),
        seen as f64 / all.instructions.max(1) as f64 * 100.,
        match samples.early {
            false => ", and miss what comes after the last one of a stretch.".to_owned(),
            true => {
                // Either there are as many as there can be, or a single round took longer than the time for all.
                let is_full = looks.max(samples.helpers.len()) >= Samples::MOST;
                let other = if is_full { "fewer" } else { "more" };
                format!(
                    ". THEY ENDED BEFORE THE WORK DID, and miss all that came later: ask `hot` with {other} `seconds`"
                )
            }
        },
        match helpers.len() {
            0 => String::new(),
            looks => format!(
                "\n{looks} looks at the threads that share its large steps, {:.0} thousand instructions each {what}: {:.0} \
                 % of all below. Those of waiting for each other count too. They stand alone, not with who has asked.",
                helped as f64 / count.max(1) as f64 / 1e3,
                part(helped)
            ),
        },
    );
    if looks < FEW {
        let few =
            format!("ONLY {looks} LOOKS, so the shares below are rough: ask `hot` with more `seconds`\nby crate: ");
        out = out.replace("by crate: ", &few);
    }
    let mut crates: Vec<_> = crates.into_iter().collect();
    crates.sort_by_key(|(_, sum)| std::cmp::Reverse(*sum));
    let shares = crates.iter().take(10).map(|(name, sum)| format!("{name} {:.0} %", part(*sum)));
    out += &shares.collect::<Vec<_>>().join(", ");
    out += "\nits own work, and the line of ours that asks for most of it:";
    let mut own: Vec<_> = own.into_iter().collect();
    own.sort_by_key(|(_, (sum, _))| std::cmp::Reverse(*sum));
    for (name, (sum, lines)) in own.iter().take(OWN) {
        let line = lines.iter().max_by_key(|(_, sum)| **sum).map_or("", |(line, _)| *line);
        out += &format!("\n{:6.1} %  {}  {line}", part(*sum), short(name));
    }
    out += "\nwith all that it calls:";
    let mut with: Vec<_> = with.into_iter().collect();
    with.sort_by_key(|(_, (sum, depths))| (std::cmp::Reverse(*sum), *depths));
    // Of several that only call each other the innermost is enough.
    with.dedup_by_key(|(_, (sum, _))| *sum);
    // What is always there says nothing.
    let some = with.iter().filter(|(_, (sum, _))| (2. ..98.).contains(&part(*sum)));
    for (name, (sum, _)) in some.take(WITH_CALLS) {
        out += &format!("\n{:6.1} %  {}", part(*sum), short(name));
    }
    out
}
/// The end of a name says more than its beginning.
fn short(name: &str) -> String {
    const MOST: usize = 110;
    let count = name.chars().count();
    if count <= MOST { name.to_owned() } else { format!("..{}", name.chars().skip(count - MOST).collect::<String>()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::*;
    use crate::session::Session;
    use agentengine_platform::Own;

    #[derive(Clone, Reflect)]
    struct Busy(u64);
    #[inline(never)]
    fn the_hot_one(mut sum: u64) -> u64 {
        // It calls nothing, which would have work of its own in a build without optimization.
        let mut i = 0;
        while i < 200_000 {
            sum = (sum ^ i) % 1_000_003 * 31;
            i += 1;
        }
        sum
    }
    impl Game for Busy {
        const NAME: &str = "busy";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self(0))
        }
        fn step(&mut self, _: &mut Step<()>) {
            self.0 = the_hot_one(self.0);
        }
    }

    #[test]
    fn the_hot_function_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = Host::new(Session::<Busy>::new(1, None, folder.path().into()).unwrap());
        let answer = host.other("hot", &json!({"seconds": 0.5})).unwrap();
        if !agentengine_platform::can_test(answer.is_ok()) {
            assert!(answer.unwrap_err().to_string().contains("no samples"));
            return;
        }
        let answer = answer.unwrap();
        let text = answer.as_str().unwrap();
        let first = text.lines().skip_while(|line| !line.starts_with("its own work")).nth(1).unwrap();
        assert!(first.contains("hot::tests::the_hot_one"), "{text}");
        // `atos` has no lines of a program that was built with `--profile measure`.
        assert!(first.contains("src/hot.rs:") || !cfg!(debug_assertions), "{text}");
        assert!(first.trim().split('.').next().unwrap().parse::<u32>().unwrap() > 80, "{text}");
        assert!(text.lines().count() <= 40, "{text}");
        assert_eq!(host.session.tick.0, 0, "it goes on as before");
    }

    /// Boxes that fall on each other, enough for several threads.
    #[cfg(feature = "physics")]
    #[derive(Clone, Reflect)]
    struct Heap {
        world: World,
        physics: Physics,
    }
    #[cfg(feature = "physics")]
    impl Game for Heap {
        const NAME: &str = "heap";
        type Command = ();
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let ground = world.spawn("ground");
            world.with(ground, Transform::at(Vec3::DOWN * 0.5));
            world.with(ground, Collider::cuboid(Vec3::new(90., 1., 90.)));
            for i in 0..1000 {
                let at = Vec3::new((i % 10) as f32 * 1.1, 0.6 + (i / 100) as f32 * 1.2, (i / 10 % 10) as f32 * 1.1);
                let one = world.spawn("");
                let body = Body { can_sleep: false, ..Body::dynamic() };
                world.with(one, Transform::at(at)).with(one, Collider::cuboid(Vec3::ONE)).with(one, body);
            }
            Ok(Self { world, physics: Physics::new() })
        }
        fn step(&mut self, _: &mut Step<()>) {
            self.physics.step(&mut self.world);
        }
    }

    #[cfg(feature = "physics")]
    #[test]
    fn physics_on_several_threads_is_seen_and_counted() {
        let folder = tempfile::tempdir().unwrap();
        let mut host = Host::new(Session::<Heap>::new(1, None, folder.path().into()).unwrap());
        let answer = host.other("hot", &json!({"seconds": 0.5})).unwrap();
        if !agentengine_platform::can_test(answer.is_ok()) {
            return;
        }
        let answer = answer.unwrap();
        let text = answer.as_str().unwrap();
        assert!(text.contains("\nby crate: rapier3d") && text.lines().count() <= 40, "{text}");
        let threads = jobs::each_of_team(|| ()).len();
        assert_eq!(text.contains("looks at the threads that share its large steps"), threads > 0, "{text}");
        // All of it is on one thread there, and the same again.
        let mut count = || {
            let work = host.other("work", &json!({"ticks": 20, "pictures": 0, "again": 3})).unwrap().unwrap();
            work["tick"]["instructions"].as_f64().unwrap()
        };
        let (a, b) = (count(), count());
        assert!(a > 5e6 && (a / b - 1.).abs() < 0.005, "{a} and {b}");
    }

    #[test]
    fn few_looks_are_told() {
        let one = Sample { instructions: 1000, at: 0, link: 0, frames: Vec::new() };
        let of = |looks, early| {
            let ms = Duration::from_millis;
            let own = Own { time: ms(100), ran: ms(80), instructions: 200_000 };
            let samples =
                Samples { all: vec![one.clone(); looks], looks: 200, waited: 30, early, own, ..Samples::default() };
            told(&samples, &HashMap::new(), 10, "tick")
        };
        assert!(of(20, false).contains("ONLY 20 LOOKS") && !of(FEW, false).contains("ONLY"));
        let text = of(100, false);
        assert!(
            text.contains("20 thousand instructions each. It ran in 80 % of the time, waited in 15 %, and in 5 %"),
            "{text}"
        );
        assert!(text.contains("seen 50 % of what it ran, and miss what comes after the last one"), "{text}");
        for (looks, advice) in [(FEW, "more"), (Samples::MOST, "fewer")] {
            let text = of(looks, true);
            assert!(
                text.contains(&format!("BEFORE THE WORK DID, and miss all that came later: ask `hot` with {advice} "))
            );
            assert!(!text.contains("of a stretch"), "{text}");
        }
    }

    #[test]
    fn threads_that_help_count_while_they_have_work() {
        let one = |at, back, instructions| Sample { instructions, at, link: 0, frames: vec![back] };
        // One is given something by Rayon at 104, the other turns around there at 204.
        let helpers = vec![one(10, 104, 30_000), one(20, 204, 500_000), one(10, 104, 30_000)];
        let own = Own { instructions: 40_000, ..Own::default() };
        let samples = Samples { all: vec![one(30, 304, 40_000)], helpers, own, ..Samples::default() };
        let place = |name: &str| Place { name: name.into(), ..Place::default() };
        let names = HashMap::from([
            (10, place("solver::solve")),
            (20, place("rayon_core::sleep::Sleep::look")),
            (30, place("game::step")),
            (100, place("rayon_core::job::StackJob::execute")),
            (200, place("rayon_core::registry::WorkerThread::wait_until_cold")),
            (300, place("game::main")),
        ]);
        let text = told(&samples, &names, 10, "tick");
        assert!(
            text.contains("2 looks at the threads that share its large steps, 6 thousand instructions each tick: 60 %")
        );
        assert!(text.contains("by crate: solver 60 %, game 40 %\n") && text.contains("seen 100 % of"), "{text}");
        assert!(!told(&Samples { helpers: Vec::new(), ..samples }, &names, 10, "tick").contains("large steps"));
    }

    #[test]
    fn names_are_short_and_lines_are_ours() {
        assert_eq!(plain("<a::B<c::D> as e::F<g::H>>::go::<u32, [i::J; 2]>"), "a::B::go");
        assert_eq!(plain("<&mut a::B>::go::<fn(u32) -> c::D>::{closure#0}"), "a::B::go::{closure#0}");
        assert_eq!(plain("core::ptr::drop_glue::<a::B>"), "core::ptr::drop_glue");
        assert_eq!(plain("_platform_memmove"), "_platform_memmove");
        let place = of_code(
            "next<u8> (in game) (/r/library/core/src/iter.rs:3)\n{closure#0} (in game) (/w/game/src/hero.rs:7)\n\
             <game::Hero>::jump (in game) (/w/game/src/main.rs:9)",
            "game",
        );
        let line = Some("game/src/hero.rs:7".to_owned());
        assert_eq!(place, Place { name: "game::Hero::jump".into(), line, is_ours: true, is_system: false });
        let is_ours = |name| of_code(name, "game").is_ours;
        assert!(!is_ours("std::io::read (in game) + 12") && is_ours("game_rules::Score::add (in game) + 12"));
    }
}
