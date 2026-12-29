//! Gives a skinned GLB a shape that keeps the width of a bent joint, and prints the table for the graph.
//!
//! `cargo run -p agentengine-animation --example correct -- knight.glb --bone forearm.l --bend 120`
#[path = "../face/glb.rs"]
mod glb;
mod shape;
#[cfg(test)]
mod tests;

use agentengine_animation::{Rig, correct};
use agentengine_assets::{Model, read_gltf};
use agentengine_core::{Fault, Result, Vec3, closest};
use glb::{File, broken, list};
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const HELP: &str = "correct FILE.glb --bone NAME --bend DEGREES [--axis X,Y,Z] [--shape NAME] [--out NEW.glb]

The bone is the one behind the joint: forearm.l for an elbow, shin.l for a knee.
Only for a joint that bends one way. At a hip or a shoulder the shape would also come with a bend to another side.
The bend is the largest that the clips have, up to 170 degrees.
The axis is in the space of the model. Without it the limb bends the way it does at rest.
Writes FILE-corrected.glb. Give that file to the next call for another joint.";

struct Options {
    input: PathBuf,
    out: PathBuf,
    bone: String,
    shape: String,
    bend: f64,
    axis: Option<Vec3>,
}

impl Options {
    fn parse(words: &[String]) -> Result<Self> {
        let fault = |cause: String| Fault::new(cause).fix(HELP);
        let (file, rest) = words.split_first().ok_or_else(|| fault("missing FILE.glb".into()))?;
        let (mut bone, mut bend, mut axis, mut shape, mut out) = (None, None, None, None, None);
        for pair in rest.chunks(2) {
            let [key, value] = pair else { return Err(fault(format!("missing value for {}", pair[0]))) };
            let slot = match key.as_str() {
                "--bone" => &mut bone,
                "--bend" => &mut bend,
                "--axis" => &mut axis,
                "--shape" => &mut shape,
                "--out" => &mut out,
                _ => {
                    let advice = closest(key, ["--bone", "--bend", "--axis", "--shape", "--out"].into_iter());
                    let cause = format!("unknown option {key}");
                    return Err(Fault::new(cause).fix(if advice.is_empty() { HELP.into() } else { advice }));
                }
            };
            *slot = Some(value.clone());
        }
        let bone = bone.ok_or_else(|| fault("missing --bone".into()))?;
        let bend = bend.ok_or_else(|| fault("missing --bend".into()))?;
        let degrees = bend.parse().ok().filter(|degrees| (1.0..=170.0).contains(degrees));
        let axis = axis.map(|text| {
            let numbers: Option<Vec<f32>> = text.split(',').map(|n| n.trim().parse().ok()).collect();
            let axis = numbers.and_then(|list| <[f32; 3]>::try_from(list).ok()).map(|[x, y, z]| Vec3::new(x, y, z));
            axis.filter(|v| v.is_finite() && !v.is_zero_approx())
                .ok_or_else(|| Fault::new(format!("invalid --axis {text}")).fix("give three numbers, such as 0,0,1"))
        });
        let input = PathBuf::from(file);
        let stem = input.file_stem().unwrap_or_default().to_string_lossy();
        Ok(Self {
            out: out.map_or_else(|| input.with_file_name(format!("{stem}-corrected.glb")), PathBuf::from),
            shape: shape.unwrap_or_else(|| format!("{}_{bend}", bone.replace(['.', ':', ' '], "_"))),
            bend: degrees
                .ok_or_else(|| Fault::new(format!("invalid --bend {bend}")).fix("give degrees from 1 to 170"))?,
            axis: axis.transpose()?,
            input,
            bone,
        })
    }
}

fn read(path: &Path, bytes: &[u8]) -> Result<Model> {
    let name = path.display().to_string();
    Ok(read_gltf(&name, bytes, |_| None).map_err(|e| e.at(&name, 0))?.model)
}

