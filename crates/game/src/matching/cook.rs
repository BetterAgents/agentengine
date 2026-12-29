//! A motion table can name the clips of a model in the library and BVH sources beside the table.
use crate::library::{Library, Origin};
use agentengine_animation::{
    Motions,
    matching::cook::{Input, make},
};
use agentengine_assets::{Assets, Model, Report, Root, cook};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, closest, json};
use std::cell::OnceCell;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path};

/// Prepare one named table below `assets/motions`, or every table with `"*"`.
/// Uses the same inputs and produces the same report as `agentengine motions`.
pub fn cook_motions(folder: &Path, requested: &str) -> Result<Value> {
    let library = Library::new(folder.to_owned());
    let mut tables = library.texts("motions")?;
    tables.retain(|(_, path, _)| !Path::new(path).ends_with("assets.toml"));
    let models = Models::default();
    let mut sets = Vec::new();
    let assets = folder.join("assets");
    for (name, path, text) in &tables {
        if requested != "*" && name != requested {
            continue;
        }
        let file = assets.join(path);
        let beside = file.parent().unwrap_or(&assets);
        let mut budget = 512 * 1024 * 1024;
        let (bytes, report) =
            make(path, text, |pattern| sources(&library, &models, &assets, beside, pattern, &mut budget))?;
        let output = file.with_extension("motion");
        // Decode before replacing the last good set. The game will see the same bytes in the pack.
        Motions::read(&format!("motions/{name}.motion"), &bytes)?;
        publish(&output, &bytes)?;
        sets.push(
            json!({"name": name, "file": format!("motions/{name}.motion"), "bytes": bytes.len(), "report": report}),
        );
    }
    if sets.is_empty() {
        let advice = closest(requested, tables.iter().map(|(name, ..)| name.as_str()));
        let fix = if advice.is_empty() {
            "write assets/motions/walks.toml with from = [\"mannequin#walk\"]".to_owned()
        } else {
            advice
        };
        let cause = if requested == "*" {
            "no motion tables in assets/motions".to_owned()
        } else {
            format!("there is no motion table `{requested}`")
        };
        return Err(Fault::new(cause).fix(fix));
    }
    Ok(json!({"sets": sets}))
}

// A new set must come from a successful scan. Live editing can fall back to the
// previous manifest after a failed scan, and its watcher could switch revisions mid-set.
#[derive(Default)]
struct Models(OnceCell<Result<(Library, Report)>>);

