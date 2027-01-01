//! What the hands of a bot do for some ticks, and the same as steps of a script.
use crate::critic::alone::quoted;
use agentengine_core::{Fault, Result, Vec2};
use agentengine_reflect::closest;
use agentengine_ui::Act;
use std::fmt::Write;
use std::sync::Arc;

pub type Name = Arc<str>;

/// The hands of a player for some ticks. What is not in it is let go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Move {
    pub axes: Vec<(Name, f64)>,
    /// Down for the whole time.
    pub held: Vec<Name>,
    /// Down for one tick.
    pub taps: Vec<Name>,
    /// Where the pointer goes, in pixels.
    pub point: Option<Vec2>,
    /// What is done to a widget before all of that.
    pub act: Option<(Name, Act)>,
    /// A trick of the game that begins with this.
    pub trick: Option<Name>,
    pub ticks: u32,
}

fn act_words(act: &Act) -> String {
    match act {
        Act::Set(value) => format!("set {value}"),
        Act::Type(text) => format!("type {text:?}"),
        Act::Submit => "submit".into(),
        Act::Scroll(lines) => format!("scroll {lines}"),
        _ => "click".into(),
    }
}

impl Move {
    pub fn wait(ticks: u32) -> Self {
        Self { ticks, ..Self::default() }
    }
    pub fn click(widget: &Name, ticks: u32) -> Self {
        Self { act: Some((widget.clone(), Act::Click)), ticks, ..Self::default() }
    }
    /// One more tick with the same hands.
    pub fn after(&self) -> Self {
        Self { axes: self.axes.clone(), held: self.held.clone(), ..Self::wait(1) }
    }
    /// Only to let time pass goes on with what the hands do already.
    fn goes_on(&self, hands: &Self) -> bool {
        self.taps.is_empty()
            && self.point.is_none()
            && self.act.is_none()
            && self.trick.is_none()
            && self.axes == hands.axes
            && self.held == hands.held
    }
}

/// The steps of a script that do the same, a line for each move.
pub fn script(moves: &[Move]) -> String {
    let (mut out, mut hands, mut waits) = (String::new(), Move::default(), 0);
    for one in moves {
        if one.goes_on(&hands) {
            waits += one.ticks;
            continue;
        }
        if waits > 0 {
            let _ = writeln!(out, "step {waits}");
        }
        if let Some(name) = &one.trick {
            let _ = writeln!(out, "# {name}");
        }
        let mut steps: Vec<String> = Vec::new();
        for (name, _) in hands.axes.iter().filter(|(name, _)| !one.axes.iter().any(|(own, _)| own == name)) {
            steps.push(format!("axis {} 0", quoted(name)));
        }
        steps.extend(hands.held.iter().filter(|name| !one.held.contains(name)).map(|name| format!("release {name}")));
        if let Some((path, act)) = &one.act {
            steps.push(format!("act {} {}", quoted(path), act_words(act)));
        }
        if let Some(at) = one.point {
            steps.push(format!("input pointer {} {}", at.x, at.y));
        }
        for (name, value) in one.axes.iter().filter(|axis| !hands.axes.contains(axis)) {
            steps.push(format!("axis {} {value}", quoted(name)));
        }
        steps.extend(one.held.iter().filter(|name| !hands.held.contains(name)).map(|name| format!("hold {name}")));
        // `press` lets a tick pass, and all of these are down in the same one.
        if let Some((last, more)) = one.taps.split_last() {
            steps.extend(more.iter().map(|name| format!("hold {name}")));
            steps.push(format!("press {last}"));
            steps.extend(more.iter().map(|name| format!("release {name}")));
        }
        if !steps.is_empty() {
            let _ = write!(out, "{}; ", steps.join("; "));
        }
        waits = one.ticks.max(1) - u32::from(!one.taps.is_empty());
        hands = Move { axes: one.axes.clone(), held: one.held.clone(), ..Move::default() };
    }
    if waits > 0 {
        let _ = writeln!(out, "step {waits}");
    }
    out
}

/// In ticks. Somebody thinks a trick through many times.
const LONGEST: u32 = 600;

