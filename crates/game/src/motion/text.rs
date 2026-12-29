//! The report for somebody who reads it, and for a program.
use super::{About, Fall, JointAngle, LimbPeak, Motion, Recovery};
use crate::inspect::round;
use agentengine_core::Tick;
use agentengine_reflect::{Value, json};
use std::fmt::{self, Display, Formatter};

const ROWS: usize = 6;
const COLUMNS: usize = 44;

/// A curve in letters, each row with its height.
fn plot(curve: &[f64], unit: &str) -> Vec<String> {
    let top = curve.iter().copied().fold(0., f64::max).max(1e-9);
    let columns = curve.len().min(COLUMNS);
    let at = |column: usize| curve[column * (curve.len() - 1) / (columns - 1).max(1)];
    let row = |value: f64| ((value / top).clamp(0., 1.) * (ROWS - 1) as f64).round() as usize;
    let line = |r: usize| {
        let cells: String = (0..columns).map(|c| if row(at(c)) == r { '*' } else { ' ' }).collect();
        let height = top * r as f64 / (ROWS - 1) as f64;
        format!("{height:6.2} {unit} |{}", cells.trim_end())
    };
    let mut lines: Vec<String> = (0..ROWS).rev().map(line).collect();
    let end = format!("{:.2} s", (curve.len() - 1) as f64 * Tick::DT);
    let pad = " ".repeat(8 + unit.len());
    lines.push(format!("{pad}0{}{end}", " ".repeat(columns.saturating_sub(end.len()).max(1))));
    lines
}

struct Frames {
    median: f64,
    p95: f64,
    p99: f64,
    peak: f64,
    cpu95: f64,
    gpu95: f64,
    peak_cpu: f64,
    peak_gpu: f64,
}

/// Nearest ranks of unbroken work. In particular the p95 of the sum is not
/// the sum of the two p95s. Do not fill in skipped or untimed pictures here.
fn frames(beats: &[super::record::Beat]) -> Option<Frames> {
    let size = beats.len();
    if size == 0 || beats.first()?.gpu.is_none() {
        return None;
    }
    let mut work = Vec::with_capacity(size);
    let mut cpu = Vec::with_capacity(size);
    let mut gpu = Vec::with_capacity(size);
    for beat in beats {
        let total = beat.step + beat.scene + beat.card?;
        work.push(total);
        cpu.push(total - beat.gpu?);
        gpu.push(beat.gpu?);
    }
    let (slowest, _) = work.iter().enumerate().max_by(|(_, a), (_, b)| a.total_cmp(b))?;
    let (peak_cpu, peak_gpu) = (cpu[slowest], gpu[slowest]);
    for column in [&mut work, &mut cpu, &mut gpu] {
        column.sort_unstable_by(f64::total_cmp);
    }
    let rank = |percent: usize| (size * percent).div_ceil(100) - 1;
    Some(Frames {
        median: work[rank(50)],
        p95: work[rank(95)],
        p99: work[rank(99)],
        peak: work[size - 1],
        cpu95: cpu[rank(95)],
        gpu95: gpu[rank(95)],
        peak_cpu,
        peak_gpu,
    })
}

#[test]
fn percentiles_keep_the_worst_frame_together() {
    use super::record::Beat;
    let mut all: Vec<_> = (1..=100).map(|i| Beat { card: Some(i as f64), gpu: Some(1.), ..Beat::default() }).collect();
    all[99].gpu = Some(94.);
    all.reverse();
    let f = frames(&all).unwrap();
    assert_eq!([f.median, f.p95, f.p99, f.peak], [50., 95., 99., 100.]);
    assert_eq!([f.cpu95, f.gpu95, f.peak_cpu, f.peak_gpu], [93., 1., 6., 94.]);
    all[13].gpu = None;
    assert!(frames(&all).is_none());
}

