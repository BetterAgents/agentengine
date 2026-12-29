//! Two programs, or the variants of one, compared by what they do and not by how long it takes: `--count`.
use crate::{Copies, Program, Running, STATE};
use agentengine_game::prelude::*;
use std::path::Path;

/// The memory that the camp asks for is counted too.
#[global_allocator]
static ALLOCATOR: agentengine_platform::Counting = agentengine_platform::Counting;

/// New starts of each program. A start puts code and data elsewhere, and the hash maps of the language begin with
/// another number, so the work differs a little.
const STARTS: usize = 5;

/// What is counted: how it is called, and where it stands in the answer of the verb `work`.
const NUMBERS: [(&str, &str, &str); 12] = [
    ("a tick, instructions", "tick", "instructions"),
    ("a tick, allocations", "tick", "allocations"),
    ("a tick, instructions of all threads", "tick", "all_instructions"),
    ("a tick, ms of all threads", "tick", "processor_ms"),
    ("a picture, instructions", "picture", "instructions"),
    ("a picture, allocations", "picture", "allocations"),
    ("a picture, instructions of all threads", "picture", "all_instructions"),
    ("a picture, ms of all threads", "picture", "processor_ms"),
    ("a picture, ms of the graphics card", "picture", "card_ms"),
    ("draw calls", "drawn", "draws"),
    ("triangles", "drawn", "triangles"),
    ("pipelines", "drawn", "pipelines"),
];
pub const TICK: usize = 0;
pub const TICK_ALL: usize = 2;
pub const PICTURE: usize = 4;
pub const PICTURE_ALL: usize = 6;
pub const CARD_MS: usize = 8;

/// The answer of the verb `work`, or the middle of several.
#[derive(Clone, Debug, Default)]
pub struct Counted {
    /// As in [`NUMBERS`]. `None` is what this system does not count.
    pub numbers: [Option<f64>; NUMBERS.len()],
    card: String,
    /// Of the state after the ticks, and of each picture.
    hash: String,
    pictures: Vec<String>,
    steady: bool,
}

impl Counted {
    fn read(all: &Value) -> Self {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        Self {
            numbers: NUMBERS.map(|(_, part, name)| all[part][name].as_f64()),
            card: text(&all["drawn"]["card"]),
            hash: text(&all["hash"]),
            pictures: all["pictures"].as_array().into_iter().flatten().map(text).collect(),
            steady: all["steady"] == true,
        }
    }
    /// One start of a program.
    pub fn of(program: Program, args: &Value) -> Result<Self> {
        let mut game = Running::open(program)?;
        game.ask("step", json!({"count": STATE}))?;
        Ok(Self::read(&ask(&mut game, program, "work", args)?))
    }
    fn is_as(&self, other: &Self) -> bool {
        (&self.hash, &self.pictures) == (&other.hash, &other.pictures)
    }
}

/// Ask a verb that older programs do not know.
fn ask(game: &mut Running, program: Program, verb: &str, args: &Value) -> Result<Value> {
    game.ask(verb, args.clone()).map_err(|fault| {
        if !fault.to_string().contains("unknown verb") {
            return fault;
        }
        // It was built before this verb was there.
        Fault::new(format!("{} is too old: it does not know `{verb}`", program.path.display()))
            .fix("`pace --against FILE` compares how long it takes, and `pace --count --write FILE` keeps a newer one")
    })
}

