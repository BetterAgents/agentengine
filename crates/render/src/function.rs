//! A function of a game in a file of its own: `fn surface(at: Point) -> Look` for a material, see `include/point.wgsl`,
//! or `fn screen(at: Pixel) -> vec3f` for the whole picture, see `include/pixel.wgsl`. The engine writes the shader
//! around it. All that can be wrong with one is found here, without a card.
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

/// What a surface function may calculate for a pixel, with all calls counted and dear steps more than once. Loops there
/// are none.
pub const OPERATIONS: u32 = 512;
/// The same for a screen function. A scene has many surfaces above each other, and a picture one of these.
pub const SCREEN_OPERATIONS: u32 = 4096;
/// In a game with all its mods. Each one is compiled for every way that a picture is drawn.
pub const FUNCTIONS: usize = 16;
/// Of a surface function: one row of a material.
pub const NUMBERS: usize = 4;
/// Of a screen function.
pub const SCREEN_NUMBERS: usize = 16;

/// The fields of `Look` that `Point` does not have.
const LOOK: &str = "cut, alpha, bend";
const NOISE: &str = "include/noise.wgsl";
/// No such folder: from there comes the text of the engine alone. The renderer has that of the project.
const NOWHERE: &str = "/agentengine";
/// The number of a function that moves the surface, in metres.
const REACH: &str = "reach";
const VERTEX: &str =
    "write `fn vertex(at: Vertex) -> vec3f`, which gives back how many metres a point of the mesh moves";
/// For a file that has only a `fn vertex`.
const SURFACE: &str = "fn surface(at: Point) -> Look { return plain(at); }\n";
/// What a pixel of a surface that moves takes.
const COUNTED: &str = "fn ae_counted(at: Point, by: Vertex) -> Look {
    let moved = vertex(by) + vertex(by) + vertex(by);
    return surface(at);
}\n";
/// In place of the one that reads the picture, which needs what only the card has.
const NEAR: &str = "fn near(at: Pixel, by: vec2f) -> Pixel { var it = at; it.spot += by; return it; }\n";

/// What a function is for. The name of its entry says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Surface,
    Screen,
}
impl Role {
    fn of(words: &[Word]) -> Result<Self> {
        let all = declared(words);
        let find =
            |name: &str| all.iter().find(|(kind, word)| *kind == "fn" && word.text == name).map(|(_, word)| word);
        let (Some(surface), Some(screen)) = (find("surface"), find("screen")) else {
            return Ok(if find("screen").is_some() { Self::Screen } else { Self::Surface });
        };
        // One of them can be a helper: `screen` is also a way to mix two colors.
        match (takes(words, surface, Self::Surface.types()[0]), takes(words, screen, Self::Screen.types()[0])) {
            (true, true) => Err(Fault::new("a `surface` and a `screen` in one file")
                .at("", screen.line)
                .fix("give each of them a file of its own")),
            (false, true) => Ok(Self::Screen),
            _ => Ok(Self::Surface),
        }
    }
    fn entry(self) -> &'static str {
        match self {
            Self::Surface => "surface",
            Self::Screen => "screen",
        }
    }
    /// What it gets and gives back.
    fn types(self) -> [&'static str; 2] {
        match self {
            Self::Surface => ["Point", "Look"],
            Self::Screen => ["Pixel", "vec3f"],
        }
    }
    fn signature(self) -> String {
        let [takes, gives] = self.types();
        format!("write `fn {}(at: {takes}) -> {gives}`", self.entry())
    }
    /// Where the first type is described.
    fn include(self) -> &'static str {
        match self {
            Self::Surface => "include/point.wgsl",
            Self::Screen => "include/pixel.wgsl",
        }
    }
    fn shell(self, folder: &Path, uses: Uses) -> PathBuf {
        folder.join(match self {
            Self::Surface => match (uses.bends, uses.clear, uses.cut, uses.moves) {
                (true, _, _, false) => "include/function_bend.wgsl",
                (true, _, _, true) => "include/function_bend_move.wgsl",
                (_, true, _, false) => "include/function_clear.wgsl",
                (_, true, _, true) => "include/function_clear_move.wgsl",
                (_, _, true, false) => "include/function_cut.wgsl",
                (_, _, true, true) => "include/function_move_cut.wgsl",
                (_, _, false, true) => "include/function_move.wgsl",
                (_, _, false, false) => "include/function.wgsl",
            },
            Self::Screen => "include/screen.wgsl",
        })
    }
    fn operations(self) -> u32 {
        match self {
            Self::Surface => OPERATIONS,
            Self::Screen => SCREEN_OPERATIONS,
        }
    }
    fn numbers(self) -> usize {
        match self {
            Self::Surface => NUMBERS,
            Self::Screen => SCREEN_NUMBERS,
        }
    }
    fn fields(self) -> &'static str {
        match self {
            Self::Surface => "place, own, uv, normal, eye, color, metallic, roughness, light, pixel, my, time",
            Self::Screen => "spot, size, color, depth, normal, place, eye, metres, pixel, my, time",
        }
    }
    fn only(self) -> String {
        format!("use only what is in {}", self.types()[0])
    }
}
impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a {} function", self.entry())
    }
}

