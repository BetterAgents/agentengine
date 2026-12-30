//! The surface function of a game: `fn surface(at: Point) -> Look` in a file of its own, see `include/point.wgsl`. The
//! engine writes the shader around it. All that can be wrong with one is found here, without a card.
mod count;
mod scan;
mod size;

use agentengine_core::{Fault, Result, closest};
use scan::{Word, declared, words};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};
use wgpu::naga::{self, Handle, Span};

/// What a function may calculate for a pixel, with all calls counted and dear steps more than once. Loops there are none.
pub const OPERATIONS: u32 = 512;
/// In a game with all its mods. Each one is compiled for every way that a picture is drawn.
pub const FUNCTIONS: usize = 16;
/// One row of a material.
pub const NUMBERS: usize = 4;

const POINT: &str = "include/point.wgsl";
const NOISE: &str = "include/noise.wgsl";
/// No such folder: from there comes the text of the engine alone. The renderer has that of the project.
const NOWHERE: &str = "/agentengine";
const SIGNATURE: &str = "write `fn surface(at: Point) -> Look`";

/// A function that has passed every check. There is no other way to get one.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    name: String,
    file: String,
    text: Arc<str>,
    numbers: Vec<(String, f32)>,
    operations: u32,
}

/// What [`Function::read`] has understood, for a further check. The text of the author comes first in the module, so that
/// its places are those in the file.
pub struct Read<'a> {
    pub file: &'a str,
    pub text: &'a str,
    pub module: &'a naga::Module,
    pub info: &'a naga::valid::ModuleInfo,
    pub surface: Handle<naga::Function>,
    /// With all calls counted. A step that is dear for the card counts more than once.
    pub operations: u32,
    /// The same for each function of the module.
    each: &'a [u32],
    pub numbers: &'a [(String, f32)],
}
impl Read<'_> {
    pub fn fault(&self, at: Span, cause: impl Into<String>, fix: impl Into<String>) -> Fault {
        Fault::new(cause).at(self.file, line(self.text, at)).fix(fix)
    }
}
/// 0 outside of the text.
fn line(text: &str, at: Span) -> u32 {
    let from = at.to_range().map_or(usize::MAX, |range| range.start);
    text.as_bytes().get(..from).map_or(0, |before| before.iter().filter(|b| **b == b'\n').count() as u32 + 1)
}

impl Function {
    /// `name` is that of the shader in a material, `file` stands in the faults. `check` can refuse what is fine for others.
    pub fn read(name: &str, file: &str, text: &str, check: &dyn Fn(&Read) -> Result<()>) -> Result<Self> {
        if agentengine_gpu::library(&format!("{name}.wgsl")).is_some() {
            return Err(Fault::new(format!("`{name}` is a shader of the engine"))
                .at(file, 0)
                .fix("give the file another name"));
        }
        let here = |fault: Fault| {
            let line = fault.line;
            fault.at(file, line)
        };
        size::length(text).map_err(here)?;
        let numbers = first_line(text).map_err(here)?;
        let words = words(text).map_err(here)?;
        size::deep(&words).and_then(|()| size::written_out(&words)).map_err(here)?;
        names(&words).and_then(|()| size::types(&words)).map_err(here)?;

        // The text of the author first: then all lines are right.
        let joined = format!("{text}\n;{}{}{}", made(&numbers), engine(POINT), engine(NOISE));
        let module = naga::front::wgsl::parse_str(&joined).map_err(|e| {
            let at = e.labels().next().map_or(Span::UNDEFINED, |(span, _)| span);
            let cause = e.message().to_owned();
            let fix = advice(&cause, &words, &numbers);
            Fault::new(cause).at(file, line(text, at)).fix(fix)
        })?;
        let surface = signature(&module, &words).map_err(here)?;
        let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default());
        let info = validator.validate(&module).map_err(|e| {
            // It names the function and the place in it. The smallest one says most.
            let own = e.spans().map(|(span, _)| *span).filter(|span| line(text, *span) > 0);
            let at = own.min_by_key(|span| span.to_range().map(|range| range.len())).unwrap_or_default();
            let mut inner: &dyn std::error::Error = e.as_inner();
            while let Some(next) = inner.source() {
                inner = next;
            }
            let there = at.to_range().and_then(|range| text.get(range)).and_then(|there| there.lines().next());
            let there = there.map(|there| format!(", at `{there}`")).unwrap_or_default();
            Fault::new(format!("{inner}{there}")).at(file, line(text, at)).fix("correct the WGSL there")
        })?;
        let each = count::operations(&module, &info);
        let operations = each.get(surface.index()).copied().unwrap_or(u32::MAX);
        let read =
            Read { file, text, module: &module, info: &info, surface, operations, each: &each, numbers: &numbers };
        count::limits(&read)?;
        check(&read)?;
        let function = Self { name: name.into(), file: file.into(), text: text.into(), numbers, operations };
        function.whole(Path::new(NOWHERE))?;
        Ok(function)
    }
    /// The shader with this function in it, from the includes that this folder has.
    pub(crate) fn whole(&self, folder: &Path) -> Result<agentengine_gpu::Reflected> {
        let text = format!("{}\n{}", self.text, made(&self.numbers));
        agentengine_gpu::reflect_with(shell(folder), &self.file, &text)
    }
    /// Whether it also goes together with the shaders of a project. Its files in `include` come before those of the engine.
    pub fn fits(&self, folder: &Path) -> Result<()> {
        self.whole(folder).map(drop)
    }
    /// What [`Material::shader`](crate::Material::shader) says of a material with the function of this name. No shader of
    /// the engine or of a project is called like that.
    pub fn shader(name: &str) -> String {
        format!("surface/{name}")
    }
    /// The function behind such a name.
    pub fn named(shader: &str) -> Option<&str> {
        shader.strip_prefix("surface/")
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn file(&self) -> &str {
        &self.file
    }
    /// What its author has written.
    pub fn text(&self) -> &str {
        &self.text
    }
    /// The names of its numbers with their usual values, in the order of the first line.
    pub fn numbers(&self) -> &[(String, f32)] {
        &self.numbers
    }
    /// What it calculates for a pixel, at most [`OPERATIONS`].
    pub fn operations(&self) -> u32 {
        self.operations
    }
    /// Whether a game can have all of these. Its own come first, then those of its mods in their order.
    pub fn check_all(all: &[Self]) -> Result<()> {
        let Some(late) = all.get(FUNCTIONS) else { return Ok(()) };
        let names: Vec<_> = all[..FUNCTIONS].iter().map(|f| f.name.as_str()).collect();
        let cause =
            format!("a game has at most {FUNCTIONS} surface functions with its mods, and `{}` is one more", late.name);
        Err(Fault::new(cause)
            .at(late.file.as_str(), 0)
            .fix(format!("give one of them numbers instead of a second file, or remove one: {}", names.join(", "))))
    }
}

