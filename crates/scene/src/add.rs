//! File layers. A replacement starts a new document. An addition changes only the fields that it names. The original
//! texts stay beside the resolved one, to tell where a value comes from.
mod added;
mod budget;
mod merge;
mod source;
mod text;
pub(crate) use added::{protected, transfer};
pub(crate) use budget::{
    Copies, bytes, cost as copy_cost, declaration, dependency, embedding, part_name, references, step,
};
pub use merge::{Finished, Overlay};

use crate::build::Template;
use crate::file::{File, Kind, VALUES};
use crate::{Edits, Scenes};
use agentengine_core::{Fault, Result};
use agentengine_reflect::StateHash;
use agentengine_world::Types;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The file a patch changes. A normal file returns its own path.
pub fn target(path: &str) -> String {
    if let Some((base, ext @ ("toml" | "json"))) = path.rsplit_once('.')
        && let Some(base) = base.strip_suffix(".add")
    {
        return format!("{base}.{ext}");
    }
    path.into()
}

#[derive(Default)]
pub(crate) struct Sources {
    /// The files of the game itself. They share what is parsed with the resolved ones.
    original: Option<Box<Scenes>>,
    /// What each changed file is made of, in order. It begins with that of the game, unless a layer has replaced it.
    files: BTreeMap<String, Vec<Arc<File>>>,
    /// The bytes that the templates can still take.
    remaining: usize,
    /// Places of names in a `remove` that a layer has taken out of the file itself.
    cleared: BTreeMap<String, BTreeSet<u32>>,
    /// Take these included entities away before the file makes them anew.
    recreated: BTreeMap<String, BTreeSet<String>>,
    pub(super) warnings: Vec<Fault>,
}

impl Scenes {
    /// The files of the game itself, if there are layers.
    pub(crate) fn game_files(&self) -> impl Iterator<Item = &Arc<File>> {
        self.sources.iter().filter_map(|sources| sources.original.as_ref()).flat_map(|game| game.files.values())
    }

    /// The scenes of the game without any layer, for these types. They count what their templates need, but nothing
    /// limits them.
    pub(crate) fn stock(&self, types: &Types) -> Option<Arc<Self>> {
        let original = self.sources.as_ref()?.original.as_ref()?;
        let make = || {
            let mut stock = original.with_cache(Default::default());
            // Both can share a template, and its handles stand for names of this one, also after a reload.
            stock.later = self.later.clone();
            stock.sources = Some(Arc::default());
            Arc::new(stock)
        };
        Some(self.cache_for(types).stock.get_or_insert_with(make).clone())
    }

    /// Whether this template of the game is the same with the layers.
    pub(crate) fn is_unchanged(&self, own: &Template) -> bool {
        let Some(sources) = &self.sources else { return true };
        let Some(original) = &sources.original else { return true };
        let used = || own.uses.iter().filter_map(|path| self.files.get(path));
        // `include = ["props/*"]` can mean a scene that a layer has added.
        let is_open = |file: &Arc<File>| {
            let include = file.root.get("include");
            let names = include.map(|node| node.list().unwrap_or(std::slice::from_ref(node)));
            names.into_iter().flatten().any(|name| name.text().is_some_and(|text| text.contains('*')))
        };
        let is_new = |path: &String| Kind::of(path) == Some(Kind::Scene) && !original.files.contains_key(path);
        own.faults.is_empty()
            && !own.uses.iter().any(|path| sources.files.contains_key(path))
            && self.mapped.contains(&own.file) == original.mapped.contains(&own.file)
            && !(sources.files.contains_key(VALUES) && used().any(|file| !file.used.is_empty()))
            && !(sources.files.keys().any(is_new) && used().any(is_open))
    }

    pub(crate) fn copies_fit(&self, path: &str, total: usize) -> bool {
        self.sources.as_ref().filter(|sources| sources.original.is_some()).is_none_or(|sources| {
            self.cache().copies.get_or_insert_with(|| Box::new(Copies::new(sources.remaining))).reserve(path, total)
        })
    }

    /// How much `copies_fit` still allows in all for this template.
    pub(crate) fn copies_left(&self, path: &str) -> usize {
        let sources = self.sources.as_ref().filter(|sources| sources.original.is_some());
        sources.map_or(usize::MAX, |sources| {
            self.cache().copies.get_or_insert_with(|| Box::new(Copies::new(sources.remaining))).room(path)
        })
    }

    /// A native removal is satisfied if a layer has already removed the local definition.
    pub(crate) fn cleared(&self, file: &File, at: u32) -> bool {
        self.sources
            .as_ref()
            .and_then(|sources| sources.cleared.get(&file.path))
            .is_some_and(|places| places.contains(&at))
    }

    pub(crate) fn recreated(&self, path: &str) -> Option<&BTreeSet<String>> {
        self.sources.as_ref()?.recreated.get(path)
    }

    /// A recreated entity has the same merged text as a partial override.
    /// Record that difference only for files that actually contain such a reset.
    pub(crate) fn hash_file(&self, file: &File, hash: &mut StateHash) {
        file.root.hash(hash);
        if let Some(names) = self.recreated(&file.path) {
            hash.bytes(b"recreated entities");
            hash.word(names.len() as u64);
            for name in names {
                hash.bytes(name.as_bytes());
            }
        }
    }

    #[cfg(test)]
    pub fn layered(&self, files: impl IntoIterator<Item = (String, String, String)>) -> Result<Self> {
        self.layered_bounded(files, &mut (512 << 20))
    }

    /// Apply (layer name, asset path, text) in precedence order. The file read for a replacement precedes its
    /// addition. `left` are the bytes that the pack, other documents and tables have left, and it goes down.
    pub fn layered_bounded<S: AsRef<str>>(
        &self,
        files: impl IntoIterator<Item = (S, S, S)>,
        left: &mut usize,
    ) -> Result<Self> {
        if self.sources.is_some() {
            return Err(Fault::new("these scenes have layers already").fix("give all layers to the scenes of the game"));
        }
        let mut documents = BTreeMap::new();
        let mut sources = Sources::default();
        for (name, path, text) in files {
            let (name, path, text) = (name.as_ref(), path.as_ref(), text.as_ref());
            let key = target(path);
            if Kind::of(&key).is_none() {
                continue;
            }
            let stock = self.files.get(&key).filter(|_| key != path);
            documents
                .entry(key.clone())
                .or_insert_with(|| Overlay::new(&key, stock.map(|file| file.text.clone())))
                .put_bounded(name, path, text, left)?;
            let inputs = sources.files.entry(key.clone()).or_insert_with(|| stock.cloned().into_iter().collect());
            if key == path {
                inputs.clear();
            }
            // Every key keeps its place here. Only the combined file puts constants in.
            inputs.push(Arc::new(File::parse(&format!("mods/{name}/{path}"), Kind::Values, text, None)));
        }
        if documents.is_empty() {
            return Ok(self.clone());
        }
        let (mut texts, mut cleared) = (BTreeMap::new(), Vec::new());
        for (path, document) in documents {
            let done = document.finish(left)?;
            sources.warnings.extend(done.hints);
            cleared.push((path.clone(), done.cleared));
            texts.extend(done.text.map(|text| (path, text)));
        }
        budget::expansions(self, &texts, left)?;
        let mut next = self.with(texts.into_iter().map(|(path, text)| (path, Some(Ok(text)))));
        for (path, removed) in cleared.into_iter().filter(|(_, removed)| !removed.is_empty()) {
            let Some(file) = next.files.get(&path) else { continue };
            let places = sources.cleared.entry(path).or_default();
            for (keys, names) in &removed {
                if keys.is_empty()
                    && file.kind == Kind::Scene
                    && file.root.get("include").is_some()
                    && let Some(entities) = file.root.get("entities")
                {
                    for name in names.iter().filter(|name| entities.get(name).is_some()) {
                        sources.recreated.entry(file.path.clone()).or_default().insert(name.clone());
                    }
                }
                let node = keys.iter().try_fold(&file.root, |node, key| node.get(key));
                let Some(removed) = node.and_then(|node| node.get("remove")) else { continue };
                let list = removed.list().unwrap_or_else(|| std::slice::from_ref(removed));
                places.extend(
                    list.iter().filter(|entry| entry.text().is_some_and(|s| names.contains(s))).map(|entry| entry.at),
                );
            }
        }
        sources.original = Some(Box::new(self.clone()));
        sources.remaining = *left;
        next.folder = None;
        next.sources = Some(Arc::new(sources));
        *next.cache() = Default::default();
        Ok(next)
    }

    /// The scenes after these edits. With layers they have to come from [`towards`](Self::towards), because a text
    /// alone does not say which layer has changed. A copy from there is good for one attempt.
    pub(crate) fn edited(&mut self, edits: &Edits) -> Result<Self, Vec<Fault>> {
        if self.sources.is_some() && self.next_sources.is_none() && !edits.is_empty() {
            let fault = Fault::new("these scenes have layers, so an edit does not say which file it is for");
            return Err(vec![
                fault.fix("apply the layers to the edited files, and compare both with `Scenes::towards`"),
            ]);
        }
        let new = self.with(edits.0.clone());
        self.next_sources = None;
        Ok(new)
    }

    /// Compare resolved texts, including deletions. Use the returned copy with `reload`
    /// or `reload_map` so a failed edit also keeps the old source locations.
    pub fn towards(&self, next: &Self) -> (Self, Edits) {
        let mut edits = Edits::new();
        for key in self.files.keys().filter(|key| !next.files.contains_key(*key)) {
            edits = edits.delete(key);
        }
        for (path, file) in &next.files {
            // The same merged text can now be supplied entirely by a layer.
            // In that case the caller must still reload the live instances.
            if self.text(path) != Some(&file.text)
                || self.recreated(path) != next.recreated(path)
                || self.game_text(path) != next.game_text(path)
            {
                edits = edits.write(path, &file.text);
            }
        }
        if edits.is_empty() && (self.sources.is_some() || next.sources.is_some()) {
            let mut old = self.with_cache(Default::default());
            old.sources.clone_from(&next.sources);
            return (old, edits);
        }
        let mut old = self.clone();
        if !edits.is_empty() {
            old.next_sources = Some(next.sources.clone());
        }
        (old, edits)
    }

