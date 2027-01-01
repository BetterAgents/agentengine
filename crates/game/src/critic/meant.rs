//! What a game says to the critic in `assets/critic.toml`: this is meant, and why.
//!
//! An alarm that somebody has looked at and that comes again each time hides the next one. So there is one place to answer
//! it. An answer names one fault of one thing and has a reason, and what it says is still told, in one line. It hides
//! nothing else: a mistake is named by its words, and two things that flicker together by both names.
use super::{Critique, Flaw, Topic, kind};
use agentengine_core::Fault;
use agentengine_reflect::{Reflect, closest};
use std::path::Path;

pub const FILE: &str = "assets/critic.toml";

/// The file.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Answers {
    pub meant: Vec<Answer>,
}

/// One thing that is meant.
#[derive(Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(default)]
pub struct Answer {
    /// As the report calls it after its topic: `stiff`, `cut off`.
    pub fault: String,
    /// The entity, the widget or the key. `coin` is every `coin-3` too, and `wall and floor` are two that have it
    /// together. Of a mistake that the game tells it is a part of the text. Only what is about the whole game has none.
    pub of: String,
    /// For whoever reads it later.
    pub because: String,
}

/// A part of a text with fewer letters than this could be in any other one.
const WORDS: usize = 12;

impl Flaw {
    /// What an answer calls it, if `name` is one of those who have it.
    fn called_for(&self, name: &str) -> String {
        if self.with.is_empty() { name.to_owned() } else { format!("{name} and {}", self.with) }
    }
    pub(super) fn called(&self) -> String {
        if self.about != Topic::Errors {
            return self.called_for(&self.entity);
        }
        // The first words of it, as far as no number comes that is another one next time.
        let end = self.what.find(|c: char| c.is_ascii_digit()).filter(|end| *end >= WORDS).unwrap_or(self.what.len());
        let text: String = self.what[..end].chars().take(60).collect();
        let cut = if text.len() < self.what.len() { text.rfind(' ').filter(|at| *at >= WORDS) } else { None };
        text[..cut.unwrap_or(text.len())].trim_end().to_owned()
    }
}

impl Answer {
    /// Whether it is about this one of the things that a flaw names.
    fn names(&self, flaw: &Flaw, name: &str) -> bool {
        if flaw.about == Topic::Errors {
            let is_long = self.of.chars().count() >= WORDS;
            return flaw.entity != FILE && (is_long && flaw.what.contains(&self.of) || self.of == flaw.what);
        }
        self.of == flaw.called_for(name) || !self.of.is_empty() && self.of == flaw.called_for(kind(name))
    }
    fn is_about(&self, flaw: &Flaw) -> bool {
        let mut all = std::iter::once(&flaw.entity).chain(&flaw.others);
        self.fault == flaw.fault && all.any(|name| self.names(flaw, name))
    }
    fn shown(&self) -> String {
        if self.of.is_empty() { format!("`{}`", self.fault) } else { format!("`{}` of `{}`", self.fault, self.of) }
    }
}

/// What the file says, and what is wrong with it.
fn read(folder: &Path) -> (Vec<Answer>, Vec<Fault>) {
    let text = match std::fs::read_to_string(folder.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Default::default(),
        Err(e) => return (Vec::new(), vec![Fault::new(e.to_string()).at(FILE, 0)]),
    };
    let all = match crate::tuning::read::<Answers>(FILE, &text) {
        Ok(all) => all.meant,
        Err(faults) => return (Vec::new(), faults),
    };
    // Without a reason the next one who reads it cannot know whether it still holds.
    let (good, bad): (Vec<_>, Vec<_>) = all
        .into_iter()
        .enumerate()
        .partition(|(_, one)| !one.fault.trim().is_empty() && !one.because.trim().is_empty());
    // Each begins with a header, or with a bracket in a list.
    let lines = || text.lines().enumerate().filter(|(_, line)| !line.trim_start().starts_with('#'));
    let begins = |sign: &str| -> Vec<usize> {
        lines().flat_map(|(i, line)| std::iter::repeat_n(i + 1, line.matches(sign).count())).collect()
    };
    let begins = Some(begins("[[meant]]")).filter(|all| !all.is_empty()).unwrap_or_else(|| begins("{"));
    let bad = bad.into_iter().map(|(i, one)| {
        let missing = if one.fault.trim().is_empty() { "fault" } else { "because" };
        let fix = if missing == "fault" {
            "what the report calls it, such as \"stiff\""
        } else {
            "the reason in a few words"
        };
        Fault::new(format!("an answer has no `{missing}`: {}", one.shown()))
            .fix(format!("write `{missing} = \"..\"`, {fix}"))
            .at(FILE, begins.get(i).map_or(0, |line| *line as u32))
    });
    let bad = bad.collect();
    (good.into_iter().map(|(_, one)| one).collect(), bad)
}

