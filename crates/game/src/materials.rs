//! Materials with a name. `assets/materials/oak.toml` is what `material = "oak"` stands for, and what `like = "oak"`
//! brings to a second layer and to the ground of a terrain. The state holds the name, and only the picture asks here,
//! so that a change of the file is seen at once and everywhere.
use crate::library::{self, Library};
use crate::look::{Layer, LayerField, Material, MaterialField, Vary};
use agentengine_assets::{Format, Texture as Stored};
use agentengine_core::{Color, Fault, table};
use agentengine_land::TerrainLook;
use agentengine_reflect::{Reader, Reflect, Value, closest};
use agentengine_world::World;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

mod masks;
mod weather;
pub(crate) use weather::{Climate, Treatment, Weather, weathering};

/// Below `assets`.
pub const FOLDER: &str = "materials";

/// All files of a game.
#[derive(Clone, Default)]
pub struct Materials {
    /// By name, without any `like`. After a mistake in its file it is as it was before.
    known: BTreeMap<String, Material>,
    // A named default can also opt out of an automatic treatment. Keep that choice
    // outside the flattened material, whose users expect no inheritance directives.
    resets: BTreeMap<String, Vec<MaterialField>>,
    faults: Vec<Fault>,
}

impl Materials {
    /// `texts` are the name, the path and what is in the file.
    pub fn read(texts: Vec<(String, String, String)>, before: &Self) -> Self {
        let mut faults = Vec::new();
        let mut files = BTreeMap::new();
        for (name, path, text) in texts {
            let path = format!("assets/{path}");
            match read(&path, &text) {
                Ok(look) => drop(files.insert(name, (path, Some(look)))),
                Err(wrong) => {
                    faults.extend(wrong);
                    files.insert(name, (path, None));
                }
            }
        }
        let mut all = Self { faults, ..Self::default() };
        for name in files.keys() {
            all.join(name, &files, before, &mut Vec::new());
        }
        all
    }

    /// Put one there, after those that it is like.
    fn join(
        &mut self,
        name: &str,
        files: &BTreeMap<String, (String, Option<Material>)>,
        before: &Self,
        above: &mut Vec<String>,
    ) {
        if self.known.contains_key(name) {
            return;
        }
        let Some((path, look)) = files.get(name) else { return };
        let Some(look) = look else {
            // One that never was right is not there, and its mistake is told.
            self.known.extend(before.known.get(name).map(|old| (name.to_owned(), old.clone())));
            self.resets.extend(before.resets.get(name).map(|old| (name.to_owned(), old.clone())));
            return;
        };
        above.push(name.to_owned());
        for other in names(look) {
            let cause = if above.iter().any(|above| above == other) {
                let fix = "say in one of them what it is by itself";
                Fault::new(format!("materials are like each other: {} > {other}", above.join(" > "))).fix(fix)
            } else if !files.contains_key(other) {
                missing(other, files.keys())
            } else {
                self.join(other, files, before, above);
                continue;
            };
            self.faults.push(cause.at(path, 0));
        }
        above.pop();
        let whole = self.whole(look).into_owned();
        let choices: Vec<_> = [MaterialField::Waterline, MaterialField::Vary]
            .into_iter()
            .filter(|field| self.resets(look, *field))
            .collect();
        if !choices.is_empty() {
            self.resets.insert(name.to_owned(), choices);
        }
        self.known.insert(name.to_owned(), whole);
    }

    pub(crate) fn resets(&self, own: &Material, field: MaterialField) -> bool {
        own.reset.as_deref().is_some_and(|reset| reset.contains(&field))
            || own.like.as_ref().and_then(|name| self.resets.get(name)).is_some_and(|reset| reset.contains(&field))
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.known.keys()
    }

    /// Whether this material or the one it is like asks for `polish`. Free of the copy that `whole` makes.
    pub(crate) fn polishes(&self, own: &Material) -> bool {
        own.polish || own.like.as_ref().and_then(|name| self.known.get(name)).is_some_and(|base| base.polish)
    }