    /// What the game itself has at this path.
    fn game_text(&self, path: &str) -> Option<&str> {
        self.sources.as_ref().and_then(|sources| sources.original.as_deref()).unwrap_or(self).text(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::{Also, Component, Reflect, Value};
    use agentengine_world::{Entity, Types, World};

    #[derive(Clone, Reflect, Component)]
    struct Ink {
        amount: u32,
        #[reflect(default)]
        strength: u32,
    }

    fn stock() -> Scenes {
        Scenes::from_texts([
            ("values.toml", "power = 1"),
            ("prefabs/tip.toml", "ink = { amount = 4, strength = \"$power\" }"),
            ("scenes/main.toml", "[entities.pen]\nprefab = 'tip'\n[entities.spare]\nink.amount = 6"),
        ])
    }

    fn world() -> World {
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Ink>();
        World::with_types(types)
    }

    fn layer(name: &str, path: &str, text: &str) -> (String, String, String) {
        (name.into(), path.into(), text.into())
    }

    #[test]
    fn additions_compose_and_report_the_real_sources() -> Result<()> {
        let scenes = stock().layered([
            layer("blue", "values.add.toml", "power = 21"),
            layer("blue", "prefabs/tip.add.toml", "ink.amount = 8"),
            layer("blue", "scenes/main.add.toml", "remove = ['spare']\n[entities.second]\nprefab = 'tip'"),
            layer("red", "scenes/main.add.toml", "[entities.pen]\nink.amount = 13"),
            layer("gold", "scenes/main.add.toml", "# last\n[entities.pen]\nink.amount = 16"),
        ])?;
        let mut world = world();
        let faults = scenes.check(world.types());
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        assert!(
            faults.iter().any(|f| f.cause.contains("red") && f.cause.contains("gold") && f.cause.contains("amount"))
        );
        scenes.load(&mut world, "main")?;
        assert!(world.find("spare").is_none());
        assert_eq!(scenes.scenes().collect::<Vec<_>>(), ["main"]);
        let pen = scenes.where_from(&world, "pen/ink/amount")?;
        assert_eq!(pen.value, 16);
        assert_eq!(pen.lines[0], ("mods/gold/scenes/main.add.toml".into(), 3, "ink.amount = 16".into()));
        let second = scenes.where_from(&world, "second/ink/amount")?;
        assert_eq!(second.value, 8);
        assert_eq!(second.lines[0].0, "mods/blue/prefabs/tip.add.toml");
        let power = scenes.where_from(&world, "second/ink/strength")?;
        assert_eq!(power.value, 21);
        assert_eq!(power.lines[0].0, "mods/blue/values.add.toml");
        Ok(())
    }

    #[test]
    fn local_constants_point_to_the_supplying_patch_even_when_shared_values_have_the_same_name() -> Result<()> {
        let stock = Scenes::from_texts([
            ("values.toml", "power = 6"),
            ("scenes/main.toml", "values.power = 4\nentities.pen.ink.amount = '$power'"),
        ]);
        let scenes = stock.layered([
            layer("one", "scenes/main.add.toml", "values.power = 8"),
            layer("two", "scenes/main.add.toml", "# local\nvalues.power = 10"),
            layer("three", "values.add.toml", "power = 11"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        let where_from = scenes.where_from(&world, "pen/ink/amount")?;
        assert_eq!(where_from.value, 10);
        assert_eq!(where_from.lines[0], ("mods/two/scenes/main.add.toml".into(), 2, "values.power = 10".into()));
        Ok(())
    }

    #[test]
    fn rewriting_constant_references_keeps_entity_and_part_declaration_order() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "first.ink.amount = 1\nsecond.ink.amount = 2"),
            ("prefabs/tip.toml", "parts.a = '$first'\nparts.b = '$second'"),
            (
                "scenes/main.toml",
                "entities.a = '$first'\nentities.b = '$second'\nentities.pen.prefab = 'tip'\n\
                 entities.pen.parts.a.parts.x = '$first'\nentities.pen.parts.a.parts.y = '$second'",
            ),
        ]);
        let edited = base.layered([
            layer("one", "scenes/main.add.toml", "entities.b = '$second'\nentities.pen.parts.a.parts.y = '$second'"),
            layer("one", "prefabs/tip.add.toml", "parts.b = '$second'"),
            layer("two", "scenes/main.add.toml", "entities.a = '$first'\nentities.pen.parts.a.parts.x = '$first'"),
            layer("two", "prefabs/tip.add.toml", "parts.a = '$first'"),
        ])?;
        let (mut before, mut after) = (world(), world());
        base.load(&mut before, "main")?;
        edited.load(&mut after, "main")?;
        assert_eq!(agentengine_reflect::save(&before), agentengine_reflect::save(&after));
        assert_eq!(base.hash(), edited.hash());
        Ok(())
    }

    #[test]
    fn a_whole_table_constant_tracks_the_writer_of_each_entity() -> Result<()> {
        let stock = Scenes::from_texts([
            ("values.toml", "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2\ncrew.b.parts.cap.ink.amount = 3"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let scenes = stock.layered([
            layer("red", "values.add.toml", "crew.a.ink.amount = 11"),
            layer("gold", "values.add.toml", "crew.b.ink.amount = 22"),
            layer("blue", "values.add.toml", "crew.b.parts.cap.ink.amount = 33"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        for (name, amount, writer) in [("a", 11, "red"), ("b", 22, "gold"), ("b.cap", 33, "blue")] {
            let found = scenes.where_from(&world, &format!("{name}/ink/amount"))?;
            assert_eq!(found.value, amount);
            assert_eq!(found.lines[0].0, format!("mods/{writer}/values.add.toml"), "{found}");
        }
        Ok(())
    }

    #[test]
    fn vector_members_in_a_constant_point_to_the_writer_of_the_vector() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "pose.position = [1, 2, 3]\npose.scale = [1, 1, 1]"),
            ("scenes/main.toml", "entities.pen.transform = '$pose'"),
        ]);
        let move_it = layer("move", "values.add.toml", "pose.position = [4, 5, 6]");
        let grow = layer("grow", "values.add.toml", "# twice as wide\npose.scale = [2, 3, 4]");
        for edits in [[move_it.clone(), grow.clone()], [grow, move_it]] {
            let scenes = base.layered(edits)?;
            let mut world = world();
            scenes.load(&mut world, "main")?;
            let found = scenes.where_from(&world, "pen/transform/scale/x")?;
            assert_eq!(found.value.as_f64(), Some(2.));
            assert_eq!(found.lines[0], ("mods/grow/values.add.toml".into(), 2, "pose.scale = [2, 3, 4]".into()));
            let found = scenes.where_from(&world, "pen/transform/position/y")?;
            assert_eq!(found.lines[0], ("mods/move/values.add.toml".into(), 1, "pose.position = [4, 5, 6]".into()));
        }
        Ok(())
    }

    #[test]
    fn a_bad_field_in_a_whole_table_constant_points_to_its_own_writer() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let good = layer("red", "values.add.toml", "crew.a.ink.amount = 11");
        let bad = layer("gold", "values.add.toml", "# the second entity\ncrew.b.ink.amount = 'oops'");
        for edits in [[good.clone(), bad.clone()], [bad, good]] {
            let faults = base.layered(edits)?.check(world().types());
            let fault = faults.iter().find(|f| f.cause.contains("b/ink/amount")).unwrap();
            assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");
        }
        Ok(())
    }

    #[test]
    fn prefab_faults_and_list_members_use_their_own_keys_inside_constants() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Set {
            pens: Vec<Ink>,
        }
        let base = Scenes::from_texts([
            (VALUES, "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let first = layer("red", "values.add.toml", "crew.a.ink.amount = 11");
        let bad = layer("gold", "values.add.toml", "# missing\ncrew.b.prefab = 'missing'");
        let faults = base.layered([first.clone(), bad])?.check(world().types());
        let fault = faults.iter().find(|f| f.cause.contains("no prefab")).unwrap();
        assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");

        let bad = layer("gold", "values.add.toml", "crew.b.at.ring = 3\ncrew.b.at.radius = 'wide'");
        let faults = base.layered([first.clone(), bad])?.check(world().types());
        let fault = faults.iter().find(|f| f.cause.contains("radius")).unwrap();
        assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");

        let list = layer("gold", "values.add.toml", "[[crew.b.set.pens]]\namount = 5\n[[crew.b.set.pens]]\namount = 6");
        let scenes = base.layered([first, list])?;
        let mut types = world().types().clone();
        types.add::<Set>();
        let mut live = World::with_types(types);
        scenes.load(&mut live, "main")?;
        let found = scenes.where_from(&live, "b/set/pens/1/amount")?;
        assert_eq!(found.lines[0], ("mods/gold/values.add.toml".into(), 4, "amount = 6".into()));
        Ok(())
    }

    #[test]
    fn changing_one_field_preserves_a_component_reset_in_a_scene_and_a_prefab() -> Result<()> {
        let stock = Scenes::from_texts([
            ("prefabs/tip.toml", "ink = { amount = 4, strength = 7 }"),
            ("prefabs/clear.toml", "extends = 'tip'\nremove = ['ink']\nink.amount = 6"),
            (
                "scenes/main.toml",
                "[entities.pen]\nprefab = 'tip'\nremove = ['ink']\nink.amount = 9\n[entities.extra]\nprefab = 'clear'",
            ),
        ]);
        let scenes = stock.layered([
            layer("brush", "scenes/main.add.toml", "entities.pen.ink.amount = 12"),
            layer("brush", "prefabs/clear.add.toml", "ink.amount = 13"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        for (name, amount) in [("pen", 12), ("extra", 13)] {
            let ink = world.get::<Ink>(world.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), (amount, 0));
        }
        Ok(())
    }

    #[test]
    fn patching_a_recreated_part_does_not_restore_its_inherited_fields() -> Result<()> {
        let stock = Scenes::from_texts([
            ("prefabs/tip.toml", "parts.cap.ink = { amount = 4, strength = 7 }"),
            ("scenes/main.toml", "[entities.pen]\nprefab = 'tip'\nremove = ['parts.cap']\nparts.cap.ink.amount = 9"),
        ]);
        let scenes =
            stock.layered([layer("brush", "scenes/main.add.toml", "entities.pen.parts.cap.ink.amount = 12")])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        let ink = world.get::<Ink>(world.find("pen.cap").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (12, 0));
        let strength = scenes.where_from(&world, "pen.cap/ink/strength")?;
        assert_eq!(strength.value, 0);
        assert!(strength.lines.iter().all(|(file, _, _)| file != "prefabs/tip.toml"), "{strength}");
        Ok(())
    }

    #[test]
    fn removals_clear_literal_and_inherited_definitions_and_a_later_layer_can_restore_them() -> Result<()> {
        let original = Scenes::from_texts([
            ("prefabs/tip.toml", "ink.amount = 1\nparts.cap.ink.amount = 3"),
            ("scenes/first.toml", "entities.paper.ink = { amount = 4, strength = 7 }"),
            (
                "scenes/main.toml",
                "include = ['first']\n[entities.pen]\nprefab = 'tip'\nink.amount = 6\nparts.cap.ink.amount = 8\n[entities.paper]\nink.amount = 9\n[entities.only]\nink.amount = 10",
            ),
        ]);
        let remove = layer(
            "one",
            "scenes/main.add.toml",
            "remove = ['paper']\nentities.pen.remove = ['ink', 'parts.cap']\nentities.only.remove = ['ink']",
        );
        let edited = original.layered([remove.clone()])?;
        let mut empty = world();
        edited.load(&mut empty, "main")?;
        assert!(empty.find("paper").is_none() && empty.find("pen.cap").is_none());
        for name in ["pen", "only"] {
            assert!(empty.get::<Ink>(empty.find(name).unwrap()).is_none());
        }
        let add_back = layer(
            "two",
            "scenes/main.add.toml",
            "entities.paper.ink.amount = 11\nentities.pen.ink.amount = 12\nentities.pen.parts.cap.ink.amount = 13",
        );
        let restored = original.layered([remove, add_back])?;
        let mut new = world();
        restored.load(&mut new, "main")?;
        for (name, amount) in [("paper", 11), ("pen", 12), ("pen.cap", 13)] {
            assert_eq!(new.get::<Ink>(new.find(name).unwrap()).unwrap().amount, amount);
        }
        assert_eq!(new.get::<Ink>(new.find("paper").unwrap()).unwrap().strength, 0);
        let origin = restored.where_from(&new, "paper/ink/strength")?;
        assert!(!origin.lines.iter().any(|(file, _, _)| file == "scenes/first.toml"), "{origin}");
        let invalid = original.layered([layer("one", "scenes/main.add.toml", "entities.pen.remove = ['unknown']")])?;
        assert!(invalid.load(&mut world(), "main").is_err());
        Ok(())
    }

    #[test]
    fn only_recreation_changes_the_legacy_scene_and_map_hashes() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/first.toml", "entities.paper.ink = { amount = 4, strength = 7 }"),
            ("scenes/main.toml", "include = ['first']\nremove = []\nentities.paper.ink.amount = 9"),
            ("scenes/row/0_0.toml", "entities.pen.ink.amount = 2"),
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['main']\ncells = 'row/*'"),
        ]);
        let change = layer("two", "scenes/main.add.toml", "entities.paper.ink.amount = 11");
        let earlier = base.layered([change.clone()])?;
        let reset = base.layered([layer("one", "scenes/main.add.toml", "remove = ['paper']"), change.clone()])?;
        let types = world().types().clone();
        let hashes = |scenes: &Scenes| -> Result<_> { Ok((scenes.hash(), scenes.map(&types, "field")?.files_hash())) };
        // Captured before adding reset semantics. Existing saves and recordings
        // use these exact digests when no inherited entity has been reset.
        assert_eq!(hashes(&base)?, (5_578_067_488_972_134_288, 16_216_497_145_005_458_537));
        assert_eq!(hashes(&earlier)?, (6_897_428_335_116_496_547, 8_579_181_033_396_362_899));
        assert_eq!(earlier.text("scenes/main.toml"), reset.text("scenes/main.toml"));
        assert_ne!(hashes(&earlier)?.0, hashes(&reset)?.0);
        assert_ne!(hashes(&earlier)?.1, hashes(&reset)?.1);
        let with = |more: &[(String, String, String)]| {
            let first = [layer("one", "scenes/main.add.toml", "remove = ['paper']"), change.clone()];
            base.layered(first.into_iter().chain(more.iter().cloned()))
        };
        let extra = layer("three", "prefabs/extra.toml", "ink.amount = 12");
        let further = with(std::slice::from_ref(&extra))?;
        let mut unchanged = further.map(&types, "field")?;
        assert_eq!(unchanged.files_hash(), hashes(&reset)?.1);
        let paper = unchanged.world.find("paper").unwrap();
        assert_eq!(unchanged.world.get::<Ink>(paper).unwrap().strength, 0);
        let fourth = layer("four", "scenes/main.add.toml", "entities.paper.ink.amount = 22");
        let edited = with(&[extra.clone(), fourth.clone()])?;
        unchanged = edited.map(&types, "field")?;
        let ink = unchanged.world.get::<Ink>(unchanged.world.find("paper").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (22, 0));
        let replacement =
            with(&[extra, fourth, layer("five", "scenes/main.toml", base.text("scenes/main.toml").unwrap())])?;
        assert_eq!(replacement.map(&types, "field")?.files_hash(), hashes(&base)?.1);
        let mut map = earlier.map(&types, "field")?;
        let paper = map.world.find("paper").unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 7);
        let (mut next, edits) = earlier.towards(&reset);
        assert!(!edits.is_empty());
        next.reload_map(&mut map, &edits).unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 0);
        let (mut next, edits) = next.towards(&earlier);
        next.reload_map(&mut map, &edits).unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 7);
        Ok(())
    }

