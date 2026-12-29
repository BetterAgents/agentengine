//! How deep and how large a text may be. The compiler calls itself for each part inside another one and ends the whole
//! program when its stack is full, and it writes out a constant wherever one stands. So this comes before the compiler,
//! and what it cannot follow counts as too much.
use super::scan::Word;
use agentengine_core::{Fault, Result};
use std::collections::BTreeMap;

/// Bytes of a file.
const TEXT: usize = 64 << 10;
/// A sign counts 1, a bracket [`BRACKET`], and a block or an `else if` [`BLOCK`], by the stack that each takes in a build
/// without optimization: about 7 KB for 1. So all of it finds room in 1 MB, the smallest stack that a thread has.
pub(super) const DEEP: u32 = 128;
const BRACKET: u32 = 4;
const BLOCK: u32 = 8;
/// Functions, constants, structs and aliases. The compiler goes from each one to those that it uses.
pub(super) const NAMES: usize = 256;
/// Words, with each constant, struct and alias written out where its name stands.
pub(super) const WORDS: u32 = 32 << 10;

pub(super) fn length(text: &str) -> Result<()> {
    if text.len() <= TEXT {
        return Ok(());
    }
    Err(Fault::new(format!("{} KiB, a surface function has at most {}", text.len().div_ceil(1024), TEXT >> 10))
        .at("", 1)
        .fix("leave out what `surface` does not use"))
}

/// What is open: a bracket, a block or the file.
#[derive(Default)]
struct Open {
    /// What it counts itself.
    cost: u32,
    /// Signs since the last comma or statement in it.
    own: u32,
    /// The deepest bracket since then with its cost. A part of an expression is in one of them only.
    inner: u32,
    /// Of the parts before.
    most: u32,
    /// `<` without its `>`. A comma in there may stand between the types of a template, and what is around it goes on.
    angles: u32,
}
impl Open {
    fn part(&mut self) {
        (self.most, self.own, self.inner, self.angles) = (self.deep(), 0, 0, 0);
    }
    fn deep(&self) -> u32 {
        self.most.max(self.own + self.inner)
    }
}

/// No path from the file down to a number may take more than [`DEEP`].
pub(super) fn deep(words: &[Word]) -> Result<()> {
    // `around` is what the open ones have without the innermost.
    let (mut open, mut around) = (vec![Open::default()], 0);
    for (i, word) in words.iter().enumerate() {
        let before = i.checked_sub(1).map_or("", |i| words[i].text);
        let Some(here) = open.last_mut() else { break };
        // Only an `else` belongs to the block before it.
        if before == "}" && word.text != "else" {
            here.part();
        }
        match word.text {
            ";" => here.part(),
            "," if here.angles == 0 => here.part(),
            "," | ":" => {}
            "(" | "[" | "{" => {
                // `a[1][2]` looks into what `a[1]` gives, so each one is around those before it.
                here.own += u32::from(word.text == "[");
                let cost = if word.text == "{" { BLOCK } else { BRACKET };
                around += here.own + cost;
                open.push(Open { cost, ..Open::default() });
            }
            ")" | "]" | "}" => {
                // One too many is a mistake for the compiler to tell.
                if open.len() > 1
                    && let Some(inner) = open.pop()
                    && let Some(here) = open.last_mut()
                {
                    around -= here.own + inner.cost;
                    here.inner = here.inner.max(inner.cost + inner.deep());
                }
            }
            // The compiler puts it into the block that an `else` would have. One with a block counts by that.
            "else" => here.own += if words.get(i + 1).is_some_and(|w| w.text == "if") { BLOCK } else { 0 },
            // The point in a number.
            "." if before.starts_with(|c: char| c.is_ascii_digit()) => {}
            sign if !sign.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') => {
                here.own += 1;
                match sign {
                    "<" => here.angles += 1,
                    ">" => here.angles = here.angles.saturating_sub(1),
                    _ => {}
                }
            }
            _ => {}
        }
        if around + open.last().map_or(0, |here| here.own + here.inner) > DEEP {
            let cause = format!(
                "too deep: a sign counts 1, a bracket {BRACKET}, a block or an `else if` {BLOCK}, and at most {DEEP} may be in each other"
            );
            let fix = "give a part of it its own `let` or function, and write many `else if` as a `switch`";
            return Err(Fault::new(cause).at("", word.line).fix(fix));
        }
    }
    Ok(())
}

/// What a name stands for.
#[derive(Default)]
struct Named<'a> {
    parts: Vec<&'a [Word<'a>]>,
    line: u32,
    size: Size,
}
#[derive(Clone, Copy, Default)]
enum Size {
    #[default]
    Unknown,
    /// Its parts are being counted.
    Open,
    Known(u32),
}

/// Two of two of two, and a short text is more than any memory.
pub(super) fn written_out(words: &[Word]) -> Result<()> {
    let (mut all, mut count) = (BTreeMap::<&str, Named>::new(), 0);
    for (i, pair) in words.windows(2).enumerate() {
        let (kind, name) = (pair[0].text, pair[1]);
        if !matches!(kind, "fn" | "const" | "alias" | "struct") || !name.is_name() {
            continue;
        }
        count += 1;
        if count > NAMES {
            let cause = format!("more than {NAMES} functions, constants, structs and aliases");
            return Err(Fault::new(cause).at("", name.line).fix("leave out what `surface` does not use"));
        }
        if kind != "fn" {
            let rest = &words[i + 2..];
            let end = if kind == "struct" { "}" } else { ";" };
            let own = rest.iter().position(|w| w.text == end).unwrap_or(rest.len());
            // A name can be there twice, in two functions. Then it counts as both.
            let named = all.entry(name.text).or_default();
            named.parts.push(&rest[..own]);
            named.line = name.line;
        }
    }
    let mut whole = 0u32;
    for (i, word) in words.iter().enumerate() {
        whole = whole.saturating_add(size(words, i, &mut all)?);
        if whole > WORDS {
            let cause = format!("more than {WORDS} words with each constant, struct and alias written out");
            let fix = format!("use fewer that are made of others, or make them smaller, such as `{}`", word.text);
            return Err(Fault::new(cause).at("", word.line).fix(fix));
        }
    }
    Ok(())
}
/// Of one word. No more than [`NAMES`] are in each other.
fn size<'a>(words: &[Word<'a>], i: usize, all: &mut BTreeMap<&'a str, Named<'a>>) -> Result<u32> {
    // The name of a member is no use of a constant.
    let is_member =
        i.checked_sub(1).is_some_and(|i| words[i].text == ".") || words.get(i + 1).is_some_and(|w| w.text == ":");
    let Some(named) = all.get_mut(words[i].text).filter(|_| !is_member) else { return Ok(1) };
    match named.size {
        Size::Known(size) => return Ok(size),
        Size::Open => {
            let cause = format!("`{}` is made of itself", words[i].text);
            return Err(Fault::new(cause).at("", named.line).fix("give the inner one another name"));
        }
        Size::Unknown => named.size = Size::Open,
    }
    let mut sum = 1u32;
    for part in std::mem::take(&mut named.parts) {
        for i in 0..part.len() {
            sum = sum.saturating_add(size(part, i, all)?);
        }
    }
    if let Some(named) = all.get_mut(words[i].text) {
        named.size = Size::Known(sum);
    }
    Ok(sum)
}