/// The moves of a trick, from the steps of a script. In the end all is let go.
pub fn read(text: &str) -> Result<Vec<Move>> {
    const STEPS: [&str; 5] = ["press", "hold", "release", "axis", "step"];
    let (mut all, mut hands) = (Vec::new(), Move::default());
    for step in text.split([';', '\n']).map(str::trim).filter(|step| !step.is_empty()) {
        let wrong = |cause: String| Fault::new(cause).fix("such as `press jump; step 16; press slam; step 30`");
        let (word, rest) = step.split_once(' ').unwrap_or((step, ""));
        if !STEPS.contains(&word) {
            let fix = closest(word, STEPS.into_iter());
            return Err(Fault::new(format!("a trick has no step `{word}`")).fix(fix));
        }
        let (name, number) = match word {
            "step" => ("", rest),
            "axis" => rest.rsplit_once(' ').unwrap_or((rest, "")),
            _ => rest.split_once(" --for ").unwrap_or((rest, "1")),
        };
        let number = number.trim().parse::<f64>();
        let number = number.map_err(|_| wrong(format!("`{step}` needs a number at its end")))?;
        let name: Name = name.trim().trim_matches('"').into();
        if name.is_empty() && word != "step" {
            return Err(wrong(format!("`{step}` needs the name of a key or an action")));
        }
        let ticks = number.clamp(1., 3600.) as u32;
        match word {
            "hold" if !hands.held.contains(&name) => hands.held.push(name),
            "hold" => {}
            "release" => hands.held.retain(|own| *own != name),
            "axis" => {
                hands.axes.retain(|(own, _)| *own != name);
                hands.axes.extend((number != 0.).then_some((name, number)));
            }
            "press" if ticks == 1 => all.push(Move { taps: vec![name], ticks, ..hands.clone() }),
            "press" => {
                let mut one = Move { ticks, ..hands.clone() };
                one.held.push(name);
                all.push(one);
            }
            _ => all.push(Move { ticks, ..hands.clone() }),
        }
    }
    let ticks: u32 = all.iter().map(|one| one.ticks).sum();
    if ticks > LONGEST {
        let fix = "say only how the move goes, and where to with `bot.go`";
        return Err(Fault::new(format!("a trick of {ticks} ticks is longer than {LONGEST}")).fix(fix));
    }
    // All that is down at the end comes up.
    if all.last().is_some_and(|one| !one.held.is_empty() || !one.axes.is_empty()) {
        all.push(Move::wait(1));
    }
    Ok(all)
}

#[test]
fn a_trick_is_read_as_a_script_is_played() {
    let text = "axis walk 1; press jump; step 16; hold mouse left; press slam --for 3; release mouse left; step 9";
    let moves = read(text).unwrap();
    // One more to let the axis go.
    assert_eq!(moves.iter().map(|one| one.ticks).sum::<u32>(), 1 + 16 + 3 + 9 + 1);
    assert_eq!(read(&script(&moves)).unwrap().iter().map(|one| one.ticks).sum::<u32>(), 30);
    assert_eq!(script(&read(&script(&moves)).unwrap()), script(&moves));
    for (text, says) in [("jmup", "no step `jmup`"), ("step", "a number"), ("press", "the name of a key")] {
        assert!(read(text).unwrap_err().cause.contains(says), "{text}");
    }
}

#[test]
fn moves_are_steps_of_a_script() {
    let walk = Move { axes: vec![("walk".into(), 1.)], ticks: 10, ..Move::default() };
    let moves = [
        Move::click(&"title/play".into(), 1),
        walk.clone(),
        walk.clone(),
        Move { taps: vec!["jump".into()], held: vec!["mouse left".into()], ..walk.clone() },
        Move { point: Some(Vec2::new(3., 4.5)), axes: vec![("pad left x".into(), -0.5)], ..Move::wait(2) },
        // Two keys go down in the same tick.
        Move { taps: vec!["jump".into(), "strike".into()], ..Move::wait(3) },
    ];
    // `press` takes one of the ticks.
    let expected = "act title/play click; step 1\naxis walk 1; step 20\nhold mouse left; press jump; step 9\n\
                    axis walk 0; release mouse left; input pointer 3 4.5; axis \"pad left x\" -0.5; step 2\n\
                    axis \"pad left x\" 0; hold jump; press strike; release jump; step 2\n";
    assert_eq!(script(&moves), expected);
}
