//! What the licences of others ask for: their names and texts beside every game that contains their work.
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Value, serde_json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

/// The engine and what is built into it.
const ENGINE: [(&str, &str); 12] = [
    ("Agent Engine", include_str!("../../../../LICENSE")),
    // The published 0.2.1 crate omits the licence at the root of image_dds.
    ("bcdec_rs", include_str!("../../../assets/BCDEC-LICENSE.txt")),
    ("Godot Engine, parts of which are adapted here", include_str!("../../../canvas/GODOT-LICENSE.txt")),
    (
        "FreeType. Portions of this software are copyright (c) 2026 The FreeType Project (https://freetype.org). All \
         rights reserved",
        include_str!("../../../../vendor/freetype/freetype/docs/FTL.TXT"),
    ),
    ("freetype-rs", include_str!("../../../../vendor/freetype/LICENSE-freetype-rs")),
    ("freetype-sys", include_str!("../../../../vendor/freetype/LICENSE-freetype-sys")),
    ("The font Inter", include_str!("../../../canvas/fonts/inter-license.txt")),
    ("The font Space Grotesk", include_str!("../../../canvas/fonts/space-grotesk-license.txt")),
    ("The font DejaVu Sans", include_str!("../../../canvas/assets/DejaVu-LICENSE")),
    ("Minimal AgX, a curve for bright light, after AgX by Troy Sobotka", include_str!("../../../gpu/AGX-LICENSE.txt")),
    (
        "Khronos PBR Neutral Tone Mapper, copyright The Khronos Group Inc., changed: a step that darkens is left out",
        include_str!("../../../gpu/KHRONOS-LICENSE.txt"),
    ),
    ("FidelityFX Super Resolution 2, a port to Rust and WGSL", include_str!("../../../render/FSR-LICENSE.txt")),
];

/// A game can enable peers only for players, even when the exporter itself has no network.
pub(super) struct Player {
    pub notices: String,
    pub packages: usize,
    pub peers: bool,
}

pub(super) fn of(folder: &Path, features: &[&str]) -> Result<Player> {
    let mut command = super::cargo();
    command.args(["metadata", "--format-version", "1"]).args(features).current_dir(folder);
    if let Some(host) = host(folder) {
        command.arg("--filter-platform").arg(host);
    }
    let done = command.output().map_err(|e| Fault::new(format!("cargo does not start: {e}")))?;
    if !done.status.success() {
        let cause = String::from_utf8_lossy(&done.stderr);
        return Err(Fault::new(format!("cargo does not tell what the game is made of: {}", cause.trim()))
            .fix(format!("if it does not know the feature: {}", super::FEATURES)));
    }
    let told: Value =
        serde_json::from_slice(&done.stdout).map_err(|e| Fault::new(format!("cargo tells what is no JSON: {e}")))?;
    let (used, peers) = used(&told);
    Ok(Player { notices: text(&used), packages: used.len(), peers })
}

/// The system that cargo builds for.
fn host(folder: &Path) -> Option<String> {
    let done = Command::new("rustc").arg("-vV").current_dir(folder).output().ok()?;
    let text = String::from_utf8(done.stdout).ok()?;
    text.lines().find_map(|line| line.strip_prefix("host: ")).map(str::to_owned)
}