impl Motion {
    /// What is said about a part when nothing is wrong with it. Empty when it did not happen.
    fn fine(&self, about: About) -> Vec<String> {
        match about {
            About::Camera => {
                let Some(camera) = &self.camera else { return Vec::new() };
                let mut text = match (&camera.follows, camera.way < 1.) {
                    (_, true) => "it stands still".to_owned(),
                    // On stairs, for example, while the camera goes evenly.
                    (Some(name), _) if camera.shaken == 0 && camera.figure_trembles.is_some_and(|size| size >= 1.) => {
                        format!(
                            "it follows `{name}`, which goes back and forth by {:.1} px in the picture",
                            camera.figure_trembles.unwrap_or_default()
                        )
                    }
                    (Some(name), _) => format!("it follows `{name}` evenly"),
                    (None, _) => "it moves evenly".to_owned(),
                };
                if camera.cuts > 0 {
                    text += &format!(", cuts: {}", camera.cuts);
                }
                if camera.shaken > 0 {
                    text += &format!(", it shakes for {:.1} s and that fades", camera.shaken as f64 * Tick::DT);
                }
                vec![text]
            }
            About::Figures => {
                let bad = |name: &str| self.findings.iter().any(|one| one.about == about && one.entity == name);
                let moving = self.figures.iter().filter(|one| one.way > 0.01 && !bad(&one.name));
                let names: Vec<String> = moving.map(|one| format!("`{}`", one.name)).collect();
                match names.len() {
                    0 if self.figures.is_empty() => Vec::new(),
                    0 => vec!["none moves".into()],
                    1..=4 => {
                        vec![format!("{} {} evenly", names.join(", "), if names.len() == 1 { "moves" } else { "move" })]
                    }
                    n => vec![format!("{} and {} more move evenly", names[..3].join(", "), n - 3)],
                }
            }
            About::Feet => {
                let mut all: Vec<_> = self.feet.iter().filter(|one| one.steps > 0).collect();
                all.sort_by(|a, b| b.slide.total_cmp(&a.slide));
                all.dedup_by(|a, b| a.name == b.name);
                let line = |one: &&super::Steps| {
                    let (name, state) = (&one.name, &one.state);
                    format!("`{name}` slides {:.0} cm in each step at {:.1} m/s (`{state}`)", one.slide, one.speed)
                };
                all.iter().take(3).map(line).collect()
            }
            About::Jump => Vec::new(),
            About::Dolls => dolls(&self.dolls),
            About::Answer => {
                let mut quick: Vec<(String, u64, String)> = Vec::new();
                for answer in &self.answers {
                    let Some((ticks, what)) = answer.figure.as_ref().or(answer.first.as_ref()) else { continue };
                    match quick.iter_mut().find(|one| one.0 == answer.input) {
                        Some(old) if *ticks < old.1 => (old.1, old.2) = (*ticks, what.clone()),
                        Some(_) => {}
                        None => quick.push((answer.input.clone(), *ticks, what.clone())),
                    }
                }
                let line = |(input, ticks, what): &(String, u64, String)| {
                    let many = if *ticks == 1 { "tick" } else { "ticks" };
                    format!("`{input}` {ticks} {many} ({:.0} ms, {what})", *ticks as f64 * Tick::DT * 1e3)
                };
                let lines: Vec<String> = quick.iter().take(5).map(line).collect();
                if lines.is_empty() { Vec::new() } else { vec![lines.join(", ")] }
            }
            About::Pictures => {
                let Some(late) = &self.late else { return Vec::new() };
                let [step, scene, card] = late.worst;
                let mut text = match late.late60 {
                    0 => "none late at 60 a second".to_owned(),
                    n => format!("{n} of {} late at 60 a second", late.pictures),
                };
                text += &match late.late120 {
                    0 => " or at 120".to_owned(),
                    n => format!(", {n} of {} at 120", late.pictures * 2),
                };
                text += &format!(". Worst after tick {} with step {step:.1} ms, scene {scene:.1} ms", late.tick);
                if late.drawn > 0 {
                    text += &format!(", recording and drawing {card:.1} ms");
                }
                if late.drawn == 0 {
                    text += ". CPU only, no pictures drawn";
                } else if late.drawn < late.pictures {
                    text += &format!(
                        ". Estimated from {} draws over {} ticks. Check consecutive frames with `--every-frame`",
                        late.drawn, late.pictures
                    );
                } else if let Some(f) = frames(&self.log.beats) {
                    text += &format!(
                        ". {} consecutive frames in ms, median {:.2}, p95 {:.2}, p99 {:.2}, peak {:.2} ({:.2} CPU + {:.2} GPU). CPU p95 {:.2}, GPU p95 {:.2}",
                        late.drawn, f.median, f.p95, f.p99, f.peak, f.peak_cpu, f.peak_gpu, f.cpu95, f.gpu95
                    );
                }
                vec![text]
            }
        }
    }

