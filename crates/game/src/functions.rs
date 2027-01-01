//! The functions of a game: `shaders/lava.wgsl` is what `material.shader = "lava"` stands for, and with a `fn screen` in
//! it what `post_process.shader` does. The state holds
//! the name and the numbers, and only the picture asks here. All that there are get compiled while a game loads.
use crate::library::Library;
use crate::look::{Mapping, Material, Vary, Weathering};
use agentengine_core::{Color, Fault, Vec2, Vec4};
use agentengine_reflect::closest;
use agentengine_render::{self as render, Function, Texture, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Beside `assets`.
pub const FOLDER: &str = "shaders";

params! {
    /// Of `include/function.wgsl`: the fields of the shader `soft`, and the numbers of the function.
    pub struct Drawn("function") {
        unshaded: bool = false,
        normal_scale: f32 = 0.,
        alone: bool = false,
        tint: Color = Color::WHITE,
        surface: Vec4 = Vec4::new(0., 1., 0., 0.),
        numbers: Vec4 = Vec4::ZERO,
        albedo_texture: Texture = white,
        normal_texture: Texture = white,
        metal_texture: Texture = white,
    }
}

/// Whether the shader of the engine makes holes. Of a function [`Called::cuts`] says it, whatever its name is.
pub(crate) fn is_cutout(material: &render::Material) -> bool {
    Function::named(material.shader()).is_none() && material.shader().contains("_cut")
}

/// Which function draws a material, and its row of numbers as bits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Called {
    pub name: String,
    numbers: [u32; render::NUMBERS],
    /// It makes holes, and what lies behind it can be seen.
    pub cuts: bool,
    /// One can see through it, and it is drawn as glass is.
    pub clear: bool,
    /// It moves the points of the mesh by so many metres at most, as bits.
    reach: Option<u32>,
}
impl Called {
    /// Nothing if the plain color has to do, because there is no such function or it cannot go together with the rest.
    /// [`fault`] tells why.
    pub fn of(look: &Material, library: &Library) -> Option<Self> {
        let name = look.shader.as_ref().filter(|_| conflict(look).is_none())?;
        let all = library.functions();
        let function = all.get(name).filter(|function| !function.is_screen())?;
        let mut numbers = [0; render::NUMBERS];
        for (number, (name, usual)) in numbers.iter_mut().zip(function.numbers()) {
            *number = look.numbers.get(name).unwrap_or(usual).to_bits();
        }
        let reach = function.reach().map(|i| f32::from_bits(numbers[i]).max(0.).to_bits());
        Some(Self { name: name.clone(), numbers, cuts: function.cuts(), clear: function.clear(), reach })
    }
    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self { name: name.into(), numbers: [0; render::NUMBERS], cuts: false, clear: false, reach: None }
    }
    /// Nothing for a function without a `fn vertex`.
    pub fn reach(&self) -> Option<f32> {
        self.reach.map(f32::from_bits)
    }
    pub fn numbers(&self) -> Vec4 {
        let [x, y, z, w] = self.numbers.map(f32::from_bits);
        Vec4::new(x, y, z, w)
    }
}

/// Whether one can see through a material, by its finish or its function. `look` has all that it takes from others.
pub(crate) fn is_clear(look: &Material, library: &Library) -> bool {
    look.finish.transparent() || look.shader.is_some() && Called::of(look, library).is_some_and(|own| own.clear)
}

/// Whether a file of the folder is meant as a function. The others are whole shaders, or what those include.
fn looks_like_one(text: &str) -> bool {
    let is_whole = text.lines().any(|line| line.trim_start().starts_with("//! pass="));
    let longer = |rest: &str| rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    let has = |entry: &str| text.split(entry).skip(1).any(|rest| !longer(rest));
    // A file that is only included can have a `fn vertex` of its own kind.
    let moves = || text.split("fn vertex").skip(1).any(|rest| rest.split('{').next().unwrap().contains("Vertex"));
    !is_whole && (has("fn surface") || has("fn screen") || moves())
}