/// What a surface function does beside its color and light. Nobody says so: the engine sees it in the text, and only who
/// does it has the shader and the passes for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Uses {
    /// It sets `look.cut`.
    cut: bool,
    /// It sets `look.alpha`.
    clear: bool,
    /// It sets `look.bend`.
    bends: bool,
    /// It has a `fn vertex`.
    moves: bool,
}
impl Uses {
    const NONE: Self = Self { cut: false, clear: false, bends: false, moves: false };
    /// What its words allow. A number or a field of its own can have the same name.
    fn hinted(words: &[Word], role: Role) -> Self {
        let named = |name: &str| words.windows(2).any(|pair| pair[0].text == "." && pair[1].text == name);
        let is_surface = role == Role::Surface;
        let named = |name: &str| is_surface && named(name);
        Self { cut: named("cut"), clear: named("alpha"), bends: named("bend"), moves: is_surface && moves(words) }
    }
    /// What it does with its `Look`.
    fn found(self, module: &naga::Module, info: &naga::valid::ModuleInfo) -> Self {
        let sets = |is_there: bool, field: &str| is_there && touches(module, info, field);
        Self { cut: sets(self.cut, "cut"), clear: sets(self.clear, "alpha"), bends: sets(self.bends, "bend"), ..self }
    }
    /// The same with fewer fields in its `Look`, those with the most of them first.
    fn fewer(self) -> impl Iterator<Item = Self> {
        let few = |bits: u32| Self {
            cut: self.cut && bits & 1 > 0,
            clear: self.clear && bits & 2 > 0,
            bends: self.bends && bits & 4 > 0,
            ..self
        };
        let mut all: Vec<_> = [3, 5, 6, 1, 2, 4, 0].map(few).into_iter().filter(|one| *one != self).collect();
        all.dedup();
        all.into_iter()
    }
    /// As a number, for a table of all.
    fn index(self) -> usize {
        [self.cut, self.clear, self.bends, self.moves].iter().fold(0, |all, is| 2 * all + usize::from(*is))
    }
}
/// Whether there is a `fn vertex` that takes the `Vertex` of the engine. Any other is a helper.
fn moves(words: &[Word]) -> bool {
    let all = declared(words);
    let own_type = all.iter().any(|(kind, name)| *kind != "fn" && name.text == "Vertex");
    !own_type && all.iter().any(|(kind, name)| *kind == "fn" && name.text == "vertex" && takes(words, name, "Vertex"))
}
/// Whether the head of this function names a type.
fn takes(words: &[Word], function: &Word, ty: &str) -> bool {
    words.iter().skip_while(|word| *word != function).take_while(|word| word.text != "{").any(|word| word.text == ty)
}
/// Whether a function of the author reaches for this field of a `Look`.
fn touches(module: &naga::Module, info: &naga::valid::ModuleInfo, field: &str) -> bool {
    let position = |ty: Handle<naga::Type>| {
        let ty = &module.types[ty];
        let naga::TypeInner::Struct { members, .. } = &ty.inner else { return None };
        let at = || members.iter().position(|member| member.name.as_deref() == Some(field));
        (ty.name.as_deref() == Some("Look")).then(at).flatten()
    };
    module.functions.iter().any(|(handle, function)| {
        function.expressions.iter().any(|(_, expression)| {
            let naga::Expression::AccessIndex { base, index } = expression else { return false };
            let ty = &info[handle][*base].ty;
            // A variable is known by the pointer to it.
            let whole = match ty.inner_with(&module.types) {
                naga::TypeInner::Pointer { base, .. } => Some(*base),
                _ => ty.handle(),
            };
            whole.and_then(position) == Some(*index as usize)
        })
    })
}

