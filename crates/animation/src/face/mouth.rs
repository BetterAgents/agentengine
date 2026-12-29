//! The text that ties the mouth of a figure to a recording.
use agentengine_core::{
    Fault, Result, closest,
    table::{self, Problems},
};
use agentengine_reflect::{Reader, Reflect, Value};
use std::fmt::Write;

/// In the order of the shape numbers in [`Mouth::keys`].
pub const SHAPES: [&str; 15] =
    ["sil", "PP", "FF", "TH", "DD", "kk", "CH", "SS", "nn", "RR", "aa", "E", "ih", "oh", "ou"];

/// Bytes in a mouth file. It can come from somebody whom nobody knows.
const LONGEST: usize = 1 << 20;
/// Keys in it. A voice needs about ten in a second, so that is more than an hour.
const MOST: usize = 65_536;

/// The movements of the mouth, in time order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mouth {
    /// Seconds, index in [`SHAPES`], and strength from 0 to 1.
    pub keys: Vec<(f32, u8, f32)>,
}

/// What the tool knows about the recording. Omit `sound` for a file edited by hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MouthHead {
    pub sound: Option<String>,
    pub text: Option<String>,
    pub language: Option<String>,
    pub score: Option<f32>,
}

#[derive(Reflect)]
struct File {
    #[reflect(default)]
    sound: Option<String>,
    #[reflect(default)]
    text: Option<String>,
    #[reflect(default)]
    language: Option<String>,
    #[reflect(default, min = 0, max = 1)]
    score: Option<f32>,
    keys: String,
}

impl Mouth {
    /// Read a `.mouth.toml` file. The name is for faults only.
    pub fn read(name: &str, text: &str) -> Result<Self> {
        Self::read_with_head(name, text).map(|(mouth, _)| mouth)
    }

    /// Keep the header too, for checking whether the recording has changed.
    pub fn read_with_head(name: &str, text: &str) -> Result<(Self, MouthHead)> {
        let first = |faults: Vec<Fault>| {
            let mut fault = faults.into_iter().next().unwrap_or_else(|| Fault::new("cannot read the mouth file"));
            fault.file = name.into();
            fault
        };
        if text.len() > LONGEST {
            return Err(Fault::new("a mouth file has at most 1 MiB").at(name, 0).fix("split the recording"));
        }
        let value: Value = table::parse("mouth.toml", text).map_err(first)?;
        let mut problems = Problems::default();
        // TOML has no null. A present null here came from a non-finite number, not an omitted header.
        // In particular, an absent sound hash is what protects a hand-edited file.
        for key in ["sound", "text", "language", "score"] {
            if value.get(key).is_some_and(Value::is_null) {
                let fix = if key == "score" { "use a finite score from 0 to 1" } else { "write a quoted string" };
                problems.at(key, format!("invalid `{key}` in a mouth file"), fix);
            }
        }
        let mut reader = Reader::strict();
        let file = File::from_value(&value, &mut reader);
        for problem in reader.take_problems() {
            let key = problem.key.unwrap_or_else(|| problem.path.replace('/', "."));
            problems.at(key, problem.cause, problem.fix);
        }
        let faults = problems.faults("mouth.toml", text);
        let Some(File { sound, text: words, language, score, keys }) = file.filter(|_| faults.is_empty()) else {
            return Err(first(faults));
        };
        let keys = read_keys(&keys).map_err(|fault| {
            let mut problems = Problems::default();
            problems.at("keys", fault.cause, fault.fix);
            first(problems.faults("mouth.toml", text))
        })?;
        Ok((Self { keys }, MouthHead { sound, text: words, language, score }))
    }

    /// Write the keys with the shape names. A strength left out means 1.
    pub fn write(&self, head: &MouthHead) -> String {
        let mut out = String::new();
        for (key, value) in [("sound", &head.sound), ("text", &head.text), ("language", &head.language)] {
            if let Some(value) = value {
                // A JSON string is a TOML basic string once DEL too is escaped.
                let quoted = Value::from(value.as_str()).to_string().replace('\x7f', "\\u007f");
                let _ = writeln!(out, "{key} = {quoted}");
            }
        }
        if let Some(score) = head.score {
            let _ = writeln!(out, "score = {score}");
        }
        out.push_str("keys = \"");
        for (i, &(time, shape, strength)) in self.keys.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            let name = SHAPES.get(usize::from(shape)).copied().unwrap_or("?");
            let _ = write!(out, "{time} {name}");
            if strength != 1. {
                let _ = write!(out, " {strength}");
            }
        }
        out.push_str("\"\n");
        out
    }
}

