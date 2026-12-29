//! The words of a text in WGSL. Its parser forgets the names of an `alias` and the order in the file, and it lets a
//! name of a game hide one of WGSL, which the text of the engine would then use too.
use agentengine_core::{Fault, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Word<'a> {
    pub text: &'a str,
    pub line: u32,
    /// How many brackets are open around it.
    pub depth: u32,
}
impl Word<'_> {
    pub fn is_name(&self) -> bool {
        self.text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
    }
}

/// Names, numbers and single signs, without the comments.
pub(super) fn words(text: &str) -> Result<Vec<Word<'_>>> {
    let fault = |line: u32, cause: &str, fix: &str| Err(Fault::new(cause).at("", line).fix(fix));
    // Any of these ends a comment for the compiler, but no line of the file.
    let odd = |c: char| matches!(c, '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let (mut out, mut line, mut depth, mut rest) = (Vec::new(), 1, 0u32, text);
    while let Some(c) = rest.chars().next() {
        let mut size = c.len_utf8();
        if odd(c) {
            return fault(line, "a sign that ends a line but is no line break", "write plain line breaks");
        } else if rest.starts_with("//") {
            size = rest.find(|c| matches!(c, '\n' | '\r') || odd(c)).unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let (from, mut open) = (line, 0);
            size = 0;
            loop {
                let here = &rest[size..];
                let Some(c) = here.chars().next() else {
                    return fault(from, "a comment without an end", "close it with */");
                };
                if odd(c) {
                    return fault(line, "a sign that ends a line but is no line break", "write plain line breaks");
                }
                line += u32::from(c == '\n');
                match here.get(..2) {
                    Some("/*") => (open, size) = (open + 1, size + 2),
                    Some("*/") => (open, size) = (open - 1, size + 2),
                    _ => size += c.len_utf8(),
                }
                if open == 0 {
                    break;
                }
            }
        } else if c == '\n' {
            line += 1;
        } else if !c.is_ascii() {
            return fault(
                line,
                &format!("the sign {c:?}"),
                "write names in the letters a to z, others only in comments",
            );
        } else if !c.is_ascii_whitespace() {
            let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            if is_part(c) {
                size = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
            }
            if matches!(c, ')' | ']' | '}') {
                depth = depth.saturating_sub(1);
            }
            out.push(Word { text: &rest[..size], line, depth });
            if matches!(c, '(' | '[' | '{') {
                depth += 1;
            }
        }
        rest = &rest[size..];
    }
    Ok(out)
}

/// What a text declares outside of its functions: the word for the kind, and the name.
pub(super) fn declared<'a>(words: &[Word<'a>]) -> Vec<(&'a str, Word<'a>)> {
    let kinds = ["fn", "struct", "const", "alias", "var", "override"];
    let mut found = Vec::new();
    for (i, word) in words.iter().enumerate().filter(|(_, w)| w.depth == 0 && kinds.contains(&w.text)) {
        // `var<private> name` has its space in between.
        let mut rest = words[i + 1..].iter();
        let mut name = rest.next();
        if name.is_some_and(|w| w.text == "<") {
            rest.find(|w| w.text == ">");
            name = rest.next();
        }
        found.extend(name.filter(|w| w.is_name()).map(|name| (word.text, *name)));
    }
    found
}