/// A function that has passed every check. There is no other way to get one.
#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    name: String,
    file: String,
    text: Arc<str>,
    numbers: Vec<(String, f32)>,
    operations: u32,
    role: Role,
    reads_depth: bool,
    uses: Uses,
}

/// What [`Function::read`] has understood, for a further check. The text of the author comes first in the module, so that
/// its places are those in the file.
pub struct Read<'a> {
    pub file: &'a str,
    pub text: &'a str,
    pub module: &'a naga::Module,
    pub info: &'a naga::valid::ModuleInfo,
    /// Its `surface` or `screen`, or what calls all that a pixel takes.
    pub entry: Handle<naga::Function>,
    role: Role,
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
        let words = words(text).map_err(here)?;
        let role = Role::of(&words).map_err(here)?;
        let numbers = first_line(text, role).map_err(here)?;
        size::deep(&words).and_then(|()| size::written_out(&words)).map_err(here)?;
        names(&words, role).and_then(|()| size::types(&words)).map_err(here)?;

        // With a field that is not for everyone, if its name is there. The plain form comes second: what names something
        // else like it stays what it was.
        let hinted = Uses::hinted(&words, role);
        idle(&words, hinted).map_err(here)?;
        if hinted.moves && numbers.iter().all(|(name, _)| name != REACH) {
            let cause = format!("`fn vertex` moves the surface, and no `{REACH}` says how far");
            let fix = format!("add `{REACH}=0.3` to a first line `//! numbers ..`: the most metres that a point goes");
            return Err(Fault::new(cause).at(file, 1).fix(fix));
        }
        let checked = |uses| understood(file, text, &words, &numbers, role, uses);
        let whole =
            |uses: Uses| checked(uses).map(|(module, info)| (uses.found(&module, &info) == uses, (module, info, uses)));
        let (module, info, uses) = match whole(hinted) {
            Ok((true, all)) => all,
            first => {
                let mut all: Vec<_> = hinted.fewer().filter_map(|uses| whole(uses).ok()).collect();
                // One that writes its `Look` out names no field of it. Then it is the first that it can be.
                let best = all.iter().position(|(is_it, _)| *is_it).or((!all.is_empty()).then_some(0));
                best.map_or_else(|| first, |best| Ok(all.swap_remove(best)))?.1
            }
        };
        if uses.bends && !uses.clear {
            let at =
                words.windows(2).find(|pair| pair[0].text == "." && pair[1].text == "bend").map(|pair| pair[1].line);
            return Err(Fault::new("`look.bend` bends what is behind a surface that hides it")
                .at(file, at.unwrap_or(1))
                .fix("set `look.alpha` too, which is 1 where nothing is seen through it and 0 where nothing of it is left"));
        }
        let entry = signature(&module, &words, role).map_err(here)?;
        // One that moves is asked three more times in a pixel, for how that turns the surface.
        let counted = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some("ae_counted"));
        let entry = counted.map_or(entry, |(counted, _)| counted);
        let each = count::operations(&module, &info, role, entry);
        let operations = each.get(entry.index()).copied().unwrap_or(u32::MAX);
        let read =
            Read { file, text, module: &module, info: &info, entry, role, operations, each: &each, numbers: &numbers };
        count::limits(&read)?;
        check(&read)?;
        let reads_depth = role == Role::Screen && count::reads_depth(&module, &info, entry);
        let function = Self {
            name: name.into(),
            file: file.into(),
            text: text.into(),
            numbers,
            operations,
            role,
            reads_depth,
            uses,
        };
        function.whole(Path::new(NOWHERE))?;
        Ok(function)
    }
    /// The shader with this function in it, from the includes that this folder has.
    pub(crate) fn whole(&self, folder: &Path) -> Result<agentengine_gpu::Reflected> {
        let time = scan::words(&self.text)?.windows(2).any(|pair| pair[0].text == "." && pair[1].text == "time");
        let surface = declared(&scan::words(&self.text)?).iter().any(|(_, name)| name.text == "surface");
        let more = match self.uses {
            Uses::NONE => String::new(),
            uses => look(uses) + &told(uses) + asked_time(time) + if surface { "" } else { SURFACE },
        };
        let text = format!("{}\n{}{more}", self.text, made(&self.numbers, self.role));
        agentengine_gpu::reflect_with(self.role.shell(folder, self.uses), &self.file, &text)
    }
    /// The same for a screen function, over a scene with one sample for each pixel or with several.
    pub(crate) fn over(&self, folder: &Path, sampled: bool) -> Result<naga::Module> {
        let whole = self.whole(folder)?;
        if !sampled {
            return Ok(whole.module);
        }
        let text = whole.source.replacen("texture_depth_2d", "texture_depth_multisampled_2d", 1);
        naga::front::wgsl::parse_str(&text).map_err(|e| Fault::new(e.emit_to_string(&text)).at(self.file.as_str(), 0))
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
    /// What it calculates for a pixel, at most [`OPERATIONS`] or [`SCREEN_OPERATIONS`].
    pub fn operations(&self) -> u32 {
        self.operations
    }
    /// Whether it changes the whole picture, and is no surface of a material.
    pub fn is_screen(&self) -> bool {
        self.role == Role::Screen
    }
    /// Whether it makes holes, with `look.cut`. Then it is drawn from both sides and has a shadow of its own.
    pub fn cuts(&self) -> bool {
        self.uses.cut
    }
    /// Whether one can see through it, by `look.alpha`. Then it is drawn like glass: after all that is solid, from far to
    /// near, without a shadow.
    pub fn clear(&self) -> bool {
        self.uses.clear
    }
    /// Whether it moves the points of a mesh, with `fn vertex`, and which of its numbers is the most metres that one goes.
    /// Give that to [`Material::reach`](crate::Material::reach).
    pub fn reach(&self) -> Option<usize> {
        self.numbers.iter().position(|(name, _)| name == REACH).filter(|_| self.uses.moves)
    }
    /// Whether a screen function asks how far away things are, where they are or how they are turned.
    pub fn reads_depth(&self) -> bool {
        self.reads_depth
    }
    /// Whether a game can have all of these. Its own come first, then those of its mods in their order.
    pub fn check_all(all: &[Self]) -> Result<()> {
        let Some(late) = all.get(FUNCTIONS) else { return Ok(()) };
        let names: Vec<_> = all[..FUNCTIONS].iter().map(|f| f.name.as_str()).collect();
        let cause = format!(
            "a game has at most {FUNCTIONS} surface and screen functions with its mods, and `{}` is one more",
            late.name
        );
        Err(Fault::new(cause)
            .at(late.file.as_str(), 0)
            .fix(format!("give one of them numbers instead of a second file, or remove one: {}", names.join(", "))))
    }
}