    /// A material with all that it takes from others.
    pub fn whole<'a>(&self, own: &'a Material) -> Cow<'a, Material> {
        if names(own).next().is_none() {
            return Cow::Borrowed(own);
        }
        let mut whole = match &own.like {
            None => own.clone(),
            Some(name) => match self.known.get(name) {
                Some(base) => own.beside(base),
                // Somebody has to see that it is not there.
                None => return Cow::Owned(Material::unshaded(Color::rgb(1., 0., 0.8))),
            },
        };
        if let Some(over) = &mut whole.over
            && let Some(name) = over.like.take()
        {
            match self.known.get(&name) {
                Some(base) => over.fill(base),
                None => over.color = Color::rgb(1., 0., 0.8),
            }
        }
        Cow::Owned(whole)
    }
}

impl Materials {
    /// Why the file of this name does not get its surface function.
    fn function_fault(&self, name: &str, library: &Library) -> Option<Fault> {
        let fault = crate::functions::fault(self.known.get(name)?, false, library)?;
        // A mistake in the function has its own place.
        let is_here = fault.file.is_empty();
        Some(if is_here { fault.at(format!("assets/{FOLDER}/{name}.toml"), 0) } else { fault })
    }
}

/// Those that a material asks for itself.
fn names(look: &Material) -> impl Iterator<Item = &String> {
    look.like.iter().chain(look.over.iter().filter_map(|over| over.like.as_ref()))
}

fn missing<'a>(name: &str, known: impl Iterator<Item = &'a String>) -> Fault {
    let fix = match closest(name, known.map(String::as_str)) {
        none if none.is_empty() => {
            format!("write assets/{FOLDER}/{name}.toml, or look for a finished one: `agentengine kits {name}`")
        }
        advice => advice,
    };
    Fault::new(format!("there is no material `{name}`")).fix(fix)
}

fn read(path: &str, text: &str) -> Result<Material, Vec<Fault>> {
    let mut look: Material = library::read(path, text)?;
    // A picture is multiplied with the color, and the usual one is not quite white.
    let says_color = table::parse(path, text).is_ok_and(|value: Value| value.get("color").is_some());
    if look.texture.is_some() && look.like.is_none() && !says_color {
        look.color = Color::WHITE;
    }
    Ok(look)
}

/// What is wrong in the files, also of those that nothing shows yet.
pub fn mistakes(library: &Library) -> Vec<Fault> {
    let all = library.materials();
    let mut faults = all.faults.clone();
    faults.extend(library.functions().mistakes().cloned());
    for fault in all.names().filter_map(|name| all.function_fault(name, library)) {
        if !faults.contains(&fault) {
            faults.push(fault);
        }
    }
    faults
}

/// Check a named map even if no current view reads it. Only `check` needs to see its source.
pub(crate) fn map_fault(library: &Library, root: &std::path::Path, field: &str, file: &str) -> Option<Fault> {
    if file.starts_with(crate::paint::PREFIX) {
        return None;
    }
    let name = crate::dye::read(file).map_or(file, |(name, _)| name);
    if let Some(own) = crate::textures::own(name) {
        return own.err();
    }
    let (path, map) = match library.find::<Stored>(name) {
        Ok(found) => found,
        Err(fault) => return Some(fault),
    };
    if map.layers != 1 {
        return Some(
            Fault::new(format!("`{field}` needs a single image, this array has {} layers", map.layers))
                .fix("name one of the images in the array instead"),
        );
    }
    // Two channels can be enough for an ORM when metal is zero. Report only a real loss.
    if map.format == Format::Bc5 && matches!(field, "texture" | "orm" | "emission_texture") {
        let bytes = std::fs::read(root.join("assets").join(&path)).ok()?;
        let (_, _, rgba) = agentengine_assets::picture(&path, &bytes).ok()?;
        if rgba.as_chunks::<4>().0.iter().any(|p| p[2] != 0 || (field == "texture" && p[3] != 255)) {
            let cause = format!("normal compression drops the blue and alpha channels of `{field}`");
            return Some(Fault::new(cause).fix(format!("use `compress = \"color\"` for `{path}` in assets.toml")));
        }
    }
    None
}