    #[test]
    fn replacement_and_reload_preserve_gameplay_and_discard_bad_edits() -> Result<()> {
        let replaced = layer("one", "scenes/main.toml", "[entities.new]\nink = { amount = 4, strength = 8 }");
        let patch = |text| layer("two", "scenes/main.add.toml", text);
        let mut current = stock().layered([replaced.clone(), patch("entities.new.ink.strength = 10")])?;
        let mut world = world();
        current.load(&mut world, "main")?;
        let id = world.find("new").unwrap();
        assert!(world.find("pen").is_none());
        world.get_mut::<Ink>(id).unwrap().amount = 42;
        let before = current.hash();
        let bad = stock().layered([replaced.clone(), patch("entities.new.ink.strength = 'wrong'")])?;
        let (mut candidate, edits) = current.towards(&bad);
        assert!(candidate.reload(&mut world, &edits).is_err());
        assert_eq!(current.hash(), before);
        assert_eq!(world.get::<Ink>(id).unwrap().strength, 10);
        let next = stock().layered([replaced, patch("entities.new.ink.strength = 12")])?;
        let (mut candidate, edits) = current.towards(&next);
        candidate.reload(&mut world, &edits).unwrap();
        current = candidate;
        let ink = world.get::<Ink>(id).unwrap();
        assert_eq!((ink.amount, ink.strength), (42, 12));
        assert_ne!(current.hash(), before);
        assert_eq!(current.where_from(&world, "new/ink/strength")?.lines[0].0, "mods/two/scenes/main.add.toml");
        Ok(())
    }

    #[test]
    fn inspection_with_incomplete_types_cannot_change_provenance_or_hashes() -> Result<()> {
        let make = || stock().layered([layer("extra", "scenes/main.add.toml", "entities.bonus.ink.amount = 6")]);
        let cold = make()?;
        let inspected = make()?;
        inspected.clone().additions(&Types::new(), |_, _, _| {});
        let snapshot = |scenes: &Scenes| -> Result<_> {
            let mut world = world();
            scenes.load(&mut world, "main")?;
            assert!(world.source_stamp(world.find("bonus").unwrap()).is_some());
            let mut hash = StateHash::new();
            world.hash_state(&mut hash);
            Ok((hash.finish(), agentengine_reflect::save(&world)))
        };
        assert_eq!(snapshot(&cold)?, snapshot(&inspected)?);
        Ok(())
    }

    fn revision(stock: bool, amount: u32) -> Result<Scenes> {
        let text = if stock { "entities.pen.ink.amount = 1" } else { "" };
        Scenes::from_texts([("scenes/main.toml", text)]).layered([layer(
            "draw",
            "scenes/main.add.toml",
            &format!("entities.pen.ink.amount = {amount}"),
        )])
    }

    #[test]
    fn a_surviving_entity_follows_ownership_changes_on_each_reload() -> Result<()> {
        for first in [3, 2] {
            let mut hot = revision(true, 2)?;
            let mut live = world();
            hot.load(&mut live, "main")?;
            let pen = live.find("pen").unwrap();
            for (stock, amount) in [(false, first), (false, 4), (true, 5), (false, 6), (true, 6), (true, 7)] {
                let cold = revision(stock, amount)?;
                let (mut next, edits) = hot.towards(&cold);
                next.reload(&mut live, &edits).unwrap();
                hot = next;
                let mut fresh = world();
                cold.load(&mut fresh, "main")?;
                assert_eq!(live.find("pen"), Some(pen));
                assert_eq!(live.get::<Ink>(pen).unwrap().amount, amount);
                assert_eq!(agentengine_reflect::save(&live), agentengine_reflect::save(&fresh));
            }
        }
        Ok(())
    }

    fn unowned_pen(adopted: bool) -> Result<(Scenes, World, Entity)> {
        let hot = revision(false, 2)?;
        let mut live = world();
        hot.load(&mut live, "main")?;
        let mut pen = live.find("pen").unwrap();
        if adopted {
            assert!(live.despawn(pen));
            pen = live.spawn("pen");
            crate::adopt(&mut live, pen, "main")?;
        } else {
            // The old save format carried no proof of ownership.
            live.set_source_stamp(pen, None);
        }
        live.with(pen, Ink { amount: 37, strength: 3 });
        Ok((hot, live, pen))
    }