/// The checked form of a text, with the text of the engine that it needs behind it. So all lines are right.
fn understood(
    file: &str,
    text: &str,
    words: &[Word],
    numbers: &[(String, f32)],
    role: Role,
    uses: Uses,
) -> Result<(naga::Module, naga::valid::ModuleInfo)> {
    let mut near = if role == Role::Screen { NEAR.into() } else { look(uses) };
    if uses.moves {
        near += engine("include/vertex.wgsl");
        near += COUNTED;
        if declared(words).iter().all(|(_, name)| name.text != "surface") {
            near += SURFACE;
        }
    }
    let joined = format!("{text}\n;{}{}{near}{}", made(numbers, role), engine(role.include()), engine(NOISE));
    let module = naga::front::wgsl::parse_str(&joined).map_err(|e| {
        let at = e.labels().next().map_or(Span::UNDEFINED, |(span, _)| span);
        let cause = e.message().to_owned();
        let line = line(text, at);
        let fix = advice(&cause, line, words, numbers, role);
        Fault::new(cause).at(file, line).fix(fix)
    })?;
    // It may be no function for the engine at all, and that says more than what is wrong inside.
    signature(&module, words, role).map_err(|fault| {
        let line = fault.line;
        fault.at(file, line)
    })?;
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
        let cause = format!("{inner}{there}");
        let few = uses != Uses::NONE && cause.contains("components but");
        let fix =
            if few { "start from `plain(at)`, which has all fields of a `Look`" } else { "correct the WGSL there" };
        Fault::new(cause).at(file, line(text, at)).fix(fix)
    })?;
    Ok((module, info))
}