impl Critique {
    /// Put aside what the game has answered, and tell of answers that nobody has needed.
    pub(super) fn answer(&mut self, folder: &Path) {
        let (answers, faults) = read(folder);
        // Each copy of the game that has looked at a part has read it too.
        self.flaws.retain(|one| one.entity != FILE);
        for fault in faults {
            let mut flaw = Flaw::new(Topic::Errors, "problem", 0.7, 0.95).of(FILE).what(fault.cause).fix(
                if fault.fix.is_empty() {
                    "`agentengine help critic` shows how it is written".into()
                } else {
                    fault.fix
                },
            );
            flaw.place = format!("{FILE}:{}", fault.line);
            self.flaws.push(flaw);
        }
        for answer in &answers {
            let mut used = false;
            for mut flaw in std::mem::take(&mut self.flaws) {
                if !answer.is_about(&flaw) {
                    self.flaws.push(flaw);
                    continue;
                }
                used = true;
                // Of several things with one fault only those go that the answer names.
                let all = std::iter::once(flaw.entity.clone()).chain(std::mem::take(&mut flaw.others));
                let (meant, left): (Vec<String>, Vec<String>) = all.partition(|name| answer.names(&flaw, name));
                let mut aside = flaw.clone();
                if let [first, others @ ..] = &left[..] {
                    if *first != flaw.entity {
                        // Where and how much is what was seen of the other one.
                        flaw.what = format!("`{first}` has it too: {}", flaw.what);
                        (flaw.at, flaw.place) = (None, String::new());
                    }
                    (flaw.entity, flaw.others) = (first.clone(), others.to_vec());
                    self.flaws.push(flaw);
                }
                if let [first, others @ ..] = &meant[..] {
                    (aside.entity, aside.others) = (first.clone(), others.to_vec());
                }
                self.meant.push((aside, answer.because.clone()));
            }
            if !used {
                let known = self.flaws.iter().filter(|one| answer.of.is_empty() || one.called() == answer.of);
                let near = closest(&answer.fault, known.map(|one| one.fault.as_str()));
                let near = if near.is_empty() { near } else { format!(" ({near})") };
                self.idle.push(format!("{}{near}", answer.shown()));
            }
        }
        self.sort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judged(text: &str, flaws: &[(&str, &str, &[&str])]) -> Critique {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("assets")).unwrap();
        std::fs::write(folder.path().join(FILE), text).unwrap();
        let one = |(fault, entity, others): &(&str, &str, &[&str])| {
            let mut flaw = Flaw::new(Topic::World, fault, 0.5, 0.9).of(*entity).what(format!("`{entity}` is {fault}"));
            flaw.others = others.iter().map(|name| (*name).to_owned()).collect();
            flaw
        };
        let mut all = Critique { flaws: flaws.iter().map(one).collect(), size: [1600, 900], ..Critique::default() };
        all.answer(folder.path());
        all
    }
    const DRUM: &str = "[[meant]]\nfault = \"stiff\"\nof = \"roller\"\nbecause = \"it rolls\"\n";

    #[test]
    fn what_is_meant_is_told_in_a_line_and_is_not_bad() {
        let all = judged(DRUM, &[("stiff", "roller", &[])]);
        assert!(all.is_good() && all.idle.is_empty() && all.meant.len() == 1, "{all}");
        let text = all.to_string();
        assert!(text.contains("`roller`") && text.contains("it rolls") && text.contains("stiff"), "{text}");
        // The same fault of another one, and another fault of the same one, are as bad as before.
        for other in [("stiff", "guard", &[] as &[&str]), ("floats", "roller", &[])] {
            let all = judged(DRUM, &[other]);
            assert!(!all.is_good() && all.meant.is_empty() && all.idle.len() == 1, "{all}");
            assert!(all.to_string().contains(FILE), "{all}");
        }
    }