    #[test]
    fn repeated_layer_edits_keep_unstamped_and_replaced_instances() -> Result<()> {
        for adopted in [false, true] {
            let (mut hot, mut live, pen) = unowned_pen(adopted)?;
            let empty = Scenes::from_texts([("scenes/main.toml", "")]);
            for cold in [revision(false, 3)?, revision(false, 4)?, empty] {
                let (mut next, edits) = hot.towards(&cold);
                let changes = next.reload(&mut live, &edits).unwrap();
                if cold.sources.is_some() {
                    assert!(changes.is_empty());
                }
                hot = next;
                assert_eq!(live.find("pen"), Some(pen));
                assert_eq!(live.get::<Ink>(pen).unwrap().amount, 37);
                assert_eq!(live.source_stamp(pen), None);
            }
        }
        Ok(())
    }

    #[test]
    fn manual_prefab_replacements_do_not_belong_to_the_layer() -> Result<()> {
        let stock = Scenes::from_texts([("prefabs/tip.toml", "")]);
        let layered = stock.layered([layer(
            "draw",
            "prefabs/tip.add.toml",
            "parts.cap.ink.amount = 1\nparts.cap.parts.clip = {}\nparts.nib.ink.amount = 2",
        )])?;
        let mut live = world();
        let changes = agentengine_reflect::json!({
            "remove": ["parts.cap"],
            "parts": {
                "cap": {"ink": {"amount": 37}, "parts": {"clip": {}}},
                "nib": {"ink": {"amount": 38}}
            }
        });
        let pen = layered.spawn(&mut live, "tip", "pen", changes)?;
        let cap = live.find("pen.cap").unwrap();
        let clip = live.find("pen.cap.clip").unwrap();
        let nib = live.find("pen.nib").unwrap();
        // A save missing this layer should omit only the original part with a field override.
        for id in [cap, clip, nib] {
            let origin = live.get::<crate::Origin>(id).unwrap();
            assert_eq!(stock.missing_instance(&live, id, origin), id == nib);
        }
        let (mut next, edits) = layered.towards(&stock);
        next.reload(&mut live, &edits).unwrap();
        assert!(!live.contains(nib));
        assert_eq!(live.find("pen.cap"), Some(cap));
        assert_eq!(live.parent(cap), Some(pen));
        assert_eq!(live.parent(clip), Some(cap));
        assert_eq!(live.get::<Ink>(cap).unwrap().amount, 37);
        assert_eq!(live.source_stamp(cap), None);
        Ok(())
    }

    #[test]
    fn a_whole_file_can_change_ownership_without_changing_its_text() -> Result<()> {
        let files =
            [("scenes/main.toml", "entities.pen.ink.amount = 1"), ("prefabs/tip.toml", "parts.cap.ink.amount = 2")];
        let stock = Scenes::from_texts(files);
        let layered =
            Scenes::from_texts::<&str, &str>([]).layered(files.map(|(path, text)| layer("draw", path, text)))?;
        let load = |scenes: &Scenes| -> Result<_> {
            let mut live = world();
            scenes.load(&mut live, "main")?;
            scenes.spawn(&mut live, "tip", "spare", ())?;
            Ok(live)
        };
        let mut hot = stock.clone();
        let mut live = load(&stock)?;
        for cold in [&layered, &stock, &layered] {
            let (mut next, edits) = hot.towards(cold);
            assert!(!edits.is_empty());
            assert_eq!(next.reload(&mut live, &edits).unwrap().len(), 4);
            assert_eq!(agentengine_reflect::save(&live), agentengine_reflect::save(&load(cold)?));
            hot = next;
        }
        Ok(())
    }

    #[test]
    fn reload_preserves_an_adopted_replacement_after_a_round_trip() -> Result<()> {
        for order in [["main", "main"], ["main", "side"], ["side", "main"]] {
            let original = Scenes::from_texts([
                ("scenes/main.toml", "entities.pen.ink.amount = 5"),
                ("scenes/side.toml", "entities.paper.ink.amount = 6"),
            ]);
            let parent = if order[0] == order[1] { "main" } else { "side" };
            let current = original.layered([
                layer("extra", "scenes/main.add.toml", "entities.bonus.ink.amount = 1"),
                layer("extra", &format!("scenes/{parent}.add.toml"), "entities.temporary.ink.amount = 2"),
            ])?;
            let mut world = world();
            current.load(&mut world, order[0])?;
            if order[0] != order[1] {
                current.load(&mut world, order[1])?;
            }
            let bonus = world.find("bonus").unwrap();
            let temporary = world.find("temporary").unwrap();
            assert!(world.despawn(bonus));
            let adopted = world.spawn("bonus");
            assert_eq!(adopted.index(), bonus.index());
            assert_ne!(adopted, bonus);
            crate::adopt(&mut world, adopted, "main")?;
            world.with(adopted, Ink { amount: 37, strength: 3 });
            world.attach(adopted, Some(temporary))?;
            assert!(world.source_stamp(adopted).is_none());
            let reader = agentengine_reflect::Reader::strict().give(Arc::new(world.types().clone()));
            let (mut world, _) = agentengine_reflect::load_with::<World>(&agentengine_reflect::save(&world), reader)?;
            let (mut next, edits) = current.towards(&original);
            next.reload(&mut world, &edits).unwrap();
            assert!(!world.contains(temporary));
            assert_eq!(world.find("bonus"), Some(adopted));
            assert_eq!(world.parent(adopted), None);
            assert_eq!(world.get::<Ink>(adopted).unwrap().amount, 37);
        }
        Ok(())
    }

    #[test]
    fn protected_hierarchies_keep_their_attachments_in_either_spawn_order() -> Result<()> {
        let stock = Scenes::from_texts([("scenes/main.toml", "")]);
        let current = stock.layered([layer(
            "draw",
            "scenes/main.add.toml",
            "entities.temporary = {}\nentities.pen = {}\nentities.cap = {}",
        )])?;
        for (order, indirect) in [(["cap", "pen"], false), (["pen", "cap"], false), (["cap", "pen"], true)] {
            let mut live = world();
            current.load(&mut live, "main")?;
            let temporary = live.find("temporary").unwrap();
            for name in order {
                assert!(live.despawn(live.find(name).unwrap()));
            }
            for name in order {
                let replacement = live.spawn(name);
                crate::adopt(&mut live, replacement, "main")?;
            }
            let pen = live.find("pen").unwrap();
            let cap = live.find("cap").unwrap();
            let parent = if indirect {
                let holder = live.spawn("holder");
                live.attach(holder, Some(pen))?;
                holder
            } else {
                pen
            };
            live.attach(cap, Some(parent))?;
            live.attach(pen, Some(temporary))?;
            let (mut next, edits) = current.towards(&stock);
            next.reload(&mut live, &edits).unwrap();
            assert!(!live.contains(temporary));
            assert!(live.contains(pen));
            assert_eq!(live.parent(pen), None);
            assert_eq!(live.parent(cap), Some(parent), "{order:?}");
            if indirect {
                assert_eq!(live.parent(parent), Some(pen));
            }
        }
        Ok(())
    }

    #[test]
    fn a_bad_field_points_to_the_file_that_supplied_it() -> Result<()> {
        let scenes = stock().layered([
            layer("first", "scenes/main.add.toml", "entities.pen.ink.amount = 12"),
            layer("last", "scenes/main.add.toml", "# in the last layer\n[entities.pen]\nunknown = {}"),
        ])?;
        let faults = scenes.check(world().types());
        assert!(
            faults
                .iter()
                .any(|f| f.file == "mods/last/scenes/main.add.toml" && f.line == 3 && f.cause.contains("unknown")),
            "{faults:?}"
        );
        Ok(())
    }