/// The names and usual values of the numbers.
fn first_line(text: &str) -> Result<Vec<(String, f32)>> {
    const FIX: &str = "write the first line as `//! numbers heat=1 size=2`";
    for (i, line) in text.lines().enumerate().skip(1) {
        if line.trim_start().starts_with("//! numbers") {
            return Err(Fault::new("numbers that are not in the first line").at("", i as u32 + 1).fix(FIX));
        }
    }
    let Some(said) = text.lines().next().and_then(|line| line.strip_prefix("//!")) else { return Ok(vec![]) };
    let fault = |cause: String| Err(Fault::new(cause).at("", 1).fix(FIX));
    if said.trim_start().starts_with("pass=") {
        return Err(Fault::new("this is a whole shader and no surface function")
            .at("", 1)
            .fix("remove the line with `pass=`, and write only `fn surface(at: Point) -> Look`"));
    }
    let mut all = said.split_ascii_whitespace();
    if all.next() != Some("numbers") {
        return fault("a first line with `//!` that names no numbers".into());
    }
    let mut numbers: Vec<(String, f32)> = Vec::new();
    for word in all {
        let Some((name, value)) = word.split_once('=') else { return fault(format!("`{word}` has no value")) };
        let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !name.contains("__")
            && !naga::keywords::wgsl::RESERVED.contains(&name);
        if !is_name {
            return fault(format!("`{name}` cannot be the name of a number"));
        }
        if numbers.iter().any(|(known, _)| known == name) {
            return fault(format!("the number `{name}` is there twice"));
        }
        match value.parse::<f32>() {
            Ok(value) if value.is_finite() => numbers.push((name.into(), value)),
            _ => return fault(format!("`{value}` is no number for `{name}`")),
        }
    }
    if numbers.len() > NUMBERS {
        return fault(format!("{} numbers, a shader has at most {NUMBERS}", numbers.len()));
    }
    Ok(numbers)
}

/// `Numbers` as the function sees it, and how the engine makes one from the row of the material.
fn made(numbers: &[(String, f32)]) -> String {
    let (mut members, mut values) = (String::new(), Vec::new());
    for ((name, _), part) in numbers.iter().zip(["x", "y", "z", "w"]) {
        members += &format!("{name}: f32, ");
        values.push(format!("row.{part}"));
    }
    if numbers.is_empty() {
        (members, values) = ("none: f32".into(), vec!["row.x".into()]);
    }
    format!(
        "struct Numbers {{ {members} }}\nfn ae_numbers(row: vec4f) -> Numbers {{ return Numbers({}); }}\n",
        values.join(", ")
    )
}

fn shell(folder: &Path) -> PathBuf {
    folder.join("include/function.wgsl")
}
fn engine(file: &str) -> &'static str {
    agentengine_gpu::library(file).unwrap_or_default()
}

