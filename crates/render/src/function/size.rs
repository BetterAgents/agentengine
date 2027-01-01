//! How deep and how large a text may be. The compiler calls itself for each part inside another one and ends the whole
//! program when its stack is full, and it writes out a constant wherever one stands. So this comes before the compiler,
//! and what it cannot follow counts as too much.
use super::{count::TABLES, scan::Word};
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
/// Words, with each constant, struct and alias written out where its name stands, and each array as long as it is.
pub(super) const WORDS: u32 = 256 << 10;

pub(super) fn length(text: &str) -> Result<()> {
    if text.len() <= TEXT {
        return Ok(());
    }
    Err(Fault::new(format!("{} KiB, the file of a function has at most {}", text.len().div_ceil(1024), TEXT >> 10))
        .at("", 1)
        .fix("leave out what the function does not use"))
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

/// Two of two of two, and a short text is more than any memory. An array of zeros is too: the compiler writes it out for
/// `array<f32, 9>() + 1.0`, and only then says that there is no such sum.
pub(super) fn written_out(words: &[Word]) -> Result<()> {
    let (mut all, mut count, whole) = (BTreeMap::<&str, Named>::new(), 0, constants(words));
    for (i, pair) in words.windows(2).enumerate() {
        let (kind, name) = (pair[0].text, pair[1]);
        if !matches!(kind, "fn" | "const" | "alias" | "struct") || !name.is_name() {
            continue;
        }
        count += 1;
        if count > NAMES {
            let cause = format!("more than {NAMES} functions, constants, structs and aliases");
            return Err(Fault::new(cause).at("", name.line).fix("leave out what the function does not use"));
        }
        if kind != "fn" {
            // A name can be there twice, in two functions. Then it counts as both.
            let named = all.entry(name.text).or_default();
            named.parts.push(until(&words[i + 2..], if kind == "struct" { "}" } else { ";" }));
            named.line = name.line;
        }
    }
    let mut sum = 0u32;
    for (i, word) in words.iter().enumerate() {
        sum = sum.saturating_add(size(words, i, &whole, &mut all)?);
        if sum > WORDS {
            let cause = format!("more than {WORDS} words with each constant, struct, alias and array written out");
            let fix = format!("name `{}` in one helper and call that, or make it smaller", word.text);
            return Err(Fault::new(cause).at("", word.line).fix(fix));
        }
    }
    Ok(())
}
fn until<'a, 'b>(words: &'b [Word<'a>], end: &str) -> &'b [Word<'a>] {
    &words[..words.iter().position(|w| w.text == end).unwrap_or(words.len())]
}
/// Of one word. No more than [`NAMES`] are in each other.
fn size<'a>(
    words: &[Word<'a>],
    i: usize,
    whole: &BTreeMap<&str, Option<u32>>,
    all: &mut BTreeMap<&'a str, Named<'a>>,
) -> Result<u32> {
    let word = words[i].text;
    if word == "array" {
        let length = template(&words[i + 1..]).and_then(|(_, length)| constant(length, whole));
        return Ok(length.unwrap_or(0).saturating_add(1));
    }
    // The name of a member is no use of a constant.
    let is_member =
        i.checked_sub(1).is_some_and(|i| words[i].text == ".") || words.get(i + 1).is_some_and(|w| w.text == ":");
    let Some(named) = all.get_mut(word).filter(|_| !is_member) else { return Ok(1) };
    match named.size {
        Size::Known(size) => return Ok(size),
        Size::Open => {
            let cause = format!("`{word}` is made of itself");
            return Err(Fault::new(cause).at("", named.line).fix("give the inner one another name"));
        }
        Size::Unknown => named.size = Size::Open,
    }
    let mut sum = 1u32;
    for part in std::mem::take(&mut named.parts) {
        for i in 0..part.len() {
            sum = sum.saturating_add(size(part, i, whole, all)?);
        }
    }
    if let Some(named) = all.get_mut(word) {
        named.size = Size::Known(sum);
    }
    Ok(sum)
}