    fn jump(&self) -> Vec<String> {
        let Some(best) = self.jumps.iter().max_by(|a, b| a.height.total_cmp(&b.height)) else { return Vec::new() };
        let unit = best.unit;
        let mut text = format!(
            "`{}` in tick {}: {:.2} {unit} high, {:.2} s up, {:.2} s down, {:.2} s near the top",
            best.name, best.tick, best.height, best.up, best.down, best.hang
        );
        let share = best.falls / best.rises.max(1e-9);
        text += &match share {
            1.15.. => format!(", falls {share:.1} times as hard as it rises"),
            _ => ", falls no faster than it rises".to_owned(),
        };
        if let Some((input, ticks)) = &best.key {
            let many = if *ticks == 1 { "tick" } else { "ticks" };
            text += &format!(", leaves the ground {ticks} {many} after `{input}`");
        }
        let mut lines = vec![text];
        if self.jumps.len() > 1 {
            lines[0] += &format!(" (the highest of {})", self.jumps.len());
        }
        lines.extend(plot(&best.curve, unit));
        lines
    }

    pub fn to_value(&self) -> Value {
        let n = |value: f64| round(value, 3);
        let findings = self.findings.iter().map(|one| {
            json!({
                "about": one.about.name(), "bad": one.bad, "fault": one.fault, "entity": one.entity, "ticks": one.ticks,
                "size": n(one.size), "unit": one.unit, "what": one.what, "cause": one.cause, "fix": one.fix,
            })
        });
        let camera = self.camera.as_ref().map(|one| {
            json!({
                "made_by": one.made_by, "follows": one.follows, "way_px": n(one.way), "trembles_px": n(one.trembles),
                "figure_trembles_px": one.figure_trembles.map(n), "cuts": one.cuts, "shaken_ticks": one.shaken,
            })
        });
        let figures = self.figures.iter().map(|one| {
            json!({"entity": one.name, "way": n(one.way), "trembles_px": n(one.trembles),
                "most_degrees_in_a_tick": n(one.fastest_turn)})
        });
        let feet = self.feet.iter().map(|one| {
            json!({"entity": one.name, "state": one.state, "steps": one.steps, "slide_cm": n(one.slide),
                "speed": n(one.speed), "ticks": one.ticks})
        });
        let jumps = self.jumps.iter().map(|one| {
            json!({
                "entity": one.name, "tick": one.tick, "height": n(one.height), "up_s": n(one.up), "down_s": n(one.down),
                "top_tenth_s": n(one.hang), "pull_up": n(one.rises), "pull_down": n(one.falls),
                "key": one.key.as_ref().map(|key| &key.0), "ticks_after_key": one.key.as_ref().map(|key| key.1),
                "curve": one.curve.iter().map(|up| n(*up)).collect::<Vec<_>>(),
            })
        });
        let answers = self.answers.iter().map(|one| {
            let part =
                |of: &Option<(u64, String)>| of.as_ref().map(|(ticks, what)| json!({"ticks": ticks, "what": what}));
            json!({"input": one.input, "tick": one.tick, "first": part(&one.first), "in_the_world": part(&one.figure),
                "waited": one.waited})
        });
        let late = self.late.as_ref().map(|one| {
            let parts = |v: [f64; 3]| json!({"step": n(v[0]), "scene": n(v[1]), "graphics_card": n(v[2])});
            let measured = frames(&self.log.beats).map(|f| {
                json!({
                    "p50": n(f.median), "p95": n(f.p95), "p99": n(f.p99), "max": n(f.peak),
                    "cpu_p95": n(f.cpu95), "gpu_p95": n(f.gpu95),
                    "cpu_at_max": n(f.peak_cpu), "gpu_at_max": n(f.peak_gpu),
                })
            });
            json!({
                "pictures": one.pictures, "late_at_60": one.late60, "late_at_120": one.late120,
                "usual_ms": parts(one.usual), "worst_ms": parts(one.worst), "worst_tick": one.tick, "most": one.part,
                "drawn": one.drawn, "sampled": one.drawn > 0 && one.drawn < one.pictures, "cpu_only": one.drawn == 0,
                "consecutive_ms": measured,
            })
        });
        let mut value = json!({
            "ticks": self.ticks, "size": self.size, "rates": [60, self.rate], "good": self.is_good(),
            "findings": findings.collect::<Vec<_>>(), "camera": camera, "figures": figures.collect::<Vec<_>>(),
            "feet": feet.collect::<Vec<_>>(), "jumps": jumps.collect::<Vec<_>>(),
            "answers": answers.collect::<Vec<_>>(), "pictures": late,
        });
        if !self.dolls.is_empty() {
            value["dolls"] = Value::Array(self.dolls.iter().map(fall_value).collect());
        }
        value
    }
}