    #[test]
    fn only_those_that_are_named_go() {
        let all = judged(DRUM, &[("stiff", "roller-1", &["roller-2"])]);
        assert!(all.is_good() && all.meant[0].0.others == ["roller-2"], "{all}");
        let one = DRUM.replace("\"roller\"", "\"roller-1\"");
        let all = judged(&one, &[("stiff", "roller-1", &["roller-2", "roller-3"])]);
        assert_eq!(
            (all.flaws[0].entity.as_str(), &all.flaws[0].others[..]),
            ("roller-2", &["roller-3".to_owned()][..])
        );
        assert!(all.flaws[0].what.starts_with("`roller-2` has it too") && all.meant[0].0.entity == "roller-1", "{all}");
        // Without a name it is only about the whole game, so that it never hides what nobody has seen yet.
        let whole = "[[meant]]\nfault = \"no pause\"\nbecause = \"it lasts for a minute\"\n";
        assert!(judged(whole, &[("no pause", "", &[])]).is_good());
        assert!(!judged(whole, &[("no pause", "x", &[])]).is_good());
    }

    #[test]
    fn an_answer_hides_nothing_else() {
        let mistake = |what: &str| Flaw::new(Topic::Errors, "problem", 0.85, 0.95).of("hero").what(what);
        let pair = |a: &str, b: &str| Flaw::new(Topic::World, "flickers", 0.5, 0.9).of(a).with(b).what("they flicker");
        let all = |flaws: Vec<Flaw>, fault: &str, of: &str| {
            let folder = tempfile::tempdir().unwrap();
            std::fs::create_dir(folder.path().join("assets")).unwrap();
            let text = format!("meant = [{{ fault = {fault:?}, of = {of:?}, because = \"it is so\" }}]");
            std::fs::write(folder.path().join(FILE), text).unwrap();
            let mut all = Critique { flaws, size: [1600, 900], ..Critique::default() };
            all.answer(folder.path());
            (all.flaws.len(), all.meant.len())
        };
        let two = || vec![mistake("`hero` has no clip `run` in 3 states"), mistake("`hero` fell out of the world")];
        // What the report writes for the first one is about that one.
        assert_eq!(all(two(), "problem", &two()[0].called()), (1, 1));
        assert_eq!(two()[0].called(), "`hero` has no clip `run` in");
        for short in ["hero", "a", ""] {
            assert_eq!(all(two(), "problem", short), (2, 0));
        }
        let two = || vec![pair("floor", "wall"), pair("floor", "rug")];
        assert_eq!(all(two(), "flickers", &two()[1].called()), (1, 1));
        assert_eq!(all(two(), "flickers", "floor"), (2, 0));
    }

    #[test]
    fn a_file_that_cannot_be_read_is_told_once() {
        let text = "[[meant]]\nfault = \"stiff\"\nof = \"a\"\nbecause = \"so\"\n\n[[meant]]\nfault = \"floats\"\nof = \"a\"\n\n[[meant]]\nof = \"a\"\nbecause = \"so\"\n";
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("assets")).unwrap();
        std::fs::write(folder.path().join(FILE), text).unwrap();
        let mut all = Critique { size: [1600, 900], ..Critique::default() };
        // Once in a copy of the game, and once for what was put together.
        all.answer(folder.path());
        let mut all = Critique::from_value(&all.to_value()).unwrap();
        all.answer(folder.path());
        let places: Vec<&str> = all.flaws.iter().map(|one| one.place.as_str()).collect();
        assert_eq!(places, ["assets/critic.toml:6", "assets/critic.toml:10"]);
        assert!(!all.to_string().contains("Is one of them meant?"), "{all}");
    }

    #[test]
    fn an_answer_needs_a_reason_and_a_file_that_can_be_read() {
        for (text, told) in [
            ("[[meant]]\nfault = \"stiff\"\nof = \"roller\"\n", "because"),
            ("[[meant]]\nof = \"roller\"\nbecause = \"it rolls\"\n", "fault"),
            ("[[meant]]\nfalt = \"stiff\"\n", "fault"),
            ("[[meant", ""),
        ] {
            let all = judged(text, &[("stiff", "roller", &[])]);
            let own = all.flaws.iter().find(|one| one.about == Topic::Errors).unwrap();
            assert!(own.is_bad() && own.place.starts_with(FILE) && own.to_string().contains(told), "{all}");
            assert!(all.flaws.iter().any(|one| one.fault == "stiff"), "{all}");
        }
    }
}