/// Names that do not exist, and mistakes in the files of those that do, for somebody who takes no picture.
pub fn problems(world: &World, library: &Library) -> Vec<Fault> {
    let mut faults = Vec::new();
    let mut told = BTreeSet::new();
    let mut look = |entity, part: &str, name: &String| {
        let all = library.materials();
        if !all.known.contains_key(name) && told.insert(name.clone()) {
            let broken = all.faults.iter().filter(|fault| fault.file.ends_with(&format!("/{name}.toml")));
            let broken: Vec<_> = broken.cloned().collect();
            if broken.is_empty() {
                let fault = missing(name, all.names());
                faults.push(Fault { cause: format!("`{}`/{part}: {}", world.label(entity), fault.cause), ..fault });
            }
            faults.extend(broken);
        }
    };
    for (entity, own) in world.all::<Material>() {
        names(own).for_each(|name| look(entity, "material", name));
    }
    for (entity, mesh) in crate::made::described(world, library) {
        let crate::look::Mesh::Model { file, .. } = mesh else { continue };
        let made = crate::made::named(&file, library);
        if world.has::<crate::Blocks>(entity) {
            continue;
        }
        for portion in made.iter().flat_map(|made| made.portions()) {
            portion.mesh.material.iter().for_each(|name| look(entity, "mesh", name));
        }
    }
    for (entity, blocks) in world.all::<crate::Blocks>() {
        for own in blocks.kinds.values().chain(blocks.sides.values()) {
            names(own).for_each(|name| look(entity, "blocks", name));
        }
    }
    for (entity, own) in world.all::<TerrainLook>() {
        for layer in [&own.ground, &own.path, &own.shore, &own.cliff, &own.peak] {
            layer.like.iter().for_each(|name| look(entity, "terrain_look", name));
        }
    }
    faults.extend(crate::blocks::problems(world, library));
    let all = library.materials();
    let mut told: Vec<Fault> = Vec::new();
    for (entity, own) in world.all::<Material>() {
        if !crate::functions::wanted(own)
            && !own.like.as_ref().and_then(|name| all.known.get(name)).is_some_and(crate::functions::wanted)
        {
            continue;
        }
        let sways = world.has::<crate::surface::Sway>(entity);
        let Some(fault) = crate::functions::fault(&all.whole(own), sways, library) else { continue };
        let base = own.like.as_ref().and_then(|name| all.function_fault(name, library));
        let fault = base.unwrap_or_else(|| match fault.file.is_empty() {
            true => Fault { cause: format!("`{}`/material: {}", world.label(entity), fault.cause), ..fault },
            false => fault,
        });
        if !told.contains(&fault) {
            told.push(fault);
        }
    }
    faults.append(&mut told);
    faults.extend(crate::screen::problems(world, library));
    for (entity, own) in world.all::<TerrainLook>() {
        if own.mesh_tint.is_some()
            && (own.bank.is_none()
                || !crate::made::has_mesh(world, entity)
                || world.get::<Material>(entity).is_some()
                || world.get::<crate::surface::Sway>(entity).is_some())
        {
            let name = world.label(entity);
            faults.push(
                Fault::new(format!("`{name}`/terrain_look/mesh_tint has no bank mesh to tint"))
                    .fix("Use mesh_tint on an opaque mesh with terrain_look.bank and no material or sway"),
            );
        }
    }
    faults
}

/// Once a scene is loaded, an omitted field looks like one set to its default. A reset keeps that choice.
fn hollow(
    like: Option<&String>,
    value: &Value,
    made: &dyn Reflect,
    usual: &dyn Reflect,
    own: &[&str],
    out: &mut Reader,
) {
    let (Some(said), true) = (value.as_object(), out.is_strict()) else { return };
    let Some(name) = like else {
        if said.get("reset").is_some_and(Value::is_array) {
            out.within("reset", |out| {
                out.problem("`reset` needs a material to inherit from", "name it with `like`, or leave out `reset`")
            });
        }
        return;
    };
    let (made, usual) = (made.to_value(), usual.to_value());
    let reset =
        made.get("reset").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
    for key in said.keys().map(String::as_str) {
        if matches!(key, "like" | "reset") || own.contains(&key) || reset.contains(&key) {
            continue;
        }
        if let Some(own) = made.get(key).filter(|own| usual.get(key) == Some(own)) {
            let cause = format!("`{key}` is {own} as usual, so `{name}` still decides it");
            let mut fields = reset.clone();
            fields.push(key);
            let fix = format!("leave out `{key}` to inherit it, or use `reset = {fields:?}` to set it to {own}");
            out.within(key, |out| out.problem(cause, fix));
        }
    }
}

