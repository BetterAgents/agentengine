//! What short names stand for.
use crate::manifest::{Kind, Manifest};
use std::collections::HashMap;

/// All names of an asset, first its whole path.
pub fn names_of(path: &str) -> impl Iterator<Item = &str> {
    let dot = path.rfind('.').filter(|dot| !path[*dot..].contains('/'));
    let wholes = [Some(path), dot.map(|dot| &path[..dot])].into_iter().flatten();
    wholes.flat_map(|whole| {
        let starts = whole.match_indices('/').map(|(slash, _)| slash + 1);
        [0].into_iter().chain(starts).map(|start| &whole[start..]).filter(|name| !name.is_empty())
    })
}

/// The assets of one kind by every name that they have. `fox`, `fox.glb`, `animals/fox` and `animals/fox.glb` stand for
/// `models/animals/fox.glb`.
pub(crate) struct Names {
    paths: Vec<String>,
    /// Where they are in `paths`, in the same order.
    known: HashMap<String, Vec<u32>>,
}

impl Names {
    pub fn new(manifest: &Manifest, kind: Kind) -> Self {
        let paths = manifest.assets.iter().filter(|(_, entry)| entry.kind == kind).map(|(path, _)| path.clone());
        let mut names = Self { paths: paths.collect(), known: HashMap::new() };
        for (at, path) in names.paths.iter().enumerate() {
            for name in names_of(path) {
                names.known.entry(name.to_owned()).or_default().push(at as u32);
            }
        }
        names
    }

    /// A whole path counts more than the end of another one.
    pub fn find(&self, name: &str) -> Vec<String> {
        let found: Vec<&String> =
            self.known.get(name).into_iter().flatten().map(|at| &self.paths[*at as usize]).collect();
        if found.iter().any(|path| *path == name) {
            return vec![name.to_owned()];
        }
        found.into_iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Entry;
    use std::collections::BTreeSet;

    /// The same by looking at every path.
    fn slowly(all: &[&str], name: &str) -> Vec<String> {
        let ends = |path: &str| path.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with('/'));
        let is_named = |path: &str| {
            let dot = path.rfind('.').filter(|dot| !path[*dot..].contains('/'));
            !name.is_empty() && (ends(path) || dot.is_some_and(|dot| ends(&path[..dot])))
        };
        if all.contains(&name) {
            return vec![name.to_owned()];
        }
        all.iter().filter(|path| is_named(path)).map(|path| (*path).to_owned()).collect()
    }

    #[test]
    fn each_part_of_a_path_finds_what_a_look_at_all_paths_finds() {
        let mut models = [
            "fox.glb",
            "animals/fox.glb",
            "animals/fox.gltf",
            "animals/red fox.glb",
            "old.animals/fox",
            "old.animals/fox.v2.glb",
            "fox/fox/fox.glb",
            "fox/.hidden",
            "fox/",
            "a//b.glb",
            "wolf.glb#coat",
            "wölfe/wolf.glb",
        ];
        models.sort_unstable();
        let entry = |kind| Entry { kind, blob: String::new(), bytes: 0, uses: Vec::new(), shaders: Vec::new() };
        let mut manifest = Manifest::default();
        manifest.assets.extend(models.map(|path| (path.to_owned(), entry(Kind::Model))));
        manifest.assets.insert("sounds/fox.wav".into(), entry(Kind::Sound));
        let names = Names::new(&manifest, Kind::Model);
        // Every piece of every path, and so all that can be a name.
        let mut asked = BTreeSet::from(["", "/", ".", "wav", "sounds/fox", "sounds/fox.wav"]);
        for path in models {
            let ends: Vec<usize> = path.char_indices().map(|(at, _)| at).chain([path.len()]).collect();
            asked.extend(ends.iter().flat_map(|from| ends.iter().filter_map(move |to| path.get(*from..*to))));
        }
        for name in asked {
            assert_eq!(names.find(name), slowly(&models, name), "{name}");
        }
        assert_eq!(names.find("fox").len(), 5, "{:?}", names.find("fox"));
        assert_eq!(names.find("fox.glb"), ["fox.glb"]);
    }
}