impl Display for Motion {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let [from, to] = self.ticks;
        let seconds = (to - from + 1) as f64 * Tick::DT;
        writeln!(
            f,
            "ticks {from} to {to} ({seconds:.1} s), as screens of 60 and {} pictures a second show them, px of {}x{}",
            self.rate, self.size[0], self.size[1]
        )?;
        let mut none = Vec::new();
        for about in About::ALL {
            if about == About::Dolls && self.dolls.is_empty() {
                continue;
            }
            let name = about.name();
            let own: Vec<_> = self.findings.iter().filter(|one| one.about == about).collect();
            let mut lines = self.fine(about);
            if about == About::Jump {
                lines = self.jump();
            }
            // What is said when all is well would contradict what is wrong.
            let covers = [About::Camera, About::Feet, About::Answer].contains(&about);
            if own.iter().any(|one| one.bad) && covers
                || about == About::Figures && !own.is_empty() && self.figures.len() == 1
            {
                lines.clear();
            }
            if own.is_empty() && lines.is_empty() {
                none.push(name);
                continue;
            }
            for one in &own {
                let ticks = match one.ticks {
                    [a, b] if a == b && one.what.contains(&format!("tick {a}")) => String::new(),
                    [a, b] if a == b => format!(", tick {a}"),
                    [a, b] => format!(", ticks {a} to {b}"),
                };
                let who = if [About::Camera, About::Answer, About::Pictures].contains(&about) {
                    String::new()
                } else {
                    format!("`{}`: ", one.entity)
                };
                writeln!(f, "{name:<8} {} {who}{}{ticks}", if one.bad { "BAD " } else { "note" }, one.what)?;
                writeln!(f, "              why: {}", one.cause)?;
                writeln!(f, "              fix: {}", one.fix)?;
            }
            for (i, line) in lines.iter().enumerate() {
                match i {
                    0 if own.is_empty() => writeln!(f, "{name:<8} ok   {line}")?,
                    _ => writeln!(f, "              {line}")?,
                }
            }
        }
        if !none.is_empty() {
            writeln!(f, "not seen in this script: {}", none.join(", "))?;
        }
        Ok(())
    }
}

#[test]
fn a_curve_in_letters() {
    let lines = plot(&[0., 0.75, 1., 0.75, 0.], "m");
    assert_eq!(lines.len(), ROWS + 1);
    assert_eq!((lines[0].as_str(), lines[5].as_str()), ("  1.00 m |  *", "  0.00 m |*   *"));
}

pub(super) fn fall_value(fall: &Fall) -> Value {
    let peak = |p: &LimbPeak, unit: &str| json!({"bone": p.bone, "tick": p.tick, (unit): round(p.size, 3)});
    let mm = |p: &LimbPeak| peak(p, "mm");
    let angle = |a: &JointAngle| {
        let n = |v: f32| round(f64::from(v), 3);
        json!({"bone": a.bone, "tick": a.tick, "axis": a.axis, "degrees": n(a.degrees),
            "limit_degrees": n(a.limit), "over_degrees": n(a.over),
            "initial_degrees": a.initial.map(n), "added_degrees": n(a.added)})
    };
    json!({
        "entity": fall.name, "ticks": fall.ticks, "steps": fall.steps,
        "gap": fall.gap.as_ref().map(mm), "angle": fall.angle.as_ref().map(angle),
        "initial": fall.initial.as_ref().map(angle), "first": fall.first.as_ref().map(angle),
        "added": fall.added.as_ref().map(angle),
        "after_six": fall.after_six.as_ref().map(angle),
        "under_25_tick": fall.under_25.map(|r| r.tick), "under_25_steps": fall.under_25.map(|r| r.steps),
        "under_5_tick": fall.under_5.map(|r| r.tick), "under_5_steps": fall.under_5.map(|r| r.steps),
        "rest_tick": fall.rest_tick, "rest_s": fall.rest_s.map(|s| round(s, 3)),
        "rest_gap": fall.rest_gap.as_ref().map(mm), "rest_angle": fall.rest_angle.as_ref().map(angle),
        "sank": fall.sank.as_ref().map(mm), "speed": fall.speed.as_ref().map(|p| peak(p, "m_s")),
    })
}