impl Material {
    /// This one, inheriting everything at its default except the fields in `reset`.
    fn beside(&self, base: &Self) -> Self {
        let usual = Self::default();
        let mut whole = base.clone();
        macro_rules! take {
            ($($field:ident: $kind:ident),+ $(,)?) => {{
                // A new field that is not in the list is an error here.
                let Self { like: _, reset, numbers, $($field),+ } = self;
                let reset = reset.as_deref().unwrap_or_default();
                $(if *$field != usual.$field || reset.contains(&MaterialField::$kind) {
                    whole.$field.clone_from($field);
                })+
                // They belong to their shader, and join by name.
                if whole.shader != base.shader || reset.contains(&MaterialField::Numbers) {
                    whole.numbers.clear();
                }
                whole.numbers.extend(numbers.iter().map(|(name, value)| (name.clone(), *value)));
            }};
        }
        take! {
            color: Color, metallic: Metallic, roughness: Roughness, emission: Emission, energy: Energy,
            finish: Finish, texture: Texture, normal: Normal, tile: Tile, shadow: Shadow,
            normal_strength: NormalStrength, orm: Orm, emission_texture: EmissionTexture, height: Height,
            mapping: Mapping, vary: Vary, flow: Flow, over: Over, wet: Wet, bend: Bend, cut: Cut, through: Through,
            waterline: Waterline, weather: Weather, polish: Polish, shader: Shader,
        }
        whole
    }
    /// See [`hollow`].
    pub(crate) fn told(&self, value: &Value, reader: &mut Reader) {
        hollow(self.like.as_ref(), value, self, &Self::default(), &[], reader);
    }
}

impl Layer {
    /// Take from a material what is as usual here.
    fn fill(&mut self, base: &Material) {
        let usual = Self::default();
        let reset = self.reset.take().unwrap_or_default();
        macro_rules! take {
            ($($field:ident: $kind:ident),+) => {$(
                if self.$field == usual.$field && !reset.contains(&LayerField::$kind) {
                    self.$field.clone_from(&base.$field);
                }
            )+};
        }
        take! { color: Color, texture: Texture, normal: Normal, tile: Tile, roughness: Roughness }
    }
    pub(crate) fn told(&self, value: &Value, reader: &mut Reader) {
        let own = ["by", "amount", "soft", "size", "mask"];
        hollow(self.like.as_ref(), value, self, &Self::default(), &own, reader);
    }
}

/// What a terrain is made of, with the pictures of the materials that its layers name.
pub fn of_terrain(look: &TerrainLook, library: &Library) -> TerrainLook {
    terrain_layers(look.clone(), library)
}

pub(crate) fn terrain_layers(mut look: TerrainLook, library: &Library) -> TerrainLook {
    for layer in [&mut look.ground, &mut look.path, &mut look.shore, &mut look.cliff, &mut look.peak] {
        let Some(name) = &layer.like else { continue };
        let named = Material { like: Some(name.clone()), ..Material::default() };
        let base = library.materials().whole(&named).into_owned();
        let color = layer.color.unwrap_or(base.color);
        // Its lighter and darker places are the two colors of a terrain.
        let second = if base.vary == Vary::None { color } else { color.darkened(0.12) };
        layer.color = Some(color);
        layer.second = layer.second.or(Some(second));
        layer.texture = layer.texture.take().or(base.texture);
        layer.normal = layer.normal.take().or(base.normal);
        layer.size = layer.size.or(Some(base.tile));
        layer.roughness = layer.roughness.or(Some(base.roughness));
        // The bank shader can read these too. A terrain without it keeps the pictures and cost it had.
        if look.bank.is_some() {
            layer.orm = layer.orm.take().or(base.orm.filter(|_| base.shader.is_none()));
            layer.height = layer.height.take().or(base.height);
            layer.normal_strength = layer.normal_strength.or(Some(base.normal_strength));
            layer.wet = layer.wet.or(Some(base.wet));
        }
    }
    look
}

/// The color that a picture has from far away.
pub fn mean(file: &str, library: &Library) -> Color {
    let Ok((_, stored)) = library.find::<Stored>(file) else { return Color::WHITE };
    let texels = stored.rgba(0, stored.levels - 1);
    let texels = texels.as_chunks::<4>().0;
    let part =
        |k: usize| texels.iter().map(|texel| f64::from(texel[k])).sum::<f64>() / 255. / texels.len().max(1) as f64;
    Color::rgb(part(0), part(1), part(2))
}