/// All that are in the folder, and those of the mods.
#[derive(Clone, Default)]
pub(crate) struct Functions {
    /// Those that the renderer gets. After a mistake in its file one is as it was before.
    all: Vec<Function>,
    /// By the name of the file, and whether it looks like a function. What a shader of the project includes does not, and
    /// only a material that names it makes that a mistake.
    faults: BTreeMap<String, (Fault, bool)>,
    /// What a mod brings and this game cannot use.
    #[cfg(feature = "mods")]
    pub refused: Vec<Fault>,
    /// What is off because there is no room, by the mod.
    #[cfg(feature = "mods")]
    pub full: BTreeMap<String, Fault>,
}
impl Functions {
    pub fn read(root: &Path, before: Option<&Self>) -> Self {
        let mut found = Self::default();
        let Ok(files) = std::fs::read_dir(root.join(FOLDER)) else { return found };
        let files = files.flatten().map(|entry| entry.path());
        let mut files: Vec<_> = files.filter(|f| f.is_file() && f.extension().is_some_and(|e| e == "wgsl")).collect();
        files.sort();
        let files: Vec<_> = files.into_iter().map(|path| (std::fs::read_to_string(&path), path)).collect();
        let lines = files.iter().filter_map(|(text, _)| text.as_ref().ok()).flat_map(|text| text.lines());
        let included: BTreeSet<_> =
            lines.filter_map(|line| Path::new(agentengine_gpu::included_shader(line)?).file_name()).collect();
        for (text, path) in &files {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let file = format!("{FOLDER}/{name}.wgsl");
            let text = text.as_ref().map_err(|e| Fault::new(e.to_string()).at(&file, 0));
            let is_included = path.file_name().is_some_and(|name| included.contains(name));
            let is_function = text.as_ref().map_or(true, |text| !is_included && looks_like_one(text));
            let read = text.and_then(|text| Function::read(&name, &file, text, &|_| Ok(())));
            let read = read.or_else(|fault| {
                found.faults.insert(name.clone(), (fault, is_function));
                before.and_then(|before| before.get(&name)).cloned().ok_or(())
            });
            let Ok(function) = read else { continue };
            found.all.push(function);
            if let Err(fault) = Function::check_all(&found.all) {
                found.all.pop();
                found.faults.insert(name, (fault, true));
            }
        }
        found
    }
    /// With those of the mods, in the order of the mods. One takes the place of another with its name, and all others come
    /// behind. What finds no room there is off alone: how many there are is no mistake of its mod.
    #[cfg(feature = "mods")]
    pub fn with<'a>(&self, root: &Path, mods: impl Iterator<Item = (&'a str, &'a [Function])>) -> Self {
        let (mut new, of_the_game) = (self.clone(), self.all.len());
        // Whose each one is.
        let mut owners = vec![""; of_the_game];
        for (owner, function) in mods.flat_map(|(owner, all)| all.iter().map(move |one| (owner, one))) {
            let name = function.name();
            let at = new.all.iter().position(|known| known.name() == name);
            let before = at.map(|at| (owners[at], &new.all[at]));
            if let Err(fault) = self.accepts(root, function, before) {
                // A clash can be found in the file of the game.
                let line = if ["", function.file()].contains(&&*fault.file) { fault.line } else { 0 };
                let cause = agentengine_assets::shown(&fault.cause);
                let fault = Fault { cause, ..fault }.at(format!("mods/{owner}/{}", function.file()), line);
                new.refused.push(fault.clone());
                new.faults.insert(name.into(), (fault, true));
                continue;
            }
            new.faults.remove(name);
            if let Some(at) = at {
                (new.all[at], owners[at]) = (function.clone(), owner);
            } else {
                new.all.push(function.clone());
                owners.push(owner);
            }
        }
        let room = new.all.len().min(render::FUNCTIONS);
        let late = new.all.split_off(room);
        let mut off = BTreeMap::<&str, Vec<&Function>>::new();
        for (owner, function) in owners.split_off(room).into_iter().zip(&late) {
            off.entry(owner).or_default().push(function);
        }
        let mut taken = BTreeMap::<&str, usize>::new();
        for &owner in &owners[of_the_game..] {
            *taken.entry(owner).or_default() += 1;
        }
        for (owner, own) in off {
            let fault = no_room(owner, &own, &taken);
            for function in own {
                new.faults.insert(function.name().into(), (fault.clone(), false));
            }
            new.full.insert(owner.into(), fault);
        }
        new
    }
    /// Whether one of a mod can stand beside the shaders of the game, and for the one `before` it, if there is one. That
    /// comes with its mod, or with an empty name if it is of the game.
    #[cfg(feature = "mods")]
    fn accepts(&self, root: &Path, new: &Function, before: Option<(&str, &Function)>) -> Result<(), Fault> {
        let name = new.name();
        if self.faults.get(name).is_some_and(|(_, is_function)| !is_function) {
            return Err(Fault::new(format!("the game has another kind of shader in {FOLDER}/{name}.wgsl"))
                .fix("give the file another name, and change what names it"));
        }
        if before.is_some_and(|(_, before)| before.is_screen() != new.is_screen()) {
            return Err(Fault::new(format!(
                "`{name}` is for the whole picture in one of two files, and for a material in the other"
            ))
            .fix("give the file another name, and change what names it"));
        }
        let has = |number: &str| new.numbers().iter().any(|(own, _)| own == number);
        // Whatever names the one before can set them.
        if let Some((owner, before)) = before
            && let Some((number, usual)) = before.numbers().iter().find(|(number, _)| !has(number))
        {
            let (whose, or) = match owner {
                "" => ("the game".to_owned(), ""),
                _ => (format!("`{owner}`"), ", or switch off one of the two mods"),
            };
            return Err(Fault::new(format!("`{name}` of {whose} has the number `{number}`, this one has not"))
                .at("", 1)
                .fix(format!("add `{number}={usual}` to its first line, `//! numbers ..`{or}")));
        }
        let folder = root.join(FOLDER);
        // Otherwise it goes together with those of the engine, as it did when it was read.
        if folder.join("include").is_dir() { new.fits(&folder) } else { Ok(()) }
    }
    pub fn all(&self) -> &[Function] {
        &self.all
    }
    pub fn get(&self, name: &str) -> Option<&Function> {
        self.all.iter().find(|function| function.name() == name)
    }
    /// What is wrong in the files, also of those that nothing shows yet.
    pub fn mistakes(&self) -> impl Iterator<Item = &Fault> {
        self.faults.values().filter(|(_, is_function)| *is_function).map(|(fault, _)| fault)
    }
    fn lacks(&self, name: &str, screen: bool) -> Option<Fault> {
        if let Some((fault, _)) = self.faults.get(name) {
            return Some(fault.clone());
        }
        if let Some(known) = self.get(name) {
            let (is, fix) = match known.is_screen() {
                true => (
                    "the whole picture",
                    format!("name it in `post_process = {{ shader = \"{name}\" }}` of one entity"),
                ),
                false => ("a material", format!("name it in `material.shader`, or write a file with {}", entry(true))),
            };
            return (known.is_screen() != screen)
                .then(|| Fault::new(format!("`{name}` is a shader for {is}")).fix(fix));
        }
        let of_its_kind = self.all.iter().filter(|function| function.is_screen() == screen);
        let fix = match closest(name, of_its_kind.map(Function::name)) {
            none if none.is_empty() => {
                let recipe = if screen { "own-screen" } else { "own-surface" };
                format!("write {FOLDER}/{name}.wgsl with {}, see `recipes {recipe}`", entry(screen))
            }
            advice => advice,
        };
        Some(Fault::new(format!("there is no shader `{name}`")).fix(fix))
    }
}