/// What several starts of one program have counted.
struct Starts(Vec<Counted>);
impl Starts {
    fn sorted(&self, number: usize) -> Vec<f64> {
        let mut all: Vec<f64> = self.0.iter().filter_map(|one| one.numbers[number]).collect();
        all.sort_by(f64::total_cmp);
        all
    }
    /// The middle of each number. The least would be that of a rare start in which the driver has less to do.
    fn middle(&self) -> Counted {
        let first = &self.0[0];
        Counted {
            numbers: std::array::from_fn(|number| self.sorted(number).get(self.0.len() / 2).copied()),
            // If two starts end elsewhere, nothing that is said here holds.
            steady: self.0.iter().all(|one| one.steady && one.is_as(first)),
            ..first.clone()
        }
    }
    /// How far the starts are apart, without the outermost ones, as a part of the middle.
    fn noise(&self, number: usize) -> f64 {
        let all = self.sorted(number);
        let [_, low, .., high, _] = all[..] else { return 0. };
        (high - low) / all[all.len() / 2].max(1e-9)
    }
}

/// Let two programs work at a time. Neither disturbs the counts of the other, and both meet the same load.
fn turns(programs: &[Program]) -> Result<Vec<Starts>> {
    let mut all: Vec<Starts> = programs.iter().map(|_| Starts(Vec::new())).collect();
    let args = json!({"ticks": 100, "pictures": 8, "again": 6, "size": [1920, 1080]});
    let every: Vec<usize> = (0..STARTS).flat_map(|_| 0..programs.len()).collect();
    for pair in every.chunks(2) {
        let done: Vec<_> = std::thread::scope(|scope| {
            let one = |i: usize| {
                let (program, args) = (programs[i], &args);
                scope.spawn(move || Counted::of(program, args))
            };
            let both: Vec<_> = pair.iter().map(|i| one(*i)).collect();
            both.into_iter().map(|one| one.join().expect("it only asks")).collect()
        });
        for (i, one) in pair.iter().zip(done) {
            all[*i].0.push(one?);
        }
    }
    Ok(all)
}

pub fn thousands(number: f64) -> String {
    if number.abs() < 100. {
        return format!("{number:.1}");
    }
    let digits = format!("{:.0}", number.abs());
    let groups: Vec<&str> = digits.as_bytes().rchunks(3).rev().filter_map(|part| str::from_utf8(part).ok()).collect();
    format!("{}{}", if number < 0. { "-" } else { "" }, groups.join(","))
}

fn table(all: &[Starts], scene: Option<&str>) -> String {
    let middle: Vec<Counted> = all.iter().map(Starts::middle).collect();
    let title = format!("{}, {}", middle[0].card, scene.unwrap_or("the camp"));
    let mut out = match middle.len() {
        1 => format!("{title:40}{:>14}{:>9}", "", "noise"),
        _ => format!("{title:40}{:>14}{:>14}{:>10}{:>9}", "before", "now", "more", "noise"),
    };
    for (i, (name, _, unit)) in NUMBERS.into_iter().enumerate() {
        out += &format!("\n{name:40}");
        for one in &middle {
            let number = match one.numbers[i] {
                Some(number) if unit.ends_with("ms") => format!("{number:.3}"),
                Some(number) => thousands(number),
                None => "not available".into(),
            };
            out += &format!("{number:>14}");
        }
        if let [before, now] = &middle[..] {
            let more = before.numbers[i].zip(now.numbers[i]).map(|(before, now)| more(before, now));
            out += &more.map_or(format!("{:>10}", ""), |more| format!("{more:>+8.2} %"));
        }
        let noise = all.iter().map(|one| one.noise(i)).fold(0., f64::max);
        out += &format!("{:>7.2} %", noise * 100.);
    }
    out + "\nif it does not say more, a number is that of the main thread, which does the physics alone here"
}
/// In percent.
fn more(before: f64, now: f64) -> f64 {
    if before == now { 0. } else { (now / before.max(1e-9) - 1.) * 100. }
}

/// Where two programs part, or `None`.
fn difference(before: &Counted, now: &Counted) -> Option<String> {
    if before.hash != now.hash {
        return Some("the state after 100 ticks is another one".into());
    }
    let same = before.pictures.iter().zip(&now.pictures).take_while(|(a, b)| a == b).count();
    let count = before.pictures.len().max(now.pictures.len());
    (same < count).then(|| format!("the state is equal, but picture {} of {count} is another one", same + 1))
}
const UNSTEADY: &str = "The same program gave two different states or pictures, so something that is not in its state \
                        decides. Look for that first: `Play::check` of a game finds it.";