/// The names and usual values of the numbers.
fn first_line(text: &str, role: Role) -> Result<Vec<(String, f32)>> {
    const FIX: &str = "write the first line as `//! numbers heat=1 size=2`";
    for (i, line) in text.lines().enumerate().skip(1) {
        if line.trim_start().starts_with("//! numbers") {
            return Err(Fault::new("numbers that are not in the first line").at("", i as u32 + 1).fix(FIX));
        }
    }
    let Some(said) = text.lines().next().and_then(|line| line.strip_prefix("//!")) else { return Ok(vec![]) };
    let fault = |cause: String| Err(Fault::new(cause).at("", 1).fix(FIX));
    if said.trim_start().starts_with("pass=") {
        return Err(Fault::new(format!("this is a whole shader and not {role}"))
            .at("", 1)
            .fix(format!("remove the line with `pass=`, and {} alone", role.signature())));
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
    if numbers.len() > role.numbers() {
        return fault(format!("{} numbers, {role} has at most {}", numbers.len(), role.numbers()));
    }
    Ok(numbers)
}

/// `Numbers` as the function sees it, and how the engine makes one from its rows of four.
fn made(numbers: &[(String, f32)], role: Role) -> String {
    let rows = ["a", "b", "c", "d"].map(|row| ["x", "y", "z", "w"].map(|part| format!("{row}.{part}"))).concat();
    let (mut members, mut values) = (String::new(), Vec::new());
    for ((name, _), value) in numbers.iter().zip(&rows) {
        members += &format!("{name}: f32, ");
        values.push(value.as_str());
    }
    if numbers.is_empty() {
        (members, values) = ("none: f32".into(), vec!["a.x"]);
    }
    let takes = if role == Role::Screen { "a: vec4f, b: vec4f, c: vec4f, d: vec4f" } else { "a: vec4f" };
    format!(
        "struct Numbers {{ {members} }}\nfn ae_numbers({takes}) -> Numbers {{ return Numbers({}); }}\n",
        values.join(", ")
    )
}

/// `Look` and `plain()`, with the fields that not everyone has.
fn look(uses: Uses) -> String {
    let mut text = engine("include/look.wgsl").to_owned();
    for (is_there, name, usual) in [(uses.cut, "cut", "0.0"), (uses.clear, "alpha", "1.0"), (uses.bends, "bend", "0.0")]
    {
        if is_there {
            text = text.replacen("\n}", &format!("\n    {name}: f32,\n}}"), 1);
            text = text.replacen(");", &format!(", {usual});"), 1);
        }
    }
    text
}
/// What stands in the fields of a `Look`, for a shell that is the same with and without some of them.
fn told(uses: Uses) -> String {
    if !uses.clear {
        return String::new();
    }
    let all = [(uses.cut, "cut"), (uses.clear, "alpha"), (uses.bends, "bend")];
    let one = |(is_there, name): (bool, &str)| {
        let value = if is_there { format!("look.{name}") } else { "0.0".into() };
        format!("fn ae_{name}(look: Look) -> f32 {{ return {value}; }}\n")
    };
    all.map(one).concat()
}
/// The seconds for a shell that also draws the maps of lamps. Those of a function that never asks can stay.
fn asked_time(asked: bool) -> &'static str {
    if asked { "fn ae_time() -> f32 { return frame.time; }\n" } else { "fn ae_time() -> f32 { return 0.0; }\n" }
}