fn entry(screen: bool) -> &'static str {
    if screen { "`fn screen(at: Pixel) -> vec3f`" } else { "`fn surface(at: Point) -> Look`" }
}

/// For the player too, who cannot change the mod. `taken` says how many places each mod has.
#[cfg(feature = "mods")]
fn no_room(owner: &str, off: &[&Function], taken: &BTreeMap<&str, usize>) -> Fault {
    let names: Vec<_> = off.iter().map(|function| format!("`{}`", function.name())).collect();
    let (surfaces, show) = if off.len() == 1 { ("surface", "it shows") } else { ("surfaces", "they show") };
    let others: Vec<_> = taken
        .iter()
        .filter(|(other, _)| **other != owner)
        .map(|(other, count)| format!("`{other}` has {count}"))
        .collect();
    let fix = match others.is_empty() {
        true => "nothing has to be done, the rest of the mod works".to_owned(),
        false => format!("switch off a mod with surfaces: {}", others.join(", ")),
    };
    Fault::new(format!(
        "warning: `{owner}` has no room for its {surfaces} {}, so {show} a plain color. A game has {} with its mods",
        names.join(", "),
        render::FUNCTIONS
    ))
    .at(format!("mods/{owner}/{}", off[0].file()), 0)
    .fix(fix)
}

