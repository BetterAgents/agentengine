//! The surface functions of a game: `shaders/lava.wgsl` is what `material.shader = "lava"` stands for. The state holds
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

/// Whether the shader makes holes. A function never does, whatever its name is.
pub(crate) fn is_cutout(material: &render::Material) -> bool {
    Function::named(material.shader()).is_none() && material.shader().contains("_cut")
}

/// Which function draws a material, and its row of numbers as bits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Called {
    pub name: String,
    numbers: [u32; render::NUMBERS],
}
impl Called {
    /// Nothing if the plain color has to do, because there is no such function or it cannot go together with the rest.
    /// [`fault`] tells why.
    pub fn of(look: &Material, library: &Library) -> Option<Self> {
        let name = look.shader.as_ref().filter(|_| conflict(look).is_none())?;
        let all = library.functions();
        let usual = all.get(name)?.numbers();
        let mut numbers = [0; render::NUMBERS];
        for (number, (name, usual)) in numbers.iter_mut().zip(usual) {
            *number = look.numbers.get(name).unwrap_or(usual).to_bits();
        }
        Some(Self { name: name.clone(), numbers })
    }
    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self { name: name.into(), numbers: [0; render::NUMBERS] }
    }
    pub fn numbers(&self) -> Vec4 {
        let [x, y, z, w] = self.numbers.map(f32::from_bits);
        Vec4::new(x, y, z, w)
    }
}

/// Whether a file of the folder is meant as a function. The others are whole shaders, or what those include.
fn looks_like_one(text: &str) -> bool {
    let is_whole = text.lines().any(|line| line.trim_start().starts_with("//! pass="));
    let longer = |rest: &str| rest.starts_with(|c: char| c.is_alphanumeric() || c == '_');
    !is_whole && text.split("fn surface").skip(1).any(|rest| !longer(rest))
}

/// All that are in the folder.
#[derive(Default)]
pub(crate) struct Functions {
    /// Those that the renderer gets. After a mistake in its file one is as it was before.
    all: Vec<Function>,
    /// By the name of the file, and whether it looks like a function. What a shader of the project includes does not, and
    /// only a material that names it makes that a mistake.
    faults: BTreeMap<String, (Fault, bool)>,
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
        // Those of mods come behind these, in the order of the mods.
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
    fn lacks(&self, name: &str) -> Option<Fault> {
        if let Some((fault, _)) = self.faults.get(name) {
            return Some(fault.clone());
        }
        if self.get(name).is_some() {
            return None;
        }
        let fix = match closest(name, self.all.iter().map(Function::name)) {
            none if none.is_empty() => {
                format!("write {FOLDER}/{name}.wgsl with `fn surface(at: Point) -> Look`, see `recipes own-surface`")
            }
            advice => advice,
        };
        Some(Fault::new(format!("there is no shader `{name}`")).fix(fix))
    }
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
        ("orm", look.orm.is_some()),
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
            "finish" => "use `lit` or `unshaded`, or leave out `shader`".to_owned(),
            _ => format!(
                "leave out one of them. A surface function can only change the color, metal, light and normal of a solid surface. To undo a `{field}` of `like` use `reset`"
            ),
        };
        return Some(Fault::new(format!("`{field}` cannot go together with `shader`")).fix(fix));
    }
    let all = library.functions();
    let lacks = all.lacks(name);
    if lacks.is_some() {
        return lacks;
    }
    let known = all.get(name)?.numbers();
    let other = look.numbers.keys().find(|number| known.iter().all(|(name, _)| name != *number))?;
    let names: Vec<_> = known.iter().map(|(name, _)| name.as_str()).collect();
    let fix = match closest(other, names.iter().copied()) {
        none if none.is_empty() => {
            format!("add `{other}=1` to the first line of {FOLDER}/{name}.wgsl: `//! numbers ..`")
        }
        advice => advice,
    };
    Some(Fault::new(format!("the shader `{name}` has no number `{other}`")).fix(fix))
}