    #[test]
    fn the_entity_limit_includes_the_parts_of_every_copy() -> Result<()> {
        let parts = "[parts.a]\n[parts.b]\n[parts.c]\n[parts.d]\n[parts.e]";
        let scene = "[entities.group]\nprefab = 'several'\nat = { ring = 20000, radius = 1 }";
        let scenes = stock()
            .layered([layer("lots", "prefabs/several.toml", parts), layer("lots", "scenes/copies.toml", scene)])?;
        let faults = scenes.check(world().types());
        assert!(faults.iter().any(|f| f.cause.contains("100000") && f.file.contains("copies.toml")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn placements_and_prefab_embeddings_spend_the_same_allowance_before_cloning() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>();
        let values = layer("big", "values.toml", &format!("label = '{}'", "x".repeat(4096)));
        let direct = layer(
            "big",
            "scenes/direct.toml",
            "[entities.sign]\nlabel.text = '$label'\nat = { ring = 40, radius = 1 }",
        );
        let prefab = layer("big", "prefabs/sign.toml", "label.text = '$label'");
        let placed =
            layer("big", "scenes/placed.toml", "[entities.sign]\nprefab = 'sign'\nat = { ring = 40, radius = 1 }");
        let many = (0..40).map(|n| format!("entities.sign{n}.prefab = 'sign'")).collect::<Vec<_>>().join("\n");
        let many = layer("big", "scenes/many.toml", &many);
        let stock = Scenes::from_texts([("values.toml", "label = 'a'")]);
        for changes in [
            vec![values.clone(), direct.clone()],
            vec![values.clone(), prefab.clone(), placed.clone()],
            vec![values.clone(), prefab.clone(), many],
        ] {
            let scenes = stock.layered_bounded(changes, &mut (96 << 10))?;
            let faults = scenes.check(&types);
            assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        }
        let scenes = stock.layered_bounded([values.clone(), direct.clone()], &mut (256 << 10))?;
        for _ in 0..3 {
            let faults = scenes.check(&types);
            assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        }
        let both = stock.layered_bounded([values, direct, prefab, placed], &mut (256 << 10))?;
        let faults = both.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn a_drawing_must_fit_before_computing_the_positions() -> Result<()> {
        // Even below the pattern limit, the copies must fit the remaining allowance.
        let drawing = format!("entities.paper.at = {{ letter = 'p', rows = '{}' }}", "p".repeat(10_000));
        let faults = |left: usize| -> Result<_> {
            let set = stock().layered_bounded([layer("a", "scenes/other.toml", &drawing)], &mut { left })?;
            budget::STEPS.set(0);
            Ok((set.check(world().types()), budget::STEPS.get()))
        };
        let (refused, steps) = faults(32 << 10)?;
        assert!(refused.iter().any(|fault| fault.cause.contains("budget")), "{refused:?}");
        assert!(steps < 100, "{steps}");
        let (fine, steps) = faults(64 << 20)?;
        assert!(fine.iter().all(crate::is_warning), "{fine:?}");
        assert!(steps > 10_000, "{steps}");
        Ok(())
    }

    #[test]
    fn placed_names_count_on_the_piece_and_in_the_index() -> Result<()> {
        let drawing = format!("entities.{}.at = {{ ring = 100, radius = 2 }}", "p".repeat(1024));
        let set = stock().layered_bounded([layer("a", "scenes/other.toml", &drawing)], &mut (160 << 10))?;
        let faults = set.check(world().types());
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn names_for_provenance_fit_alongside_the_template_and_index() -> Result<()> {
        let long = "p".repeat(1024);
        let added = layer("a", "scenes/extra.toml", &format!("entities.{long}.at = {{ ring = 100, radius = 2 }}"));
        let small = stock().layered_bounded([added.clone()], &mut (256 << 10))?;
        let types = world().types().clone();
        let faults = small.check(&types);
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        small.additions(&types, |path, _, _| assert_ne!(path, "scenes/extra.toml"));
        let ample = stock().layered_bounded([added], &mut (512 << 10))?;
        assert!(ample.check(&types).iter().all(crate::is_warning));
        let template = ample.template_in(&types, "scenes/extra.toml", &[]).unwrap();
        let pieces = template.pieces.iter().map(|piece| piece.name.len()).sum::<usize>();
        let index = template.by_name.keys().map(String::len).sum::<usize>();
        let mut provenance = 0;
        ample.additions(&types, |_, _, names| provenance += names.iter().map(String::len).sum::<usize>());
        assert_eq!((pieces, index, provenance), (102_692, 102_692, 102_692));
        Ok(())
    }

    #[test]
    fn editing_an_untouched_scene_does_not_make_its_entities_belong_to_a_layer() -> Result<()> {
        let path = "scenes/main.toml";
        let tip = || layer("a", "prefabs/tip.toml", "ink.amount = 3");
        let game = |text| Scenes::from_texts([(path, text)]);
        let text = "entities.pen.ink.amount = 4";
        let (cold, hot) = (game(text).layered([tip()])?, game("").layered([tip()])?);
        let (mut next, edits) = hot.towards(&cold);
        next.reload(&mut world(), &edits).unwrap();
        let snapshot = |scenes: &Scenes| -> Result<_> {
            let mut world = world();
            scenes.load(&mut world, "main")?;
            scenes.additions(world.types(), |file, _, names| assert_ne!(file, path, "{names:?}"));
            assert!(world.source_stamp(world.find("pen").unwrap()).is_none());
            let mut hash = StateHash::new();
            world.hash_state(&mut hash);
            Ok((hash.finish(), agentengine_reflect::save(&world)))
        };
        assert_eq!(snapshot(&next)?, snapshot(&cold)?);
        let brush = layer("b", "scenes/main.add.toml", "entities.brush.ink.amount = 5");
        let mut current = world();
        game(text).layered([tip(), brush])?.load(&mut current, "main")?;
        assert!(current.source_stamp(current.find("pen").unwrap()).is_none());
        assert!(current.source_stamp(current.find("brush").unwrap()).is_some());
        Ok(())
    }

    #[test]
    fn editing_stock_values_only_attributes_parts_supplied_by_the_layer() -> Result<()> {
        let open = |values| {
            let stock = Scenes::from_texts([
                (VALUES, values),
                ("scenes/main.toml", "entities = '$crew'"),
                ("prefabs/tip.toml", "ink.amount = 4"),
            ]);
            stock.layered([layer("blue", "prefabs/tip.add.toml", "parts.cap = {}")])
        };
        let scenes = open("crew = {}")?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        let (mut next, edits) = scenes.towards(&open("crew.pen.prefab = 'tip'")?);
        next.reload(&mut world, &edits).unwrap();
        assert!(world.source_stamp(world.find("pen").unwrap()).is_none());
        assert!(world.source_stamp(world.find("pen.cap").unwrap()).is_some());
        Ok(())
    }

    #[test]
    fn overrides_refuse_patterns_before_reading_their_positions() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/main.toml", "include = ['first']"),
            ("scenes/first.toml", "entities.paper.ink.amount = 9"),
        ]);
        for pattern in [
            "ring = 20000, radius = 3",
            "ring = 20000",
            "ring = 20001, radius = 3",
            "ring = 20000, radius = 3, letter = 'x'",
            "scatter = 20000, letter = 'x', rows = 'x'",
        ] {
            let patch = layer("a", "scenes/main.add.toml", &format!("entities.paper.at = {{ {pattern} }}"));
            let set = base.layered_bounded([patch], &mut (32 << 10))?;
            let faults = set.check(world().types());
            assert!(faults.iter().any(|fault| fault.cause.contains("only one place")), "{faults:?}");
        }
        Ok(())
    }

    #[test]
    fn warm_map_templates_cannot_bypass_a_new_allowance() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/row/0_0.toml", "entities.pen = {}"),
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\ncells = 'row/*'"),
        ]);
        let many = layer(
            "a",
            "scenes/row/0_0.add.toml",
            "remove = ['pen']\nentities.pen.at = { ring = 100, radius = 2, center = [4, 0, 4] }",
        );
        let types = world().types().clone();
        let mut map = base.map(&types, "field")?;
        let small = base.layered_bounded([many.clone()], &mut (32 << 10))?;
        let (mut before, edits) = base.towards(&small);
        let faults = before.reload_map(&mut map, &edits).unwrap_err();
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(small.check(&types).iter().any(|fault| fault.cause.contains("budget")));
        let wide = base.layered_bounded([many], &mut (192 << 10))?;
        let mut map = wide.map(&types, "field")?;
        let (mut before, edits) = wide.towards(&small);
        assert!(edits.is_empty());
        assert!(before.reload_map(&mut map, &edits).is_err());
        Ok(())
    }

    #[test]
    fn repeated_part_prefixes_count_before_the_parts_are_created() -> Result<()> {
        let mut text = format!("[entities.{}.parts]\n", "p".repeat(1024));
        for i in 0..160 {
            text.push_str(&format!("part{i} = {{}}\n"));
        }
        let check = |mut limit| -> Result<_> {
            let set = stock().layered_bounded([layer("a", "scenes/other.toml", &text)], &mut limit)?;
            Ok(set.check(world().types()))
        };
        let faults = check(96 << 10)?;
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(check(2 << 20)?.iter().all(crate::is_warning));
        Ok(())
    }

    #[test]
    fn repeated_prefab_requirements_are_charged_before_embedding() -> Result<()> {
        let base = Scenes::from_texts([("prefabs/sign.toml", format!("needs = ['{}']", "x".repeat(4096)))]);
        let check = |mut limit| -> Result<_> {
            let many = (0..40).map(|i| layer("a", &format!("scenes/side{i}.toml"), "entities.paper.prefab = 'sign'"));
            let set = base.layered_bounded(many, &mut limit)?;
            Ok(set.check(world().types()))
        };
        let faults = check(128 << 10)?;
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(check(512 << 10)?.iter().all(crate::is_warning));
        Ok(())
    }

    #[test]
    fn wildcard_includes_charge_the_names_of_the_files_they_match() -> Result<()> {
        let base = Scenes::from_texts((0..40).map(|i| (format!("scenes/row/{}{i:02}.toml", "x".repeat(220)), "")));
        let make = |mut limit| {
            let layers = (0..40).map(|i| layer("a", &format!("scenes/side{i}.toml"), "include = 'row/*'"));
            base.layered_bounded(layers, &mut limit)
        };
        let types = world().types().clone();
        let faults = make(320 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let ample = make(4 << 20)?;
        assert!(ample.check(&types).iter().all(crate::is_warning));
        let mut count = 0;
        ample.additions(&types, |_, inputs, _| {
            assert_eq!(inputs.len(), 41);
            count += 1;
        });
        assert_eq!(count, 40);
        Ok(())
    }

    #[test]
    fn the_budget_counts_the_values_of_every_part_a_maker_generates() -> Result<()> {
        use agentengine_world::{Maker, Parts};
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        #[derive(Clone, Reflect, Component)]
        struct Press {
            text: String,
        }
        impl Maker for Press {
            fn make(&self, parts: &mut Parts) {
                for i in 0..8 {
                    parts.add(format!("page{i}"), agentengine_reflect::json!({"label": {"text": self.text}}), "text");
                }
            }
        }
        let text = "x".repeat(4096);
        let book = layer("a", "scenes/main.toml", &format!("entities.book.press.text = '{text}'"));
        let base = Scenes::from_texts([("scenes/main.toml", "")]);
        let make = |mut limit| base.layered_bounded([book.clone()], &mut limit);
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>().add_maker::<Press>();
        let faults = make(16 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let mut world = World::with_types(types);
        make(128 << 10)?.load(&mut world, "main")?;
        for i in 0..8 {
            let page = world.find(&format!("book.page{i}")).unwrap();
            assert_eq!(world.get::<Label>(page).unwrap().text, text);
        }
        Ok(())
    }

    #[test]
    fn a_cached_template_uses_the_registered_component_type_even_under_the_same_name() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        #[component(name = "ink")]
        struct OtherInk {
            amount: String,
        }
        let base = Scenes::from_texts([("scenes/main.toml", "entities.pen.ink.amount = 1")]);
        let set = base.layered([layer("draw", "scenes/main.add.toml", "entities.pen.ink.amount = 7")])?;
        let mut other = Types::new();
        crate::types(&mut other);
        other.add::<OtherInk>();
        let types = world().types().clone();
        let visit = |types| set.visit_components(types, "scenes/main.toml", |_| {});
        visit(&types)?;
        assert!(visit(&other).is_err());
        visit(&types)?;
        assert!(set.check(&other).iter().any(|f| !crate::is_warning(f)));
        visit(&types)?;
        Ok(())
    }

    #[test]
    fn inspecting_an_alternative_maker_cannot_spend_a_later_builds_allowance() -> Result<()> {
        use agentengine_world::{Maker, Parts};
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        #[derive(Clone, Reflect, Component)]
        struct Press {
            enabled: bool,
        }
        impl Maker for Press {
            fn make(&self, parts: &mut Parts) {
                if self.enabled {
                    parts.add("page", agentengine_reflect::json!({"prefab": "large"}), "enabled");
                }
            }
        }
        let base = Scenes::from_texts([
            ("prefabs/large.toml", format!("label.text = '{}'", "x".repeat(8192))),
            ("scenes/b.toml", String::new()),
        ]);
        let files = [
            layer("a", "scenes/a.toml", "entities.paper.press.enabled = true"),
            layer("a", "scenes/b.toml", "entities.book.prefab = 'large'"),
        ];
        let make = || base.layered_bounded(files.clone(), &mut (16 << 10));
        let mut plain = Types::new();
        plain.add::<Label>().add::<Press>();
        let mut maker = Types::new();
        maker.add::<Label>().add_maker::<Press>();
        let cold = make()?;
        assert!(cold.check(&plain).iter().all(crate::is_warning));
        let seen = make()?;
        seen.clone().additions(&maker, |_, _, _| {});
        assert!(seen.clone().check(&maker).iter().any(|f| f.cause.contains("budget")));
        let faults = seen.check(&plain);
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        // The cache the clone inherits is still part of its own allowance,
        // even if it never builds the first scene again.
        let warm = make()?;
        warm.visit_components(&plain, "scenes/b.toml", |_| {})?;
        warm.visit_components(&plain, "scenes/a.toml", |_| {})?;
        let fault = warm.clone().visit_components(&maker, "scenes/a.toml", |_| {}).unwrap_err();
        assert!(fault.cause.contains("budget"), "{fault}");
        assert!(warm.check(&plain).iter().all(crate::is_warning));
        let ample = base.layered_bounded(files.clone(), &mut (128 << 10))?;
        let labels = |set: &Scenes, types: &Types| -> Result<_> {
            let mut labels = Vec::new();
            set.visit_components(types, "scenes/a.toml", |part| {
                if part.name() == "label" {
                    labels.push(part.item().to_value()["text"].clone());
                }
            })?;
            Ok(labels)
        };
        assert!(labels(&ample, &plain)?.is_empty());
        let copy = ample.clone();
        assert_eq!(labels(&copy, &maker)?, [Value::String("x".repeat(8192))]);
        assert!(labels(&copy, &plain)?.is_empty());
        assert!(labels(&ample, &plain)?.is_empty());
        // The ordinary acceptance check must still enforce the aggregate allowance.
        assert!(make()?.check(&maker).iter().any(|f| f.cause.contains("budget")));
        Ok(())
    }

    #[test]
    fn includes_and_whole_list_overrides_spend_the_budget_before_materializing() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>();
        let base = Scenes::from_texts([(
            "scenes/base.toml",
            "[entities.sign]\nlabel.text = 'short'\nat = { ring = 40, radius = 1 }",
        )]);
        let values = layer("big", "values.toml", &format!("label = '{}'", "x".repeat(4096)));
        let all = layer("big", "scenes/main.toml", "include = ['base']\nentities.sign.label.text = '$label'");
        let scenes = base.layered_bounded([values, all], &mut (128 << 10))?;
        let faults = scenes.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");

        let base =
            Scenes::from_texts([("scenes/base.toml", format!("entities.sign.label.text = '{}'", "x".repeat(4096)))]);
        let many = (0..40).map(|n| layer("big", &format!("scenes/side{n}.toml"), "include = ['base']"));
        let scenes = base.layered_bounded(many, &mut (128 << 10))?;
        let faults = scenes.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn resolved_entity_names_do_not_fit_just_because_their_handles_fit() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Hunts(Entity);
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Hunts>();
        let text = format!(
            "values.target = '{}'\nneeds = ['$target']\n[entities.hunter]\nhunts = '$target'\nat = {{ ring = 40, radius = 1 }}",
            "x".repeat(4096)
        );
        let make = |mut limit| stock().layered_bounded([layer("hunt", "scenes/chase.toml", &text)], &mut limit);
        types.add::<Ink>();
        let faults = make(96 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let faults = make(512 << 10)?.check(&types);
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        Ok(())
    }

    #[test]
    fn prefab_depth_is_the_same_before_and_after_visiting_descendants() -> Result<()> {
        let make = || {
            let files = (0..=64).map(|i| {
                let text = if i < 64 { format!("extends = 'p{:02}'", i + 1) } else { "ink.amount = 1".into() };
                layer("chain", &format!("prefabs/p{i:02}.toml"), &text)
            });
            stock().layered(files)
        };
        let world = world();
        for warm in [false, true] {
            let scenes = make()?;
            let visit = |name: &str| scenes.visit_components(world.types(), &format!("prefabs/{name}.toml"), |_| {});
            if warm {
                visit("p01")?;
            }
            let fault = visit("p00").unwrap_err();
            assert!(fault.cause.contains("64 nested prefabs"), "{fault:?}");
            visit("p01")?;
        }
        Ok(())
    }

    #[test]
    fn an_aggregate_budget_bounds_shared_and_local_copies_before_they_expand() -> Result<()> {
        let large = format!("{{ amount = 1, words = '{}' }}", "x".repeat(4096));
        let fields = (0..12).map(|i| format!("entities.pen{i}.ink = '$big'")).collect::<Vec<_>>().join("\n");
        let original = Scenes::from_texts([("scenes/main.toml", fields.clone()), ("values.toml", "big = 4".into())]);
        let shared = layer("blue", "values.toml", &format!("big = {large}"));
        let mut left = 24 << 10;
        let fault = original.layered_bounded([shared.clone()], &mut left).err().unwrap();
        assert!(fault.cause.contains("budget"));
        assert_eq!(fault.file, "scenes/main.toml");
        let file = format!("values.big = {large}\n{fields}");
        let local = layer("blue", "scenes/new.toml", &file);
        let fault = original.layered_bounded([local.clone()], &mut (24 << 10)).err().unwrap();
        assert!(fault.cause.contains("budget"));
        let mut left = 128 << 10;
        original.layered_bounded([local.clone()], &mut left)?;
        assert!(left < (128 - 12 * 4) << 10);
        // Two individually affordable scenes must also fit together.
        let next = layer("blue", "scenes/next.toml", &file);
        let mut almost = 2 * ((128 << 10) - left) - 1;
        assert!(original.layered_bounded([local, next], &mut almost).is_err());
        let mut document = Overlay::new("tune.toml", Some("price = 1".into()));
        assert!(document.put_bounded("one", "tune.add.toml", "price = 2", &mut 12).is_err());
        assert_eq!(document.finish(&mut 0)?.text.as_deref(), Some("price = 1"));
        Ok(())
    }

    #[test]
    fn removing_an_inherited_part_also_clears_its_local_table_entry() -> Result<()> {
        let base = Scenes::from_texts([
            ("prefabs/tip.toml", "parts.cap.ink = { amount = 1, strength = 7 }"),
            ("scenes/main.toml", "[entities.pen]\nprefab = 'tip'\nparts.cap.ink.amount = 2"),
        ]);
        let erase = layer("erase", "scenes/main.add.toml", "entities.pen.remove = 'parts.cap'");
        let draw = layer("draw", "scenes/main.add.toml", "entities.pen.parts.cap.ink.amount = 4");
        for edits in [vec![erase.clone()], vec![draw.clone(), erase.clone()]] {
            let mut current = world();
            base.layered(edits)?.load(&mut current, "main")?;
            assert!(current.find("pen.cap").is_none());
        }
        let mut current = world();
        base.layered([erase, draw])?.load(&mut current, "main")?;
        let ink = current.get::<Ink>(current.find("pen.cap").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (4, 0));
        Ok(())
    }

    #[test]
    fn an_empty_table_forgets_earlier_writers_only_in_a_replacement() -> Result<()> {
        for (middle, conflicts) in [("data.add.toml", true), ("data.toml", false)] {
            let mut doc = Overlay::new("data.toml", Some(String::new()));
            let left = &mut (1 << 20);
            doc.put_bounded("red", "data.add.toml", "ink.amount = 1", left)?;
            doc.put_bounded("empty", middle, "ink = {}", left)?;
            doc.put_bounded("gold", "data.add.toml", "ink.amount = 2", left)?;
            let hints = doc.finish(left)?.hints;
            let both = hints.iter().any(|hint| hint.cause.contains("red") && hint.cause.contains("gold"));
            assert_eq!(both, conflicts, "{middle}: {hints:?}");
        }
        Ok(())
    }

    #[test]
    fn tables_remove_nested_keys_and_lists_replace_whole() -> Result<()> {
        let mut doc = Overlay::new("data.json", Some(r#"{"a":{"b":1,"c":[1,2],"d":5}}"#.into()));
        let left = &mut (1 << 20);
        doc.put_bounded("change", "data.add.json", r#"{"remove":["a.b"],"a":{"c":[9]}}"#, left)?;
        assert_eq!(doc.finish(left)?.text.unwrap(), r#"{"a":{"c":[9],"d":5}}"#);
        let mut doc = Overlay::new("data.toml", Some("a.b=1".into()));
        assert!(doc.put_bounded("change", "data.add.toml", "remove=['a.typo']", left).is_err());
        assert!(stock().layered([layer("new", "scenes/missing.add.toml", "")]).is_err());
        Ok(())
    }

    #[test]
    fn a_part_of_a_constant_is_a_fault_that_says_what_to_write() -> Result<()> {
        let base = Scenes::from_texts([
            (
                VALUES,
                "paint = { amount = 1, strength = 7 }\ndrawing.ink = '$$'\ncaps.cap.ink.amount = 2\nart.ink.amount = 2",
            ),
            ("prefabs/tip.toml", "parts.cap.ink = { amount = 4, strength = 3 }"),
            (
                "scenes/main.toml",
                "entities.pen.ink = '$paint'\nentities.brush.ink = '$paint'\nentities.art = '$art'\n\
                 [entities.box]\nprefab = 'tip'\nparts = '$caps'",
            ),
            ("scenes/all.toml", "entities = '$caps'"),
        ]);
        let patch = |text: &str| base.layered([layer("draw", "scenes/main.add.toml", text)]);
        for (text, path, fix) in [
            ("entities.pen.ink.amount = 12", "entities/pen/ink", "add `remove = [\"ink\"]` beside it"),
            ("entities.art.ink.amount = 12", "entities/art", "add `remove = [\"art\"]` at the top of the file"),
            ("entities.box.parts.cap.ink.amount = 5", "entities/box/parts", "change `caps` where it is defined"),
            ("entities.box.remove = 'parts.cap'", "entities/box/parts", "change `caps` where it is defined"),
        ] {
            let fault = patch(text).err().unwrap();
            assert!(fault.cause.contains(&format!("`{path}` is the value `$")), "{fault}");
            assert!(fault.fix.contains(fix) && fault.file == "mods/draw/scenes/main.add.toml", "{fault}");
        }
        assert!(base.layered([layer("draw", "scenes/all.add.toml", "entities.cap.ink.amount = 1")]).is_err());
        let scenes = patch("[entities.pen]\nremove = ['ink']\nink.amount = 12")?;
        let mut live = world();
        scenes.load(&mut live, "main")?;
        for (name, expected) in [("pen", (12, 0)), ("brush", (1, 7))] {
            let ink = live.get::<Ink>(live.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), expected);
        }
        Ok(())
    }

    #[test]
    fn a_field_under_both_of_its_names_is_a_fault_of_the_layer() -> Result<()> {
        const FOV: Also =
            Also { key: "fov", doc: "", min: 1., max: 179., read: |fov| fov / 2., show: |lens| lens * 2. };
        #[derive(Clone, Reflect, Component)]
        struct View {
            #[reflect(also = FOV)]
            lens: f32,
        }
        let mut types = Types::new();
        types.add::<View>();
        let base = Scenes::from_texts([("scenes/main.toml", "entities.eye.view.lens = 30")]);
        for text in ["entities.eye.view.fov = 60", "entities.eye.view = { fov = 60 }"] {
            let faults = base.layered([layer("wide", "scenes/main.add.toml", text)])?.check(&types);
            let told = faults.iter().find(|f| f.cause.contains("fov") && f.to_string().contains("lens"));
            assert_eq!(told.unwrap().file, "mods/wide/scenes/main.add.toml", "{faults:?}");
        }
        Ok(())
    }

    #[test]
    fn types_are_compared_once_for_each_registration() -> Result<()> {
        let set = stock().layered([layer("a", "prefabs/tip.add.toml", "ink.amount = 5")])?;
        let mut live = world();
        set.spawn(&mut live, "tip", "", ())?;
        budget::STEPS.set(0);
        let mut other = World::with_types(live.types().clone());
        for _ in 0..50 {
            set.spawn(&mut live, "tip", "", ())?;
            set.spawn(&mut other, "tip", "", ())?;
        }
        assert_eq!(budget::STEPS.get(), 0);
        #[derive(Clone, Reflect, Component)]
        struct Late;
        let mut more = live.types().clone();
        more.add::<Late>();
        let mut late = World::with_types(more);
        for _ in 0..50 {
            set.spawn(&mut late, "tip", "", ())?;
        }
        assert!((1..20).contains(&budget::STEPS.get()), "{}", budget::STEPS.get());
        // Worlds with other types take turns without making anything anew.
        let template = |live: &World| set.template(live.types(), "prefabs/tip.toml");
        let first = template(&live)?;
        for _ in 0..3 {
            assert!(Arc::ptr_eq(&first, &template(&late)?) && Arc::ptr_eq(&first, &template(&live)?));
        }
        Ok(())
    }

    #[test]
    fn twice_as_many_removals_are_about_twice_the_work() -> Result<()> {
        let steps = |count: usize, included: bool| -> Result<usize> {
            let names = |form: &str| (0..count).map(|n| form.replace('#', &n.to_string())).collect::<String>();
            let make = if included { names("entities.e# = {}\n") } else { String::new() };
            let base =
                Scenes::from_texts([("scenes/first.toml", make), ("scenes/main.toml", "include = 'first'".into())]);
            let add = if included { String::new() } else { names("entities.e# = {}\n") };
            let remove = format!("remove = [{}]", names("'e#',"));
            let layers = [layer("a", "scenes/main.add.toml", &add), layer("b", "scenes/main.add.toml", &remove)];
            budget::STEPS.set(0);
            let set = base.layered(layers)?;
            let mut live = world();
            set.load(&mut live, "main")?;
            assert_eq!(live.len(), 1);
            Ok(budget::STEPS.get())
        };
        for included in [false, true] {
            let (one, two) = (steps(1000, included)?, steps(2000, included)?);
            assert!(one >= 1000 && two < one * 5 / 2, "{one} and {two}");
        }
        Ok(())
    }

    #[test]
    fn mistakes_of_a_file_name_the_layer_and_its_line() -> Result<()> {
        let first = layer("one", "scenes/main.add.toml", "# a\n# b\nentities.pen.ink.amount = 5");
        for (text, line, cause) in [
            ("\nentities.brush.ink = '$nothing'", 2, "no value `nothing`"),
            ("entities.brush.ink.amount = 123456789012345678901234567890", 1, "too large"),
            ("\n\nvalues.a = '$b'", 3, "cannot refer"),
        ] {
            let set = stock().layered([first.clone(), layer("two", "scenes/main.add.toml", text)])?;
            let faults = set.check(world().types());
            let fault = faults.iter().find(|f| f.cause.contains(cause)).unwrap();
            assert_eq!((fault.file.as_str(), fault.line), ("mods/two/scenes/main.add.toml", line), "{faults:?}");
            assert_eq!(fault.cause.matches("(column").count(), 1);
            let fault = set.load(&mut world(), "main").err().unwrap();
            assert_eq!((fault.file.as_str(), fault.line), ("mods/two/scenes/main.add.toml", line), "{fault}");
        }
        // To find the line of each costs a look at the whole file, so there is an end.
        let many = |line: fn(usize) -> String| (0..1000).map(line).collect::<String>();
        for (path, text) in [
            ("scenes/main.add.toml", many(|i| format!("entities.e{i}.ink = '$no'\n"))),
            ("scenes/main.add.toml", many(|i| format!("entities.e{i}.nothing = 1\n"))),
            ("scenes/main.add.toml", many(|i| format!("values.v{i} = 1\n"))),
            ("values.add.toml", many(|i| format!("v{i} = 1\n"))),
        ] {
            let set = stock().layered([layer("two", path, &text)])?;
            budget::STEPS.set(0);
            let told = set.check(world().types()).len();
            assert!((64..200).contains(&told), "{told}");
            // One for each entity, and one for each look.
            assert!(budget::STEPS.get() < 1200, "{} looks for {text:.40}", budget::STEPS.get());
        }
        // A mistake of the game stays in its file.
        let base = Scenes::from_texts([("scenes/main.toml", "\n\nentities.pen.ink = '$nothing'")]);
        let set = base.layered([layer("two", "scenes/main.add.toml", "entities.brush = {}")])?;
        let fault = set.load(&mut world(), "main").err().unwrap();
        assert_eq!((fault.file.as_str(), fault.line), ("scenes/main.toml", 3), "{fault}");
        Ok(())
    }

    #[test]
    fn unknown_names_and_circles_are_told_in_the_layer() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Hunts(Entity);
        let mut types = world().types().clone();
        types.add::<Hunts>();
        for (text, cause) in [
            ("\nentities.pen.hunts = 'nobody'", "no entity `nobody`"),
            ("\nentities.pen.parent = 'spare'\nentities.spare.parent = 'pen'", "attached to each other"),
        ] {
            let faults = stock().layered([layer("a", "scenes/main.add.toml", text)])?.check(&types);
            let fault = faults.iter().find(|f| f.cause.contains(cause)).unwrap();
            assert_eq!(fault.file, "mods/a/scenes/main.add.toml", "{faults:?}");
            assert!(fault.line >= 2);
        }
        Ok(())
    }

    #[test]
    fn limits_count_only_what_layers_add() -> Result<()> {
        let crowds = |name: &str| {
            let crowd = |i| format!("entities.{name}{i}.at = {{ grid = [100, 2, 100], step = 2 }}\n");
            (0..6).map(crowd).collect::<String>()
        };
        let mut files = vec![("scenes/many.toml".to_owned(), crowds("own"))];
        for i in 0..80 {
            let text = if i < 79 { format!("extends = 'p{}'", i + 1) } else { "ink.amount = 1".into() };
            files.push((format!("prefabs/p{i}.toml"), text));
            let text = if i < 79 { format!("include = 's{}'", i + 1) } else { "entities.pen.ink.amount = 1".into() };
            files.push((format!("scenes/s{i}.toml"), text));
        }
        files.push(("scenes/deep.toml".into(), "entities.a.prefab = 'p0'".into()));
        let base = Scenes::from_texts(files);
        let count = |set: &Scenes, file: &str| {
            set.template(world().types(), &format!("scenes/{file}.toml")).map(|template| template.pieces.len())
        };
        // Neither a change elsewhere nor one entity more brings a limit for what the game has.
        let add = |file: &str| layer("a", &format!("scenes/{file}.add.toml"), "entities.extra = {}");
        for layers in [vec![add("s79")], vec![add("many"), add("s0"), add("deep")]] {
            let is_far = layers.len() == 1;
            let set = base.layered_bounded(layers, &mut (1 << 20))?;
            assert_eq!(count(&set, "many")?, 120_000 + usize::from(!is_far));
            assert_eq!(count(&set, "s0")?, 2);
            assert_eq!(count(&set, "deep")?, 1 + usize::from(!is_far));
        }
        let set = base.layered([layer("a", "scenes/many.add.toml", &crowds("more"))])?;
        let fault = count(&set, "many").unwrap_err();
        assert!(fault.cause.contains("more than 220000"), "{fault}");
        assert_eq!(fault.file, "mods/a/scenes/many.add.toml");
        // What a new scene includes from the game does not count either.
        let mine = |more: &str| layer("a", "scenes/mine.toml", &format!("include = ['many', 'deep']\n{more}"));
        let set = base.layered_bounded([mine("entities.extra = {}")], &mut (1 << 20))?;
        assert_eq!(count(&set, "mine")?, 120_002);
        let fault = count(&base.layered([mine(&crowds("more"))])?, "mine").unwrap_err();
        assert!(fault.cause.contains("more than 220001"), "{fault}");
        assert_eq!(fault.file, "mods/a/scenes/mine.toml");
        Ok(())
    }

    #[derive(Clone, Reflect, Component)]
    struct Hunt {
        prey: Option<Entity>,
    }

    #[test]
    fn a_reload_with_a_new_layer_keeps_what_each_name_means() -> Result<()> {
        // The files are read in the order of their names, so the one of the layer comes first.
        let ant = "parts.leg = {}\nhunt.prey = 'leg'";
        for both in ["", "\nparts.tail = {}\nparts.paw = {}"] {
            let beast = |part: &str| {
                format!(
                    "hunt.prey = '{part}'{}",
                    if both.is_empty() { format!("\nparts.{part} = {{}}") } else { both.into() }
                )
            };
            let read = || {
                Scenes::from_texts([
                    ("prefabs/bee.toml", beast("tail")),
                    ("prefabs/cat.toml", beast("paw")),
                    ("scenes/main.toml", "entities.bee.prefab = 'bee'\nentities.cat.prefab = 'cat'".into()),
                ])
            };
            let mut types = world().types().clone();
            types.add::<Hunt>();
            let mut live = World::with_types(types);
            let hot = read();
            hot.load(&mut live, "main")?;
            let mods = [
                layer("a", "prefabs/ant.toml", ant),
                layer("a", "scenes/main.add.toml", "entities.ant.prefab = 'ant'"),
            ];
            // A game checks what it has read before it takes it, and that meets the names in another order.
            let ahead = read().layered(mods)?;
            assert!(ahead.check(live.types()).is_empty());
            let (mut next, edits) = hot.towards(&ahead);
            next.reload(&mut live, &edits).map_err(|faults| faults.into_iter().next().unwrap())?;
            let check = |live: &World| {
                for (who, part) in [("ant", "leg"), ("bee", "tail"), ("cat", "paw")] {
                    let prey = live.get::<Hunt>(live.find(who).unwrap()).unwrap().prey;
                    assert_eq!(prey, live.find(&format!("{who}.{part}")), "{who}");
                }
            };
            check(&live);
            let text = format!("{}\nink.amount = 3", beast("tail"));
            let (mut last, edits) = next.towards(&{
                let edited = read().with([("prefabs/bee.toml".to_owned(), Some(Ok(text)))]);
                edited.layered([
                    layer("a", "prefabs/ant.toml", ant),
                    layer("a", "scenes/main.add.toml", "entities.ant.prefab = 'ant'"),
                ])?
            });
            last.reload(&mut live, &edits).map_err(|faults| faults.into_iter().next().unwrap())?;
            check(&live);
            assert_eq!(live.get::<Ink>(live.find("bee").unwrap()).unwrap().amount, 3);
        }
        Ok(())
    }

    #[test]
    fn what_the_game_hangs_on_an_entity_of_a_layer_goes_with_it() -> Result<()> {
        let add = |text| stock().layered([layer("a", "scenes/main.add.toml", text)]);
        let hot = add("entities.hook = {}")?;
        let mut live = world();
        hot.load(&mut live, "main")?;
        let coat = live.spawn("coat");
        live.attach(coat, live.find("hook"))?;
        let (mut next, edits) = hot.towards(&add("entities.shelf = {}")?);
        next.reload(&mut live, &edits).unwrap();
        assert!(live.find("hook").is_none() && !live.contains(coat));
        assert!(live.find("shelf").is_some() && live.find("pen").is_some());
        Ok(())
    }

    #[test]
    fn numbers_and_dates_outside_of_a_change_stay_as_they_are() -> Result<()> {
        let text = "when = 1979-05-27T07:32:00Z\nfar = inf\nnear = [-inf, 07:32:00]\nname = \"\\u0000inf\"\n";
        let mut doc = Overlay::new("tune.toml", Some(text.into()));
        let left = &mut (1 << 20);
        doc.put_bounded("a", "tune.add.toml", "rate = 2\nlow = -inf", left)?;
        let text = doc.finish(left)?.text.unwrap();
        for line in ["when = 1979-05-27T07:32:00Z", "far = inf", "near = [-inf, 07:32:00]", "rate = 2", "low = -inf"] {
            assert!(text.lines().any(|known| known == line), "{text}");
        }
        assert!(text.contains("\\u0000inf"), "{text}");
        Ok(())
    }

    #[test]
    fn the_order_of_the_game_stays_and_what_layers_add_comes_after_it() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "k.ink.amount = 1"),
            ("scenes/main.toml", "[entities]\nz = {}\nb = '$k'\n[entities.a]\nink.amount = 1\n[entities.q]"),
        ]);
        let set = base.layered([
            layer("one", "scenes/main.add.toml", "entities.c = {}\nentities.q.ink.amount = 4"),
            layer("two", "scenes/main.add.toml", "entities.b = '$k'"),
        ])?;
        let (mut plain, mut live) = (world(), world());
        base.load(&mut plain, "main")?;
        set.load(&mut live, "main")?;
        for name in ["z", "b", "a", "q"] {
            assert_eq!(plain.find(name), live.find(name), "{name}");
        }
        assert_eq!(live.find("c").unwrap().index(), live.len() - 1);
        Ok(())
    }

    #[test]
    fn a_removal_of_what_another_layer_writes_names_both() -> Result<()> {
        let red = layer("red", "scenes/main.add.toml", "entities.pen.ink.amount = 7");
        for remove in ["remove = ['pen']", "entities.pen.remove = ['ink']"] {
            let gold = layer("gold", "scenes/main.add.toml", remove);
            for (edits, last) in [([red.clone(), gold.clone()], "gold"), ([gold.clone(), red.clone()], "red")] {
                let faults = stock().layered(edits)?.check(world().types());
                let hint = faults.iter().find(|f| f.cause.contains("`red`") && f.cause.contains("`gold`"));
                let hint = hint.unwrap_or_else(|| panic!("{remove}, {last} last: {faults:?}"));
                assert!(crate::is_warning(hint) && hint.file.contains(last), "{hint}");
            }
        }
        // The game has written it, so nobody else has to know.
        let alone = stock().layered([layer("gold", "scenes/main.add.toml", "remove = ['pen']")])?;
        assert!(alone.check(world().types()).iter().all(|f| !f.cause.contains("gold")));
        Ok(())
    }

    #[test]
    fn what_no_layer_touches_is_built_once() -> Result<()> {
        let base = Scenes::from_texts([
            ("prefabs/tip.toml", "ink.amount = 4"),
            ("prefabs/other.toml", "ink.amount = 4"),
            ("scenes/main.toml", "entities.pen.prefab = 'tip'"),
            ("scenes/other.toml", "entities.pen.prefab = 'other'"),
            ("scenes/star.toml", "include = 'row/*'"),
        ]);
        let types = world().types().clone();
        let set = base.layered([
            layer("a", "prefabs/tip.add.toml", "ink.amount = 5"),
            layer("a", "scenes/row/1.toml", "entities.new = {}"),
        ])?;
        for advise in [false, true] {
            if advise {
                set.check(&types);
            }
            for (file, is_shared) in [("main", false), ("other", true), ("star", false)] {
                let path = format!("scenes/{file}.toml");
                let own = set.stock(&types).unwrap().template(&types, &path)?;
                assert_eq!(Arc::ptr_eq(&own, &set.template(&types, &path)?), is_shared, "{file}");
            }
        }
        Ok(())
    }

    #[test]
    fn edits_of_layered_scenes_come_from_towards_and_only_for_one_attempt() -> Result<()> {
        let make = |amount: &str| {
            stock().layered([layer("a", "scenes/main.add.toml", &format!("entities.pen.ink.amount = {amount}"))])
        };
        let mut set = make("5")?;
        let mut live = world();
        set.load(&mut live, "main")?;
        let direct = Edits::new().write("scenes/main.toml", "entities.pen.ink.amount = 6");
        assert!(set.reload(&mut live, &direct).unwrap_err()[0].fix.contains("towards"));
        assert!(set.layered([]).is_err());
        let (mut next, bad) = set.towards(&make("'wrong'")?);
        assert!(next.reload(&mut live, &bad).unwrap_err()[0].cause.contains("ink/amount"));
        // What was refused cannot come in with a later edit.
        assert!(next.reload(&mut live, &direct).unwrap_err()[0].fix.contains("towards"));
        assert_eq!(next.where_from(&live, "pen/ink/amount")?.lines[0].2, "entities.pen.ink.amount = 5");
        Ok(())
    }

    #[test]
    fn the_brackets_of_a_text_are_counted_before_it_is_read() {
        let mut doc = Overlay::new("tune.toml", Some("a = 1".into()));
        let text = format!("a = [{}]", "1,".repeat(1000));
        budget::STEPS.set(0);
        assert!(doc.put_bounded("a", "tune.add.toml", &text, &mut (16 << 10)).is_err());
        assert_eq!(budget::STEPS.get(), 0);
        assert!(doc.put_bounded("a", "tune.add.toml", &text, &mut (1 << 20)).is_ok());
        assert!(budget::STEPS.get() > 0);
    }

    #[test]
    fn a_look_at_nested_includes_ends_where_the_builder_does() -> Result<()> {
        let files = (0..100).map(|i| layer("a", &format!("scenes/s{i}.toml"), &format!("include = 's{}'", i + 1)));
        let set = stock().layered(files)?;
        assert_eq!(crate::layers::scene_files(&set, "scenes/s0.toml").len(), crate::layers::DEEPEST);
        let faults = set.check(world().types());
        assert!(faults.iter().any(|f| f.cause.contains("64 nested scene includes")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn two_uses_in_each_prefab_do_not_double_the_work_with_every_level() -> Result<()> {
        let files = (0..100).map(|i| {
            layer(
                "a",
                &format!("prefabs/p{i}.toml"),
                &format!("parts.a.prefab = 'p{0}'\nparts.b.prefab = 'p{0}'", i + 1),
            )
        });
        let set = stock().layered(files)?;
        let visit = |name| set.visit_components(world().types(), name, |_| {});
        assert!(visit("prefabs/p0.toml").unwrap_err().to_string().contains("64 nested prefabs"));
        Ok(())
    }
}