/// The first field that a surface function cannot go together with.
fn conflict(look: &Material) -> Option<&'static str> {
    let usual = Material::default();
    let all = [
        ("finish", look.finish.transparent()),
        ("cut", look.cut > 0.),
        ("wet", look.wet > 0.),
        ("waterline", look.waterline.is_some()),
        ("weather", look.weather.is_some_and(|kind| kind != Weathering::Off)),
        ("over", look.over.is_some()),
        ("vary", look.vary != Vary::None),
        ("flow", look.flow != Vec2::ZERO),
        ("mapping", look.mapping != Mapping::Mesh),
        ("emission_texture", look.emission_texture.is_some()),
        ("height", look.height.is_some()),
        ("normal_strength", look.normal_strength != usual.normal_strength),
    ];
    all.into_iter().find_map(|(name, is_there)| is_there.then_some(name))
}

/// Whether a material says anything about a function.
pub(crate) fn wanted(look: &Material) -> bool {
    look.shader.is_some() || !look.numbers.is_empty()
}

/// Why a material is not drawn as it says. `look` has all that it takes from others.
pub(crate) fn fault(look: &Material, sways: bool, library: &Library) -> Option<Fault> {
    let Some(name) = &look.shader else {
        let fix = "name the function with `shader`, or leave out `numbers`";
        return (!look.numbers.is_empty()).then(|| Fault::new("`numbers` without a `shader`").fix(fix));
    };
    if let Some(field) = conflict(look).or(sways.then_some("sway")) {
        let fix = match field {
            "finish" => {
                "use `lit` or `unshaded`, and set `look.alpha` in the function: 0 is clear and 1 is solid".to_owned()
            }
            "cut" => {
                "set `look.cut` in the function instead: above 0 there is a hole. To undo a `cut` of `like` use `reset`"
                    .into()
            }
            _ => format!(
                "leave out one of them. A surface function can only change the color, metal, light, normal, holes, points and alpha of a surface. To undo a `{field}` of `like` use `reset`"
            ),
        };
        return Some(Fault::new(format!("`{field}` cannot go together with `shader`")).fix(fix));
    }
    let all = library.functions();
    let lacks = all.lacks(name, false);
    if lacks.is_some() {
        return lacks;
    }
    unknown(all.get(name)?, &look.numbers)
}
/// Why a picture does not have the function that it names.
pub(crate) fn screen_fault(own: &crate::PostProcess, library: &Library) -> Option<Fault> {
    let Some(name) = &own.shader else {
        let fix = "name the function with `shader`, or leave out `numbers`";
        return (!own.numbers.is_empty()).then(|| Fault::new("`numbers` without a `shader`").fix(fix));
    };
    let all = library.functions();
    all.lacks(name, true).or_else(|| unknown(all.get(name)?, &own.numbers))
}
/// A number that the function does not have.
fn unknown(function: &Function, numbers: &BTreeMap<String, f32>) -> Option<Fault> {
    let (name, known) = (function.name(), function.numbers());
    let other = numbers.keys().find(|number| known.iter().all(|(name, _)| name != *number))?;
    let names: Vec<_> = known.iter().map(|(name, _)| name.as_str()).collect();
    let fix = match closest(other, names.iter().copied()) {
        none if none.is_empty() => {
            format!("add `{other}=1` to the first line of {FOLDER}/{name}.wgsl: `//! numbers ..`")
        }
        advice => advice,
    };
    Some(Fault::new(format!("the shader `{name}` has no number `{other}`")).fix(fix))
}