impl Models {
    fn open(&self, assets: &Path) -> Result<&(Library, Report)> {
        self.0
            .get_or_init(|| {
                let folder = assets.parent().unwrap_or(Path::new("."));
                let out = folder.join(".x/assets");
                let report = cook(&[Root::new("", assets)], &out).map_err(|mut fault| {
                    if fault.fix.is_empty() {
                        fault = fault.fix("check the source paths and read access under assets, then cook again");
                    }
                    fault
                })?;
                let library = Library::from_origin(folder.to_owned(), Origin::Cooked(Some(Assets::open(&out)?)));
                Ok((library, report))
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

// A failed model can be absent from a fresh manifest, or present there
// with its last good keys. Either way it still owns its name. As in the
// library a whole path wins over a short name.
fn failed_model<'a>(report: &'a Report, file: &str, resolved: Option<&str>) -> Option<(&'a String, &'a Fault)> {
    if let Some(failed) = report.failed.get_key_value(file) {
        return Some(failed);
    }
    if resolved == Some(file) {
        return None;
    }
    report.failed.iter().find(|(path, _)| {
        let stem = path.strip_suffix(".glb").or_else(|| path.strip_suffix(".gltf"));
        stem.is_some_and(|stem| Path::new(path).ends_with(file) || Path::new(stem).ends_with(file))
    })
}

fn sources(
    library: &Library,
    models: &Models,
    assets: &Path,
    beside: &Path,
    pattern: &str,
    budget: &mut u64,
) -> Result<Vec<Input>> {
    if let Some((file, clip)) = pattern.rsplit_once('#') {
        if clip.is_empty() || file.is_empty() {
            return Err(
                Fault::new(format!("incomplete movement `{pattern}`")).fix("name a clip, such as `mannequin#run`")
            );
        }
        let (name, model, blob) = if file == "mannequin" {
            let model = library.model(file).ok_or_else(|| {
                Fault::new("the built-in mannequin is missing").fix("choose a clip from a model in assets")
            })?;
            ("mannequin".to_owned(), model, String::new())
        } else {
            let (library, report) = models.open(assets)?;
            let found = library.find::<Model>(file);
            let resolved = found.as_ref().ok().map(|(name, _)| name.as_str());
            if let Some((name, fault)) = failed_model(report, file, resolved) {
                let mut fault = fault.clone();
                if fault.fix.is_empty() {
                    fault = fault.fix(format!("check read access to the files of {name} and cook again"));
                }
                return Err(fault);
            }
            if let Some(fault) = report.faults.iter().find(|fault| Path::new(&fault.file).ends_with("assets.toml")) {
                return Err(fault.clone());
            }
            let (name, model) = found?;
            let blob = library.assets().and_then(|assets| assets.blob(&name)).ok_or_else(|| {
                Fault::new(format!("`{name}` changed while cooking")).fix("save the model and cook again")
            })?;
            (name, model, blob)
        };
        return Ok(vec![Input::Model { name, model, clip: clip.into(), blob }]);
    }
    let bad = || {
        Fault::new(format!("invalid source `{pattern}`"))
            .fix("write a .bvh path beside the table, `walks/*.bvh`, or `model.glb#walk`")
    };
    if !pattern.ends_with(".bvh")
        || pattern.contains(['\\', '\0'])
        || pattern.split('/').any(|p| p.starts_with('.') || p.is_empty())
    {
        return Err(bad());
    }
    let path = Path::new(pattern);
    if !path.components().all(|part| matches!(part, Component::Normal(_))) {
        return Err(bad());
    }
    let parent = path.parent().ok_or_else(bad)?;
    let file = path.file_name().and_then(|file| file.to_str()).ok_or_else(bad)?;
    if parent.to_string_lossy().contains('*') || file.matches('*').count() > 1 {
        return Err(bad());
    }
    let read = |e: std::io::Error| Fault::from(e).at(pattern, 0).fix("check the source path and read access");
    let base = beside.canonicalize().map_err(read)?;
    let folder = beside.join(parent).canonicalize().map_err(read)?;
    let relative = folder.strip_prefix(&base).map_err(|_| bad())?;
    let prefix = beside.strip_prefix(assets).map_err(|_| bad())?.join(relative);
    let entries = fs::read_dir(&folder).map_err(read)?;
    let mut paths = Vec::new();
    let mut choices = Vec::new();
    for item in entries {
        let entry = item.map_err(read)?;
        let Some(name) = entry.file_name().into_string().ok() else {
            continue;
        };
        let matches = file.split_once('*').map_or(name == file, |(before, after)| {
            name.strip_prefix(before).is_some_and(|rest| rest.ends_with(after))
        });
        if !name.starts_with('.') && name.ends_with(".bvh") && entry.file_type().map_err(read)?.is_file() {
            if matches {
                paths.push(entry.path());
            }
            choices.push(name);
        }
    }
    if paths.is_empty() {
        choices.sort();
        let hint = closest(file, choices.iter().map(String::as_str));
        return Err(Fault::new(format!("no source matches `{pattern}`")).fix(if hint.is_empty() {
            "name a BVH file relative to the motion table".to_owned()
        } else {
            hint
        }));
    }
    paths.sort();
    let mut inputs = Vec::with_capacity(paths.len());
    for path in paths {
        let name = prefix.join(path.file_name().ok_or_else(bad)?).to_string_lossy().replace('\\', "/");
        let mut text = String::new();
        let bytes = fs::File::open(path)
            .and_then(|file| file.take(*budget + 1).read_to_string(&mut text))
            .map_err(|error| Fault::from(error).at(&name, 0).fix("export the clip as a UTF-8 BVH file"))?;
        *budget = budget.checked_sub(bytes as u64).ok_or_else(|| {
            Fault::new("more than 512 MiB of BVH source in one motion set")
                .at(&name, 0)
                .fix("split it into shorter sets")
        })?;
        inputs.push(Input::Bvh { name, text });
    }
    Ok(inputs)
}

pub(crate) fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = path.with_file_name(format!(".{name}.{}.part", std::process::id()));
    let failed =
        |e: std::io::Error| Fault::from(e).at(path.display().to_string(), 0).fix("check space and write access");
    let mut file = fs::File::create_new(&part).map_err(failed)?;
    let wrote = file.write_all(bytes);
    drop(file);
    wrote
        .and_then(|()| agentengine_core::fault::retry_io(|| fs::rename(&part, path)))
        .inspect_err(|_| drop(fs::remove_file(part)))
        .map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_assets::Motion;

    #[test]
    fn a_failed_export_cannot_supply_old_keys() -> Result<()> {
        let root = tempfile::tempdir()?;
        let assets = root.path().join("assets");
        let models = assets.join("models");
        fs::create_dir_all(&models)?;
        let path = models.join("person.gltf");
        fs::write(&path, r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[]}],"nodes":[]}"#)?;
        let open = || Library::new(root.path().to_owned());
        let read = |files: &Library| sources(files, &Models::default(), &assets, &assets, "person#run", &mut 0);
        assert!(matches!(&read(&open())?[..], [Input::Model { name, .. }] if name == "models/person.gltf"));
        #[cfg(unix)]
        {
            let broken = assets.join("broken");
            std::os::unix::fs::symlink(assets.join("missing"), &broken)?;
            let stale = open();
            assert!(stale.find::<Model>("person").is_ok());
            let fault = read(&stale).err().unwrap();
            assert!(!fault.fix.is_empty());
            assert!(fault.file.ends_with("assets"), "{fault}");
            fs::remove_file(broken)?;
        }
        fs::write(path, "{")?;
        let files = open();
        assert!(files.find::<Model>("person").is_ok());
        let fault = read(&files).err().unwrap();
        assert!(fault.file.ends_with("person.gltf"), "{fault}");
        assert!(!fault.fix.is_empty());
        Ok(())
    }