fn read_keys(text: &str) -> Result<Vec<(f32, u8, f32)>> {
    let mut keys = Vec::new();
    if text.trim().is_empty() {
        return Ok(keys);
    }
    let mut last = 0.;
    for (i, key) in text.split(',').enumerate() {
        let wrong = |why: &str| Fault::new(format!("mouth key {} {why}", i + 1));
        if i == MOST {
            return Err(wrong(&format!("is one too many, a mouth has at most {MOST}")).fix("split the recording"));
        }
        let mut words = key.split_whitespace();
        let (Some(second), Some(name), strength, None) = (words.next(), words.next(), words.next(), words.next())
        else {
            return Err(wrong("needs a time, a shape and optionally a strength").fix("write `0.13 ou .8` or `0.21 DD`"));
        };
        let Some(time) = second.parse::<f32>().ok().filter(|t| t.is_finite() && *t >= last) else {
            return Err(wrong(&format!("has time `{second}`")).fix("give nonnegative seconds in time order"));
        };
        let Some(shape) = SHAPES.iter().position(|known| known.eq_ignore_ascii_case(name)) else {
            return Err(wrong(&format!("has unknown shape `{name}`")).fix(closest(name, SHAPES.into_iter())));
        };
        let strength = strength.unwrap_or("1");
        let Some(strength) = strength.parse::<f32>().ok().filter(|s| (0.0..=1.0).contains(s)) else {
            return Err(wrong(&format!("has strength `{strength}`")).fix("use a strength from 0 to 1"));
        };
        keys.push((time, shape as u8, strength));
        last = time;
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_written_and_generated_keys_agree() {
        let keys = r#"keys = "0.00 sil, 0.07 PP, 0.13 ou .8, 0.21 DD""#;
        let (mouth, head) = Mouth::read_with_head("line", keys).unwrap();
        assert_eq!(head, MouthHead::default());
        assert_eq!(mouth.keys, [(0., 0, 1.), (0.07, 1, 1.), (0.13, 14, 0.8), (0.21, 4, 1.)]);
        let head = MouthHead {
            sound: Some("1234".into()),
            text: Some("A \"word\".\n\\\x7f 日本語".into()),
            language: Some("en".into()),
            score: Some(0.86),
        };
        let encoded = mouth.write(&head);
        assert_eq!(Mouth::read_with_head("line.mouth.toml", &encoded).unwrap(), (mouth, head));
        let all = Mouth { keys: (0..15).map(|n| (f32::from(n) / 17., n, 1.)).collect() };
        let hand = all.write(&MouthHead::default());
        assert!(!hand.contains("sound"));
        assert_eq!(Mouth::read("line", &hand).unwrap(), all);
    }

    #[test]
    fn a_nonfinite_header_is_never_an_omitted_field() {
        for field in ["sound = nan", "text = -nan", "language = +inf", "score = -inf"] {
            let fault = Mouth::read("line.mouth.toml", &format!("# comment\n{field}\nkeys = '0 PP'")).unwrap_err();
            assert_eq!((fault.file.as_str(), fault.line), ("line.mouth.toml", 2), "{fault}");
            assert!(!fault.fix.is_empty(), "{fault}");
        }
    }

    #[test]
    fn bad_keys_name_the_file_line_and_a_fix() {
        for keys in ["0", "-1 sil", "inf PP", "NaN sil", "0 aa 2", "1 E NaN", "0 E 1 more", "1 PP, .5 FF", "0 PPP"] {
            let fault = Mouth::read("line.mouth.toml", &format!("# comment\nkeys = '{keys}'")).unwrap_err();
            assert_eq!((fault.file.as_str(), fault.line), ("line.mouth.toml", 2), "{fault}");
            assert!(!fault.fix.is_empty());
            if keys == "0 PPP" {
                assert!(fault.fix.contains("PP"), "{fault}");
            }
        }
        let keys = |count: usize| format!("keys = '{}'", vec!["0 aa"; count].join(","));
        assert_eq!(Mouth::read("line", &keys(MOST)).unwrap().keys.len(), MOST);
        assert!(Mouth::read("line", &keys(MOST + 1)).unwrap_err().cause.contains("65537"));
        let long = format!("# {}\nkeys = '0 aa'", "x".repeat(LONGEST));
        assert!(Mouth::read("line", &long).unwrap_err().cause.contains("1 MiB"));
        for text in ["", "keys = [0]", "keys = '", "key = '0 PP'", "score = 2\nkeys = '0 PP'"] {
            assert!(Mouth::read("line", text).is_err(), "{text}");
        }
    }
}