/// What one program does. Kept in a file, with the program beside it, it can be compared later.
pub fn alone(me: &Path, scene: Option<&str>, file: Option<&Path>) -> Result<bool> {
    let copies = Copies::of(&[me])?;
    let all = turns(&[Program::new(&copies.all[0], scene)])?;
    let text = table(&all, scene);
    println!("{text}");
    let steady = all[0].middle().steady;
    if !steady {
        println!("{UNSTEADY}");
    }
    if let Some(file) = file {
        crate::keep(file, me, &text)?;
    }
    Ok(steady)
}

/// `true` if both give the same states and pictures. The counts are only shown: they alone say nothing for or against
/// a change.
pub fn against(file: &Path, me: &Path, scene: Option<&str>) -> Result<bool> {
    let program = crate::program_of(file)?;
    let copies = Copies::of(&[&program, me])?;
    let programs: Vec<Program> = copies.all.iter().map(|path| Program::new(path, scene)).collect();
    let all = turns(&programs)?;
    println!("{}", table(&all, scene));
    let (before, now) = (all[0].middle(), all[1].middle());
    let parted = difference(&before, &now);
    match &parted {
        _ if !(before.steady && now.steady) => println!("{UNSTEADY}"),
        Some(why) => println!("NOT EQUAL: {why}"),
        None => println!("EQUAL: the state after 100 ticks, and {} pictures", now.pictures.len()),
    }
    Ok(parted.is_none() && before.steady && now.steady)
}

/// Every version of one `variant!`, or of all that the camp comes to, each in turns with the first ones.
pub fn variants(me: &Path, scene: Option<&str>, only: Option<&str>) -> Result<bool> {
    let copies = Copies::of(&[me])?;
    let usual = Program::new(&copies.all[0], scene);
    let mut game = Running::open(usual)?;
    // As many as a measurement comes to.
    game.ask("work", json!({"ticks": STATE, "pictures": 1, "again": 1, "size": [640, 360]}))?;
    let known = game.ask("variants", json!({}))?;
    drop(game);
    let known = known.as_object().cloned().unwrap_or_default();
    if let Some(name) = only.filter(|name| !known.contains_key(*name)) {
        let fix = agentengine_game::reflect::closest(name, known.keys().map(String::as_str));
        return Err(Fault::new(format!("the camp comes to no variant `{name}`")).fix(fix));
    }
    let mut choices = Vec::new();
    for (name, one) in known.iter().filter(|(name, _)| only.is_none_or(|only| only == *name)) {
        let values = one["all"].as_array().into_iter().flatten().filter_map(Value::as_str);
        choices.extend(values.skip(1).map(|value| format!("{name}={value}")));
    }
    if choices.is_empty() {
        return Err(Fault::new("the camp comes to no `variant!`").fix("docs/Faster.md has an example"));
    }
    let chosen = choices.iter().map(|choice| Program { variant: Some(choice), ..usual });
    let all = turns(&[usual].into_iter().chain(chosen).collect::<Vec<_>>())?;
    let middle: Vec<Counted> = all.iter().map(Starts::middle).collect();
    println!("{:32}{:>22}{:>22}{:>22}", "", "a tick,", "a picture,", "a picture,");
    println!("{:32}{:>22}{:>22}{:>22}", "", "instructions", "instructions", "of all threads");
    let names = ["the first of each"].into_iter().chain(choices.iter().map(String::as_str));
    let mut equal = true;
    for (name, one) in names.zip(&middle) {
        print!("{name:32}");
        for number in [TICK, PICTURE, PICTURE_ALL] {
            match middle[0].numbers[number].zip(one.numbers[number]) {
                Some((first, own)) => print!("{:>13}{:>+7.2} %", thousands(own), more(first, own)),
                None => print!("{:>22}", "not available"),
            }
        }
        let parted = difference(&middle[0], one);
        let steady = middle[0].steady && one.steady;
        equal &= parted.is_none() && steady;
        println!(
            "  {}",
            if !steady {
                "not steady"
            } else if parted.is_none() {
                "equal"
            } else {
                "NOT EQUAL"
            }
        );
    }
    Ok(equal)
}

