//! Reading and writing the document that layers change. It keeps the order of its tables, and
//! numbers and dates that no JSON value can hold.
use super::budget;
use crate::file::whole;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, serde_json};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

/// The most that layers can add to the text of one file.
pub(super) const TEXT: usize = 16 << 20;

/// Stands before the spelling of a date, of `inf` and of numbers that are too large. A text of a file
/// that begins with it has it twice.
const PLAIN: char = '\0';

/// A text of a layer. What the game itself has goes through [`own`], because it has no limits.
pub(super) fn parse(path: &str, text: &str) -> Result<Value> {
    let wrong = |why: &str| Fault::new(why).at(path, 0).fix("take something out of the file");
    if text.len() > TEXT {
        return Err(wrong("a layered text exceeds 16 MiB"));
    }
    let value = own(path, text)?;
    fn bounded(value: &Value, depth: usize, left: &mut usize) -> bool {
        if depth > 48 || *left == 0 {
            return false;
        }
        *left -= 1;
        match value {
            Value::Array(items) => items.iter().all(|v| bounded(v, depth + 1, left)),
            Value::Object(table) => table.iter().all(|(k, v)| k.len() <= 1024 && bounded(v, depth + 1, left)),
            _ => true,
        }
    }
    if !bounded(&value, 0, &mut 1_000_000) {
        return Err(wrong("too many or too deeply nested fields in this layer"));
    }
    Ok(value)
}

/// A text without limits.
pub(super) fn own(path: &str, text: &str) -> Result<Value> {
    budget::step(1);
    let wrong = |why: &str, line, fix| Fault::new(why).at(path, line).fix(fix);
    if path.ends_with(".json") {
        let fix = "repair this line, so that the file is JSON again";
        return serde_json::from_str(text).map_err(|e| wrong(&e.to_string(), e.line() as u32, fix));
    }
    let table = DeTable::parse(text).map_err(|e| {
        let at = e.span().map_or(0, |span| span.start.min(text.len()));
        let line = text.as_bytes()[..at].iter().filter(|&&b| b == b'\n').count() as u32 + 1;
        wrong(e.message(), line, "repair this line, so that the file is TOML again, with lines such as `radius = 0.5`")
    })?;
    Ok(read_table(table.get_ref()))
}

fn read_table(table: &DeTable<'_>) -> Value {
    Value::Object(table.iter().map(|(key, value)| (key.get_ref().to_string(), read(value))).collect())
}

fn read(value: &Spanned<DeValue<'_>>) -> Value {
    let plain = |text: String| Value::String(format!("{PLAIN}{text}"));
    match value.get_ref() {
        DeValue::Table(table) => read_table(table),
        DeValue::Array(list) => list.iter().map(read).collect(),
        DeValue::String(text) if text.starts_with(PLAIN) => plain(text.to_string()),
        DeValue::String(text) => Value::String(text.to_string()),
        DeValue::Boolean(value) => Value::Bool(*value),
        DeValue::Integer(number) => whole(number).unwrap_or_else(|| plain(number.to_string())),
        DeValue::Float(number) => {
            let known = number.as_str().replace('_', "").parse().ok().and_then(serde_json::Number::from_f64);
            known.map_or_else(|| plain(number.to_string()), Value::Number)
        }
        DeValue::Datetime(date) => plain(date.to_string()),
    }
}

/// The text of a document. `None` if it is longer than `most`.
pub(super) fn write(path: &str, value: &Value, most: usize) -> Option<String> {
    let mut out = Writer { text: String::new(), most };
    if path.ends_with(".json") {
        out.text = value.to_string();
    } else {
        out.table(&mut String::new(), value);
    }
    (out.text.len() <= most).then_some(out.text)
}

struct Writer {
    text: String,
    most: usize,
}