/// All names that the text around a function declares.
fn around() -> &'static BTreeSet<String> {
    static AROUND: OnceLock<BTreeSet<String>> = OnceLock::new();
    AROUND.get_or_init(|| {
        let text = agentengine_gpu::unchecked(shell(Path::new(NOWHERE))).unwrap_or_default();
        let all = scan::words(&text).unwrap_or_default();
        declared(&all).into_iter().map(|(_, name)| name.text.to_owned()).collect()
    })
}
/// What the author declares may not hide anything that the text around it uses.
fn names(words: &[Word]) -> Result<()> {
    let around = around();
    let fault = |word: &Word, cause: String, fix: &str| Err(Fault::new(cause).at("", word.line).fix(fix));
    const ONLY: &str = "use only what is in Point";
    for (i, word) in words.iter().enumerate() {
        let next = words.get(i + 1);
        match word.text {
            "#" => return fault(word, "an include".into(), "write what it needs into this file"),
            "@" if word.depth == 0 && next.is_some_and(|w| w.text != "must_use") => {
                let name = next.map_or("", |w| w.text);
                return fault(word, format!("an attribute: @{name}"), "the engine has the entry points and bindings");
            }
            kind @ ("enable" | "requires" | "diagnostic") if word.depth == 0 => {
                return fault(word, format!("a directive: {kind}"), "a surface function needs none");
            }
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    for (kind, name) in declared(words) {
        let text = name.text;
        if matches!(kind, "var" | "override") {
            return fault(&name, format!("a global: {text}"), ONLY);
        }
        let of_wgsl = naga::keywords::wgsl::BUILTIN_IDENTIFIERS.contains(&text) || is_short(text);
        if of_wgsl || text.starts_with("ae_") || around.contains(text) {
            let who = if of_wgsl { "WGSL" } else { "the engine" };
            return fault(&name, format!("{who} has a `{text}` too"), "give yours another name");
        }
        if !seen.insert(text) {
            return fault(&name, format!("`{text}` is there twice"), "give one of them another name");
        }
    }
    Ok(())
}
/// `vec3f` and `mat4x4f`, which the list of the compiler leaves out.
fn is_short(name: &str) -> bool {
    let Some((kind, "f" | "h" | "i" | "u")) = name.split_at_checked(name.len().saturating_sub(1)) else { return false };
    (kind.starts_with("vec") || kind.starts_with("mat")) && naga::keywords::wgsl::BUILTIN_IDENTIFIERS.contains(&kind)
}

fn signature(module: &naga::Module, words: &[Word]) -> Result<Handle<naga::Function>> {
    let found = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some("surface"));
    let Some((handle, function)) = found else {
        return Err(Fault::new("there is no function `surface`").at("", 1).fix(SIGNATURE));
    };
    let is = |ty: Handle<naga::Type>, name: &str| module.types[ty].name.as_deref() == Some(name);
    let takes = matches!(function.arguments.as_slice(), [at] if is(at.ty, "Point") && at.binding.is_none());
    let gives = function.result.as_ref().is_some_and(|out| is(out.ty, "Look") && out.binding.is_none());
    if takes && gives {
        return Ok(handle);
    }
    let from = declared(words).iter().find(|(kind, w)| *kind == "fn" && w.text == "surface").map(|(_, w)| *w);
    let after = words.iter().skip_while(|w| Some(**w) != from).take_while(|w| w.text != "{");
    let written: Vec<_> = after.map(|w| w.text).collect();
    let cause = format!("the engine cannot call `fn {}`", written.join(" "));
    Err(Fault::new(cause).at("", from.map_or(1, |w| w.line)).fix(SIGNATURE))
}

/// The name that was probably meant, if the compiler does not know one.
fn advice(cause: &str, words: &[Word], numbers: &[(String, f32)]) -> String {
    const POINT: &str = "place, own, uv, normal, eye, color, metallic, roughness, light, pixel, my, time";
    let mut parts = cause.split('`');
    let (before, name) = (parts.next().unwrap_or_default(), parts.next());
    let Some(name) = name.filter(|name| !name.is_empty()) else { return "correct the WGSL there".into() };
    let near = |known: &mut dyn Iterator<Item = &str>| {
        Some(closest(name, known)).filter(|advice| advice.starts_with("did you mean"))
    };
    if before.contains("field accessor") {
        let fields = POINT.split(", ").chain(numbers.iter().map(|(name, _)| name.as_str()));
        return near(&mut fields.into_iter()).unwrap_or_else(|| format!("Point has {POINT}"));
    }
    if !before.contains("identifier") {
        return "correct the WGSL there".into();
    }
    let own = words.windows(2).filter_map(|pair| {
        let is_new = ["fn", "struct", "const", "alias", "let", "var"].contains(&pair[0].text);
        let known = if is_new { pair[1] } else { pair[0] };
        ((is_new || pair[1].text == ":") && known.is_name() && known.text != name).then_some(known.text)
    });
    let engine = ["Point", "Look", "Numbers", "plain", "hills2", "hills3", "scatter1", "scatter2"];
    let known = own.chain(engine).chain(naga::keywords::wgsl::BUILTIN_IDENTIFIERS.iter().copied());
    near(&mut known.into_iter())
        .filter(|_| !around().contains(name))
        .unwrap_or_else(|| format!("a surface function knows only `at`, which has {POINT}"))
}

#[cfg(test)]
mod tests;