/// No type may hold more than [`TABLES`] numbers. Comes after [`written_out`], so no type is a part of itself.
pub(super) fn types(words: &[Word]) -> Result<()> {
    let whole = constants(words);
    let mut own = BTreeMap::new();
    for (i, pair) in words.windows(2).enumerate() {
        match pair[0].text {
            "alias" => drop(own.insert(pair[1].text, until(&words[i + 2..], ";"))),
            "struct" => drop(own.insert(pair[1].text, until(&words[i + 2..], "}"))),
            _ => {}
        }
    }
    for (i, word) in words.iter().enumerate() {
        let before = i.checked_sub(1).map_or("", |i| words[i].text);
        // `array(1, 2)` has its parts in the text.
        let is_array = word.text == "array" && words.get(i + 1).is_none_or(|w| w.text != "(");
        let many = match before {
            "alias" | "struct" => numbers(&words[i..], &whole, &own),
            _ if is_array => numbers(&words[i..], &whole, &own),
            _ => continue,
        };
        let fault = |cause: String, fix: String| Err(Fault::new(cause).at("", word.line).fix(fix));
        match many {
            Some(many) if many <= TABLES => {}
            Some(_) => {
                return fault(format!("a type with more than {TABLES} numbers"), "make the array shorter".into());
            }
            None if is_array => {
                let fix = "write `array<f32, 8>`, and the length as a number or as a constant that is just a number";
                return fault("an array of a length that has to be calculated".into(), fix.into());
            }
            // The array in it has its own line.
            None => {}
        }
    }
    Ok(())
}
/// In a value of the type that begins here. None if an array in it does not say its length.
fn numbers(words: &[Word], whole: &BTreeMap<&str, Option<u32>>, own: &BTreeMap<&str, &[Word]>) -> Option<u32> {
    let name = words.first()?.text;
    if name == "array" {
        let (base, length) = template(&words[1..])?;
        // Without a length it can have no value.
        let length = if length.is_empty() { 1 } else { constant(length, whole)? };
        return Some(numbers(base, whole, own)?.saturating_mul(length));
    }
    if let Some(parts) = own.get(name) {
        return match parts.first()?.text {
            "=" => numbers(&parts[1..], whole, own),
            _ => (parts.iter().enumerate().filter(|(_, w)| w.text == ":"))
                .try_fold(0u32, |sum, (i, _)| Some(sum.saturating_add(numbers(&parts[i + 1..], whole, own)?))),
        };
    }
    let mut sides = name.bytes().filter(u8::is_ascii_digit).map(|c| u32::from(c - b'0'));
    let is_many = name.starts_with("vec") || name.starts_with("mat");
    Some(if is_many { sides.next().unwrap_or(4) * sides.next().unwrap_or(1) } else { 1 })
}
/// The type and the length in `<f32, 8>`. Only names, numbers and templates may stand there.
fn template<'a, 'b>(words: &'b [Word<'a>]) -> Option<(&'b [Word<'a>], &'b [Word<'a>])> {
    let (mut open, mut commas) = (0u32, Vec::new());
    for (i, word) in words.iter().enumerate() {
        match word.text {
            "<" => open += 1,
            ">" if open > 1 => open -= 1,
            ">" if open == 1 => {
                return match commas[..] {
                    [] => Some((&words[1..i], &[])),
                    [from] if from + 1 < i => Some((&words[1..from], &words[from + 1..i])),
                    // `<f32, 8,>`
                    [from, to] if from + 1 < to && to + 1 == i => Some((&words[1..from], &words[from + 1..to])),
                    _ => None,
                };
            }
            "," if open == 1 => commas.push(i),
            "," if open > 1 => {}
            text if open > 0 && text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') => {}
            _ => return None,
        }
    }
    None
}
/// What a length is: a number, or the name of a constant that is one. Nothing is calculated.
fn constant(length: &[Word], whole: &BTreeMap<&str, Option<u32>>) -> Option<u32> {
    let [one] = length else { return None };
    number(one.text).or_else(|| whole.get(one.text).copied().flatten())
}
fn number(text: &str) -> Option<u32> {
    let text = text.strip_suffix(['u', 'i']).unwrap_or(text);
    match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}
/// The constants that are written as a whole number. Of two with the same name the larger one counts, if both are.
fn constants<'a>(words: &[Word<'a>]) -> BTreeMap<&'a str, Option<u32>> {
    let mut all = BTreeMap::new();
    for (i, _) in words.iter().enumerate().filter(|(_, w)| w.text == "const") {
        let Some(name) = words.get(i + 1) else { break };
        let own: Vec<_> = until(&words[i + 2..], ";").iter().take(5).map(|w| w.text).collect();
        let value = match own[..] {
            ["=", value] | [":", _, "=", value] => number(value),
            _ => None,
        };
        all.entry(name.text)
            .and_modify(|known: &mut Option<u32>| *known = known.zip(value).map(|(a, b)| a.max(b)))
            .or_insert(value);
    }
    all
}