impl Writer {
    /// Plain values have to stand before the first `[header]`. So a table with a plain value behind it is
    /// written in one line, and the order stays.
    fn table(&mut self, path: &mut String, table: &Value) {
        let table = table.as_object().into_iter().flatten();
        let first =
            table.clone().enumerate().filter(|(_, (_, value))| !value.is_object()).last().map_or(0, |(i, _)| i + 1);
        for (key, value) in table.clone().take(first) {
            self.key(key);
            self.text.push_str(" = ");
            self.value(value);
            self.text.push('\n');
        }
        for (key, value) in table.skip(first) {
            if self.text.len() > self.most {
                return;
            }
            let length = path.len();
            if length > 0 {
                path.push('.');
            }
            path.push_str(&name(key));
            // A table with nothing but tables needs no header of its own.
            if value.as_object().is_some_and(|inner| inner.is_empty() || inner.values().any(|v| !v.is_object())) {
                self.text.push('[');
                self.text.push_str(path);
                self.text.push_str("]\n");
            }
            self.table(path, value);
            path.truncate(length);
        }
    }

    fn key(&mut self, key: &str) {
        self.text.push_str(&name(key));
    }

    fn value(&mut self, value: &Value) {
        if self.text.len() > self.most {
            return;
        }
        match value {
            Value::Object(table) => {
                self.text.push_str("{ ");
                for (i, (key, value)) in table.iter().enumerate() {
                    self.text.push_str(if i > 0 { ", " } else { "" });
                    self.key(key);
                    self.text.push_str(" = ");
                    self.value(value);
                }
                self.text.push_str(" }");
            }
            Value::Array(list) => {
                self.text.push('[');
                for (i, value) in list.iter().enumerate() {
                    self.text.push_str(if i > 0 { ", " } else { "" });
                    self.value(value);
                }
                self.text.push(']');
            }
            Value::String(text) => match text.strip_prefix(PLAIN) {
                Some(rest) if !rest.starts_with(PLAIN) => self.text.push_str(rest),
                Some(rest) => self.text.push_str(&quoted(rest)),
                None => self.text.push_str(&quoted(text)),
            },
            Value::Number(number) => match number.as_f64().filter(|_| number.is_f64()) {
                Some(float) => self.text.push_str(&format!("{float:?}")),
                None => self.text.push_str(&number.to_string()),
            },
            Value::Bool(value) => self.text.push_str(if *value { "true" } else { "false" }),
            // No TOML file has one.
            Value::Null => self.text.push_str("{}"),
        }
    }
}

fn name(key: &str) -> std::borrow::Cow<'_, str> {
    let bare = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if bare { key.into() } else { quoted(key).into() }
}

fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() && c.is_ascii() => out.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[test]
fn a_written_document_reads_the_same_and_in_the_same_order() -> Result<()> {
    use crate::file::{File, Kind};
    let text = r#"
z = { x = 1 }
b = "$k"
a.when = 1979-05-27T07:32:00Z
a.far = inf
a.near = [-inf, nan, -0.0, 1e300, 0x10, 1_000.5]
a.huge = 123456789012345678901234567890
a.count = 18446744073709551615
a.date = [1979-05-27, 07:32:00]
q = 2
"odd key.\n" = { "" = "a\u0000b\t\"\\\n", w = "\u0000inf", v = "\u0000\u0000" }
[[last]]
x = {}
y = [{ q = 1, p = [] }]
[c.d.e]
f = true
g.h = 1
[c.i]
"#;
    let value = own("a.toml", text)?;
    let written = write("a.toml", &value, TEXT).unwrap();
    let said = |text: &str| {
        let file = File::parse("a.toml", Kind::Map, text, None);
        assert!(!file.is_broken, "{text}: {:?}", file.faults);
        (file.root.value().to_string(), file.faults.len())
    };
    assert_eq!(said(text), said(&written), "{written}");
    assert_eq!(write("a.toml", &own("a.toml", &written)?, TEXT).unwrap(), written);
    assert!(write("a.toml", &value, 40).is_none());
    Ok(())
}