/// In a crowd, keep the owner and the tick of each peak. All the individual falls are in the data.
fn dolls(falls: &[Fall]) -> Vec<String> {
    let Some(first) = falls.first() else { return Vec::new() };
    let who = |fall: &Fall, bone: &str| {
        if falls.len() == 1 { format!("`{bone}`") } else { format!("`{}/{}`", fall.name, bone) }
    };
    let peak = |get: fn(&Fall) -> Option<&LimbPeak>, unit: &str| {
        let best = falls.iter().filter_map(|f| Some((f, get(f)?))).max_by(|a, b| a.1.size.total_cmp(&b.1.size));
        best.map(|(f, p)| format!("{:.1} {unit} at {}, tick {}", p.size, who(f, &p.bone), p.tick))
    };
    let angle = |get: fn(&Fall) -> Option<&JointAngle>| {
        falls.iter().filter_map(|f| Some((f, get(f)?))).max_by(|a, b| a.1.over.total_cmp(&b.1.over))
    };
    let measured = |found: Option<(&Fall, &JointAngle)>| {
        found.map_or_else(
            || "within range".into(),
            |(f, a)| format!("{} {} {:.1}° ({:.1}° over), tick {}", who(f, &a.bone), a.axis, a.degrees, a.over, a.tick),
        )
    };
    let count = falls.len();
    let lying = falls.iter().filter(|f| f.rest_tick.is_some()).count();
    let what = if count == 1 { format!("`{}`", first.name) } else { format!("{count} falls, {lying} at rest") };
    let gap = peak(|f| f.gap.as_ref(), "mm").unwrap_or_else(|| "no joints".into());
    let raw = angle(|f| f.angle.as_ref());
    let mut worst = measured(raw);
    if let Some((_, a)) = raw
        && let Some(before) = a.initial
        && before > 0.
    {
        worst += &format!(" ({before:.1}° already over, {:.1}° added here)", a.added);
    }
    let mut lines = vec![format!("{what}, worst gap {gap}, worst angle {worst}")];
    if let Some((f, initial)) = angle(|f| f.initial.as_ref()) {
        let back = |limit: u32, recovery: Option<Recovery>| match recovery {
            Some(r) => format!(", below {limit}° on step {} (tick {})", r.steps, r.tick),
            None => format!(", still waiting to come below {limit}°"),
        };
        let first = measured(f.first.as_ref().map(|a| (f, a)));
        let mut text = format!("handover before solving {}, first step {first}", measured(Some((f, initial))));
        if initial.over >= 25. {
            text += &back(25, f.under_25);
        }
        if initial.over >= 5. {
            text += &back(5, f.under_5);
        }
        lines.push(text);
        let added =
            falls.iter().filter_map(|f| Some((f, f.added.as_ref()?))).max_by(|a, b| a.1.added.total_cmp(&b.1.added));
        let extra = added.map_or_else(
            || "0°".into(),
            |(f, a)| format!("{:.1}° at {} {}, tick {}", a.added, who(f, &a.bone), a.axis, a.tick),
        );
        let mut text = format!("fall added up to {extra}");
        if falls.iter().any(|f| f.steps > 6) {
            text += &format!(", after six steps {}", measured(angle(|f| f.after_six.as_ref())));
        }
        lines.push(text);
    }
    let mut rest = match falls.iter().filter_map(|f| f.rest_s).reduce(f64::max) {
        Some(s) if count == 1 => format!("at rest after {s:.2} s"),
        Some(s) => format!("longest time to rest {s:.2} s"),
        None if lying > 0 => "already lying when first seen".into(),
        None => "still falling when last seen".into(),
    };
    if let Some(gap) = peak(|f| f.rest_gap.as_ref(), "mm") {
        rest += &format!(", resting gap {gap}, {}", measured(angle(|f| f.rest_angle.as_ref())));
    }
    lines.push(rest);
    if let Some(speed) = peak(|f| f.speed.as_ref(), "m/s") {
        let mut line = format!("fastest limb {speed}");
        if let Some(sank) = peak(|f| f.sank.as_ref(), "mm") {
            line += &format!(", sank {sank}");
        }
        lines.push(line);
    }
    lines
}