/// Write the new file, and give the table for the graph.
fn run(options: &Options) -> Result<String> {
    let path = options.input.display().to_string();
    let bytes = std::fs::read(&options.input).map_err(|e| Fault::from(e).at(&path, 0).fix("give a readable GLB"))?;
    let model = read(&options.input, &bytes)?;
    let rig = Rig::of(&model);
    let bone = correct::bone(&rig.skeleton, &options.bone).map_err(|e| e.at(&path, 0))?;
    if rig.morphs.contains(&options.shape) {
        let fault = Fault::new(format!("the model already has a shape `{}`", options.shape)).at(&path, 0);
        return Err(fault.fix("give another name with --shape, or begin with the model without it"));
    }
    let targets = shape::make(&model, &rig, bone, options.bend, options.axis).map_err(|e| e.at(&path, 0))?;
    let made = append(&bytes, &targets, &model, &options.shape).map_err(|e| e.at(&path, 0))?;
    // The reader of a game must find what was meant, on the same vertices.
    let result = read(&options.out, &made)?;
    for (mesh, surfaces) in &targets {
        let morph = result.morph(*mesh).filter(|morph| morph.names.last() == Some(&options.shape));
        let same = |morph| (0..surfaces.len()).all(|i| result.morph_offsets(morph, i, last(morph)) == surfaces[i]);
        if !morph.is_some_and(same) {
            return Err(Fault::new(format!("the shape does not fit on mesh {mesh}"))
                .at(&path, 0)
                .fix("export triangles with normals, and the same shapes on all surfaces of a mesh"));
        }
    }
    let new = std::fs::File::create_new(&options.out).and_then(|mut file| file.write_all(&made));
    let out = options.out.display().to_string();
    new.map_err(|e| Fault::from(e).at(out, 0).fix("choose a new name in a writable folder with --out"))?;
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let (shape, bone) = (quoted(&options.shape), quoted(&rig.skeleton.bones[bone].name));
    let is_plain = options.shape.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let name = if is_plain { &options.shape } else { &shape };
    let (start, end) = (shape::start(options.bend), options.bend);
    Ok(format!("[correct.{name}]\nbone = {bone}\nshape = {shape}\nbend = [{start}, {end}]\n"))
}

fn last(morph: &agentengine_assets::Morph) -> usize {
    morph.names.len() - 1
}

/// The same file with one more shape on some meshes, which is off until something turns it on.
fn append(bytes: &[u8], targets: &shape::Targets, model: &Model, name: &str) -> Result<Vec<u8>> {
    let mut file = File::read(bytes)?;
    for (&mesh, surfaces) in targets {
        let nodes = list(&mut file.root, "nodes")?;
        let users: Vec<_> = (0..nodes.len()).filter(|i| nodes[*i]["mesh"] == mesh).collect();
        if users.len() != 1 {
            return Err(
                Fault::new(format!("{} nodes share mesh {mesh}", users.len())).fix("give each a mesh of its own")
            );
        }
        if !nodes[users[0]]["weights"].is_null() {
            list(&mut nodes[users[0]], "weights")?.push(0.0.into());
        }
        for clip in file.root["animations"].as_array().into_iter().flatten() {
            let channels = clip["channels"].as_array().into_iter().flatten();
            let mut moved = channels.map(|channel| &channel["target"]).filter(|target| target["path"] == "weights");
            if moved.any(|target| target["node"] == users[0]) {
                return Err(Fault::new(format!("the clip {} moves the shapes of mesh {mesh}", clip["name"]))
                    .fix("add the shape to the model before these clips, or keep the clips in a file of their own"));
            }
        }
        let mut names = model.morph(mesh).map_or(Vec::new(), |morph| morph.names.clone());
        let mut added = Vec::new();
        for offsets in surfaces {
            let (points, normals): (Vec<_>, Vec<_>) = offsets.iter().copied().unzip();
            added.push(json!({"POSITION": file.vectors(&points, true), "NORMAL": file.vectors(&normals, true)}));
        }
        let own = list(&mut file.root, "meshes")?.get_mut(mesh as usize).ok_or_else(broken)?;
        if own["weights"].is_null() {
            own["weights"] = vec![0.0; names.len()].into();
        }
        list(own, "weights")?.push(0.0.into());
        names.push(name.into());
        if !own["extras"].is_object() {
            own["extras"] = json!({});
        }
        own["extras"]["targetNames"] = names.into();
        for (surface, target) in list(own, "primitives")?.iter_mut().zip(added) {
            list(surface, "targets")?.push(target);
        }
    }
    file.finish()
}

fn main() -> ExitCode {
    let words: Vec<_> = std::env::args().skip(1).collect();
    if words.is_empty() || words.iter().any(|word| word == "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match Options::parse(&words).and_then(|options| Ok((run(&options)?, options.out))) {
        Ok((table, out)) => {
            eprintln!("{}", out.display());
            print!("{table}");
            ExitCode::SUCCESS
        }
        Err(fault) => {
            eprintln!("{fault}");
            ExitCode::FAILURE
        }
    }
}