    #[test]
    fn a_failed_whole_path_cannot_redirect_a_clip_to_an_alias() -> Result<()> {
        let good = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[]}],"nodes":[]}"#;
        for (bad, valid) in [("person.gltf", "old/person.gltf"), ("old/person.gltf", "person.gltf")] {
            let root = tempfile::tempdir()?;
            let assets = root.path().join("assets");
            fs::create_dir_all(assets.join("old"))?;
            fs::write(assets.join(bad), "{")?;
            fs::write(assets.join(valid), good)?;
            let files = Library::new(root.path().to_owned());
            let models = Models::default();
            let read = |name: &str| sources(&files, &models, &assets, &assets, &format!("{name}#walk"), &mut 0);
            for request in [bad, "person"] {
                let fault = read(request).err().unwrap();
                assert!(Path::new(&fault.file).ends_with(bad), "{request} {fault}");
                assert!(!fault.fix.is_empty());
            }
            assert!(matches!(&read(valid)?[..], [Input::Model { name, .. }] if name == valid));
        }
        Ok(())
    }

    #[test]
    fn a_companion_read_failure_belongs_to_the_model_it_held_back() -> Result<()> {
        let root = tempfile::tempdir()?;
        let assets = root.path().join("assets");
        fs::create_dir_all(&assets)?;
        fs::write(assets.join("person.gltf"), r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[]}],"nodes":[]}"#)?;
        let models = Models::default();
        let files = Library::new(root.path().to_owned());
        let prepared = Models::default();
        let (library, _) = prepared.open(&assets)?;
        let mut report = Report::default();
        // Model lookup still succeeds. The fault names a different file, which
        // the artist may have put in another folder or shared between models.
        let fault = Fault::new("permission denied").at("geometry/buffer.bin", 0);
        report.faults.push(fault.clone());
        report.failed.insert("person.gltf".to_string(), fault);
        assert!(models.0.set(Ok((library.clone(), report))).is_ok());
        let fault = sources(&files, &models, &assets, &assets, "person#walk", &mut 0).err().unwrap();
        assert_eq!(fault.file, "geometry/buffer.bin");
        assert!(fault.fix.contains("person.gltf"));
        Ok(())
    }

    #[test]
    fn bvh_sources_are_sorted_bounded_and_beside_the_table() -> Result<()> {
        let root = tempfile::tempdir()?;
        let assets = root.path().join("assets");
        let sets = assets.join("motions");
        fs::create_dir_all(sets.join("walks"))?;
        for file in ["two.bvh", "one.bvh", ".ignore.bvh", "three.toml"] {
            fs::write(sets.join("walks").join(file), "data")?;
        }
        let library = Library::new(root.path().to_owned());
        let read =
            |pattern: &str, budget: &mut u64| sources(&library, &Models::default(), &assets, &sets, pattern, budget);
        let mut budget = 8;
        let list = read("walks/*.bvh", &mut budget)?;
        assert_eq!(budget, 0);
        assert!(matches!(&list[..], [Input::Bvh { name: a, .. }, Input::Bvh { name: b, .. }]
            if a == "motions/walks/one.bvh" && b == "motions/walks/two.bvh"));
        let typo = read("walks/oe.bvh", &mut 8).err().unwrap();
        assert!(typo.fix.contains("one.bvh"));
        assert!(read("walks/*.bvh", &mut 7).is_err());
        for pattern in ["../walk.bvh", "/walk.bvh", "*/step.bvh", "**.bvh", "walks/two.toml", "walks//two.bvh"] {
            assert!(read(pattern, &mut 8).is_err());
        }
        #[cfg(unix)]
        {
            fs::write(assets.join("outside.bvh"), "data")?;
            std::os::unix::fs::symlink(&assets, sets.join("linked"))?;
            assert!(read("linked/*.bvh", &mut 8).is_err());
            std::os::unix::fs::symlink(sets.join("walks"), sets.join("alias"))?;
            assert!(matches!(&read("alias/one.bvh", &mut 8)?[..], [Input::Bvh { name, .. }]
                if name == "motions/walks/one.bvh"));
        }
        Ok(())
    }

    #[test]
    fn a_made_set_reaches_the_library_and_a_bad_edit_keeps_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        let folder = root.path();
        let assets = folder.join("assets");
        let sets = assets.join("motions");
        fs::create_dir_all(&sets)?;
        fs::write(sets.join("assets.toml"), "# rules for this directory")?;
        let table = sets.join("walks.toml");
        fs::write(&table, "from = [\"mannequin#walk\", \"mannequin#run\"]\n[loops]\nturns = [45]\n")?;
        let report = cook_motions(folder, "*")?;
        assert_eq!(report["sets"][0]["name"], "walks");
        let path = sets.join("walks.motion");
        let bytes = fs::read(&path)?;
        cook_motions(folder, "walks")?;
        assert_eq!(fs::read(&path)?, bytes);
        let out = folder.join("out");
        assert!(cook(&[Root::new("", &assets)], &out)?.faults.is_empty());
        let assets = Assets::open(&out)?;
        let packed = assets.get::<Motion>("motions/walks.motion")?;
        assert_eq!(packed.0, bytes);
        let mut damaged = bytes.clone();
        damaged[44] ^= 1;
        for bad in [&bytes[..44], &damaged] {
            fs::write(&path, bad)?;
            let report = cook(&[Root::new("", folder.join("assets"))], &out)?;
            assert_eq!(report.faults.len(), 1);
            assert!(report.faults[0].fix.contains("agentengine motions walks"));
            assert_eq!(Assets::open(&out)?.get::<Motion>("motions/walks.motion")?.0, bytes);
        }
        fs::write(&path, &bytes)?;
        let files = Library::from_origin(folder.join("empty"), crate::library::Origin::Cooked(Some(assets)));
        let mut library = agentengine_animation::Library::with_mannequin();
        library
            .add_graph(
                "going",
                "going.toml",
                r#"
            [states.one]
            match = "walks"
            [states.two]
            match = "walks"
        "#,
            )
            .unwrap();
        super::super::load(&files, &mut library, "going");
        assert!(files.take_faults().is_empty());
        assert!(!library.motions("walks").unwrap().frames.is_empty());
        assert_eq!(library.motion_sets().count(), 1);
        for i in 1..8 {
            library.add_motions(&i.to_string(), Motions::default());
        }
        library
            .add_graph(
                "more",
                "more.toml",
                r#"[states.move]
            match = "another"
        "#,
            )
            .unwrap();
        super::super::load(&files, &mut library, "more");
        assert_eq!(library.motion_sets().count(), 8);
        assert!(files.take_faults()[0].cause.contains("ninth"));
        assert!(cook_motions(folder, "wakls").unwrap_err().fix.contains("walks"));
        fs::write(&table, "from = [\"bad.bvh\"]")?;
        fs::write(sets.join("bad.bvh"), "HIERARCHY\nROOT")?;
        assert!(cook_motions(folder, "walks").is_err());
        assert_eq!(fs::read(path)?, bytes);
        Ok(())
    }
}