/// The packages of others in the program. What only builds or tests it is not in there.
fn used(told: &Value) -> (Vec<&Value>, bool) {
    let list = |value: &'_ Value| value.as_array().cloned().unwrap_or_default();
    let nodes: BTreeMap<String, Value> = list(&told["resolve"]["nodes"])
        .into_iter()
        .filter_map(|node| Some((node["id"].as_str()?.to_owned(), node)))
        .collect();
    let mut found = BTreeSet::new();
    let mut next: Vec<String> = told["resolve"]["root"].as_str().map(str::to_owned).into_iter().collect();
    while let Some(id) = next.pop() {
        let Some(node) = nodes.get(&id).filter(|_| found.insert(id.clone())) else { continue };
        for one in list(&node["deps"]) {
            if list(&one["dep_kinds"]).iter().any(|kind| kind["kind"].is_null()) {
                next.extend(one["pkg"].as_str().map(str::to_owned));
            }
        }
    }
    let packages = told["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|package| package["id"].as_str().is_some_and(|id| found.contains(id)));
    let peers = packages
        .clone()
        .filter(|package| package["name"] == "agentengine-game")
        .filter_map(|package| nodes.get(package["id"].as_str()?))
        .any(|node| {
            node["features"].as_array().is_some_and(|features| features.iter().any(|feature| feature == "p2p"))
        });
    let foreign = |package: &&Value| {
        let engine = package["name"].as_str().is_some_and(|name| name.starts_with("agentengine"));
        // Without a source it is a folder of the game itself.
        !engine && !package["source"].is_null()
    };
    (packages.filter(foreign).collect(), peers)
}

fn text(used: &[&Value]) -> String {
    let mut out = String::from("This game contains the work of others, under these terms.\n");
    let line = "-".repeat(80);
    for (name, licence) in ENGINE {
        let _ = write!(out, "\n{line}\n{name}\n{line}\n\n{}\n", licence.trim());
    }
    // Many share a text to the last letter.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let _ = write!(out, "\n{line}\nPackages in Rust\n{line}\n\n");
    for package in used {
        let word = |key: &str| package[key].as_str().unwrap_or_default();
        let name = format!("{} {}", word("name"), word("version"));
        let terms = if word("license").is_empty() { "see its text below" } else { word("license") };
        let _ = writeln!(out, "{name}: {terms}  {}", word("repository"));
        for licence in licences(Path::new(word("manifest_path"))) {
            texts.entry(licence).or_default().push(name.clone());
        }
    }
    let mut texts: Vec<_> = texts.into_iter().collect();
    texts.sort_by(|a, b| a.1.cmp(&b.1));
    for (licence, names) in texts {
        let _ = write!(out, "\n{line}\n{}\n{line}\n\n{licence}\n", names.join(", "));
    }
    out
}

/// The texts beside this Cargo.toml.
fn licences(manifest: &Path) -> Vec<String> {
    let is_text = |name: &str| {
        let name = name.to_ascii_uppercase();
        ["LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE", "THIRD-PARTY-NOTICES"]
            .iter()
            .any(|start| name.starts_with(start))
    };
    let files = manifest.parent().and_then(|folder| std::fs::read_dir(folder).ok()).into_iter().flatten().flatten();
    let mut files: Vec<_> =
        files.filter(|file| file.file_name().to_str().is_some_and(is_text)).map(|file| file.path()).collect();
    files.sort();
    let texts = files.iter().filter_map(|file| std::fs::read_to_string(file).ok());
    texts.map(|text| text.replace("\r\n", "\n").trim().to_owned()).filter(|text| !text.is_empty()).collect()
}

#[test]
fn packages_of_others_are_named_with_their_terms() {
    let folder = tempfile::tempdir().unwrap();
    let place = |name: &str| {
        let folder = folder.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("LICENSE-MIT"), "Be kind.\r\n").unwrap();
        std::fs::write(folder.join("THIRD-PARTY-NOTICES.md"), "And their contributors.").unwrap();
        folder.join("Cargo.toml").display().to_string()
    };
    let package = |name: &str, source: Value| {
        serde_json::json!({"id": name, "name": name, "version": "1.2.3", "license": "MIT", "source": source,
            "manifest_path": place(name), "repository": null})
    };
    let node = |id: &str, deps: &[(&str, Value)]| {
        let deps = deps.iter().map(|(to, kind)| serde_json::json!({"pkg": to, "dep_kinds": [{"kind": kind}]}));
        serde_json::json!({"id": id, "deps": deps.collect::<Vec<_>>()})
    };
    let web = || Value::from("registry");
    let mut told = serde_json::json!({
        "packages": [package("game", Value::Null), package("agentengine-game", web()), package("bytes", web()),
            package("deep", web()), package("tester", web()), package("builder", web())],
        "resolve": {"root": "game", "nodes": [
            node("game", &[("agentengine-game", Value::Null), ("tester", "dev".into()), ("bytes", Value::Null)]),
            node("agentengine-game", &[("deep", Value::Null), ("builder", "build".into())]),
            node("bytes", &[]), node("deep", &[("bytes", Value::Null)]), node("tester", &[]), node("builder", &[])]}
    });
    let engine = &mut told["resolve"]["nodes"][1];
    engine["features"] = serde_json::json!(["packaged"]);
    assert!(!used(&told).1);
    told["resolve"]["nodes"][1]["features"] = serde_json::json!(["packaged", "p2p"]);
    let (used, peers) = used(&told);
    assert!(peers);
    let names: Vec<&str> = used.iter().filter_map(|package| package["name"].as_str()).collect();
    assert_eq!(names, ["bytes", "deep"]);
    let text = text(&used);
    assert!(text.contains("bytes 1.2.3: MIT") && text.contains("SIL OPEN FONT LICENSE"), "{text}");
    assert_eq!(text.matches("Be kind.").count(), 1, "the same text for both");
    assert!(text.contains("Copyright (c) 2023 SMG") && text.contains("And their contributors."));
    assert!(text.contains("bytes 1.2.3, deep 1.2.3\n"));
    // The renderer of every game has FSR 2 in it, whether a game asks for it or not.
    assert!(text.contains("FidelityFX Super Resolution 2") && text.contains("Advanced Micro Devices, Inc."));
}