fn middle(all: &[f64]) -> f64 {
    let mut all = all.to_vec();
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or_default()
}
/// How far the eighths of a measurement are apart, without the outermost ones, as a part of the middle.
fn apart(all: &[f64]) -> f64 {
    let mut parts: Vec<f64> = all.chunks(all.len().div_ceil(8).max(1)).map(middle).collect();
    parts.sort_by(f64::total_cmp);
    let [_, low, .., high, _] = parts[..] else { return 0. };
    (high - low) / middle(all).max(1e-9)
}
/// In percent. Equal programs were at most 2 % apart with a noise of up to 10, and 15 % with one from 26 on, when two
/// others drew all the time.
const SHARED: f64 = 15.;

/// How long the graphics card takes for a picture, against fixed work in the same moments. The two draw in turns: at the
/// same time they would wait for each other.
pub fn card(file: &Path, me: &Path, scene: Option<&str>) -> Result<bool> {
    let program = crate::program_of(file)?;
    let copies = Copies::of(&[&program, me])?;
    let programs = [0, 1].map(|i| Program::new(&copies.all[i], scene));
    let mut games = [Running::open(programs[0])?, Running::open(programs[1])?];
    for game in &mut games {
        game.ask("step", json!({"count": STATE}))?;
    }
    let mut all = [(); 2].map(|()| (Vec::new(), Vec::new()));
    for turn in 0..24 {
        for i in [turn % 2, 1 - turn % 2] {
            let told = ask(&mut games[i], programs[i], "card", &json!({"pictures": 8, "size": [1920, 1080]}))?;
            let of =
                |name: &str| told[name].as_array().into_iter().flatten().filter_map(Value::as_f64).collect::<Vec<_>>();
            all[i].0.extend(of("times"));
            all[i].1.extend(of("ms"));
        }
    }
    println!("{:40}{:>14}{:>14}{:>10}{:>9}", "a picture on the graphics card", "before", "now", "more", "noise");
    let line = |name: &str, before: &[f64], now: &[f64]| {
        let noise = apart(before).max(apart(now)) * 100.;
        let (before, now) = (middle(before), middle(now));
        println!("{name:40}{before:>14.2}{now:>14.2}{:>+8.2} %{noise:>7.1} %", more(before, now));
        noise
    };
    let noise = line("times as long as fixed work", &all[0].0, &all[1].0);
    line("ms, which change with the clock", &all[0].1, &all[1].1);
    match noise > SHARED {
        true => {
            println!("ANOTHER PROGRAM KEEPS THE CARD BUSY: this says nothing, equal programs are up to 15 % apart now")
        }
        false => println!("equal programs are up to 2 % apart"),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_that_others_use_is_noisy() {
        // One picture in ten takes longer, as always.
        let quiet: Vec<f64> = (0..192).map(|i| if i % 10 == 0 { 40. } else { 23. + f64::from(i % 3) * 0.1 }).collect();
        assert!(middle(&quiet) < 23.3 && apart(&quiet) * 100. < 1., "{}", apart(&quiet));
        // For a part of the time another program draws too.
        let shared: Vec<f64> =
            quiet.iter().enumerate().map(|(i, one)| if i > 110 { one * 1.5 } else { *one }).collect();
        assert!(apart(&shared) * 100. > SHARED, "{}", apart(&shared));
        assert_eq!((middle(&[]), apart(&[])), (0., 0.));
    }
}