fn engine(file: &str) -> &'static str {
    agentengine_gpu::library(file).unwrap_or_default()
}

/// All names that the text around a function declares.
fn around(role: Role, uses: Uses) -> &'static BTreeSet<String> {
    static AROUND: [OnceLock<BTreeSet<String>>; 17] = [const { OnceLock::new() }; 17];
    let place = match role {
        Role::Screen => 16,
        Role::Surface => uses.index(),
    };
    AROUND[place].get_or_init(|| {
        let mut text = agentengine_gpu::unchecked(role.shell(Path::new(NOWHERE), uses)).unwrap_or_default();
        if uses != Uses::NONE {
            text += &look(uses);
        }
        let all = scan::words(&text).unwrap_or_default();
        declared(&all).into_iter().map(|(_, name)| name.text.to_owned()).collect()
    })
}
/// What the author declares may not hide anything that the text around it uses.
fn names(words: &[Word], role: Role) -> Result<()> {
    let around = around(role, Uses::hinted(words, role));
    let fault = |word: &Word, cause: String, fix: &str| Err(Fault::new(cause).at("", word.line).fix(fix));
    for (i, word) in words.iter().enumerate() {
        let next = words.get(i + 1);
        match word.text {
            "#" => return fault(word, "an include".into(), "write what it needs into this file"),
            "@" if word.depth == 0 && next.is_some_and(|w| w.text != "must_use") => {
                let name = next.map_or("", |w| w.text);
                return fault(word, format!("an attribute: @{name}"), "the engine has the entry points and bindings");
            }
            kind @ ("enable" | "requires" | "diagnostic") if word.depth == 0 => {
                return fault(word, format!("a directive: {kind}"), &format!("{role} needs none"));
            }
            inner if inner.starts_with("ae_") => {
                return fault(word, format!("`{inner}` is a name of the engine"), "give yours another name");
            }
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    for (kind, name) in declared(words) {
        let text = name.text;
        if matches!(kind, "var" | "override") {
            return fault(&name, format!("a global: {text}"), &role.only());
        }
        let of_wgsl = naga::keywords::wgsl::BUILTIN_IDENTIFIERS.contains(&text) || is_short(text);
        if of_wgsl || around.contains(text) {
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

fn signature(module: &naga::Module, words: &[Word], role: Role) -> Result<Handle<naga::Function>> {
    let (surface, screen) = (Role::Surface.signature(), Role::Screen.signature());
    let entry = called(module, words, role.entry(), role.types(), &role.signature())?.ok_or_else(|| {
        Fault::new("there is no function `surface` and no `screen`")
            .at("", 1)
            .fix(format!("{surface} for a material, or {screen} for the whole picture"))
    })?;
    if moves(words) {
        called(module, words, "vertex", ["Vertex", "vec3f"], VERTEX)?;
    }
    Ok(entry)
}
/// The function of this name, if the engine can call it.
fn called(
    module: &naga::Module,
    words: &[Word],
    name: &str,
    [point, look]: [&str; 2],
    fix: &str,
) -> Result<Option<Handle<naga::Function>>> {
    let found = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name));
    let Some((handle, function)) = found else { return Ok(None) };
    let is = |ty: Handle<naga::Type>, name: &str| {
        let ty = &module.types[ty];
        ty.name.as_deref() == Some(name) || name == "vec3f" && is_color(&ty.inner)
    };
    let takes = matches!(function.arguments.as_slice(), [at] if is(at.ty, point) && at.binding.is_none());
    let gives = function.result.as_ref().is_some_and(|out| is(out.ty, look) && out.binding.is_none());
    if takes && gives {
        return Ok(Some(handle));
    }
    let from = declared(words).iter().find(|(kind, w)| *kind == "fn" && w.text == name).map(|(_, w)| *w);
    let after = words.iter().skip_while(|w| Some(**w) != from).take_while(|w| w.text != "{");
    let written: Vec<_> = after.map(|w| w.text).collect();
    let cause = format!("the engine cannot call `fn {}`", written.join(" "));
    Err(Fault::new(cause).at("", from.map_or(1, |w| w.line)).fix(fix))
}
/// A `fn vertex` that nobody calls, not even the engine, was meant for it.
fn idle(words: &[Word], uses: Uses) -> Result<()> {
    let all = declared(words);
    let Some((_, own)) = all.iter().find(|(kind, name)| *kind == "fn" && name.text == "vertex") else { return Ok(()) };
    let calls = words.windows(2).any(|pair| pair[0].text == "vertex" && pair[0] != *own && pair[1].text == "(");
    if uses.moves || calls || Role::of(words)? == Role::Screen {
        return Ok(());
    }
    Err(Fault::new("nobody calls this `fn vertex`").at("", own.line).fix(VERTEX))
}
fn is_color(ty: &naga::TypeInner) -> bool {
    matches!(ty, naga::TypeInner::Vector { size: naga::VectorSize::Tri, scalar: naga::Scalar::F32 })
}

/// The name that was probably meant, if the compiler does not know one.
fn advice(cause: &str, line: u32, words: &[Word], numbers: &[(String, f32)], role: Role) -> String {
    let inside = declared(words).into_iter().rfind(|(kind, name)| *kind == "fn" && name.line <= line);
    let in_vertex = moves(words) && inside.is_some_and(|(_, name)| name.text == "vertex");
    let (fields, point) = match in_vertex {
        true => ("place, own, uv, normal, my, time", "Vertex"),
        false => (role.fields(), role.types()[0]),
    };
    let mut parts = cause.split('`');
    let (before, name) = (parts.next().unwrap_or_default(), parts.next());
    let Some(name) = name.filter(|name| !name.is_empty()) else { return "correct the WGSL there".into() };
    let near = |known: &mut dyn Iterator<Item = &str>| {
        Some(closest(name, known)).filter(|advice| advice.starts_with("did you mean"))
    };
    if before.contains("field accessor") {
        if role == Role::Surface && !in_vertex && LOOK.split(", ").any(|field| field == name) {
            return format!("`{name}` is a field of `Look`, such as `look.{name}`");
        }
        let of_look = if role == Role::Surface && !in_vertex { LOOK } else { "" };
        let all = fields.split(", ").chain(of_look.split(", ")).chain(numbers.iter().map(|(name, _)| name.as_str()));
        return near(&mut all.into_iter()).unwrap_or_else(|| format!("{point} has {fields}"));
    }
    if !before.contains("identifier") {
        return "correct the WGSL there".into();
    }
    if name == "Vertex" {
        return VERTEX.into();
    }
    if ["Point", "Look", "Pixel"].contains(&name) {
        return role.signature();
    }
    let own = words.windows(2).filter_map(|pair| {
        let is_new = ["fn", "struct", "const", "alias", "let", "var"].contains(&pair[0].text);
        let known = if is_new { pair[1] } else { pair[0] };
        ((is_new || pair[1].text == ":") && known.is_name() && known.text != name).then_some(known.text)
    });
    let engine: &[&str] = match role {
        Role::Surface => &["Point", "Look", "plain"],
        Role::Screen => &["Pixel", "near", "outline"],
    };
    let noise = ["Numbers", "hills2", "hills3", "scatter1", "scatter2"];
    let known =
        own.chain(engine.iter().copied()).chain(noise).chain(naga::keywords::wgsl::BUILTIN_IDENTIFIERS.iter().copied());
    near(&mut known.into_iter())
        .filter(|_| !around(role, Uses::NONE).contains(name))
        .unwrap_or_else(|| format!("{role} knows only `at`, which has {fields}"))
}

#[cfg(test)]
mod tests;
