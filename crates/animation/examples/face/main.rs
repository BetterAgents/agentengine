//! Give a GLB a face, using the rest pose for both the marks and the previews.
//!
//! `cargo run -p agentengine-animation --example face -- model.glb --look`
//! `cargo run -p agentengine-animation --example face -- model.glb --mouth 12,7 --width 3 --eyes 9,11 15,11`
mod cards;
mod cut;
mod file;
mod glb;
mod head;
mod mouth;
mod output;
mod picture;

use agentengine_animation::{Picture, Rig, Skeleton, review};
use agentengine_assets::{Gltf, read_gltf};
use agentengine_core::{Fault, Result, Vec2, closest};
use file::File;
use head::Head;
use mouth::{Mouth, NAMES};
use output::Data::{Bytes, Image};
use picture::Mood;
use std::{fs, path::PathBuf, process::ExitCode};

const HELP: &str = "face FILE.glb --look [--head BONE] [--out GRID.png]
face FILE.glb --mouth X,Y --width W [--eyes X,Y X,Y] [--way cards|cut] [--head BONE] [--out NEW.glb]

Use the numbered grid. X goes right, Y up. W is the full width in squares.
Give the eyes from left to right. Fractions are allowed.
Cards cover a painted mouth. Cut opens the mesh and needs the eyes.
Writes a new GLB, a table for the graph, a sheet and a strip beside it.
Choose an unused name for all outputs. Existing files are kept.";

#[derive(Default)]
struct Options {
    input: PathBuf,
    out: PathBuf,
    look: bool,
    head: Option<String>,
    mouth: Option<Vec2>,
    eyes: Option<[Vec2; 2]>,
    width: Option<f32>,
    way: Option<String>,
}

impl Options {
    fn parse(words: &[String]) -> Result<Self> {
        let mut args = words.iter();
        let mut options = Self::default();
        let point = |s: &str| -> Result<Vec2> {
            let coordinate = |s: &str| s.parse::<f32>().ok().filter(|n| (0.0..=head::SIZE).contains(n));
            let pair = s.split_once(',').and_then(|(x, y)| Some(Vec2::new(coordinate(x)?, coordinate(y)?)));
            pair.ok_or_else(|| Fault::new(format!("invalid mark `{s}`")).fix("give X,Y between 0 and 24 as in --look"))
        };
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .filter(|s| !s.starts_with("--"))
                    .ok_or_else(|| Fault::new(format!("missing value for {arg}")).fix(HELP))
            };
            match arg.as_str() {
                "--look" => options.look = true,
                "--head" => options.head = Some(value()?.clone()),
                "--out" => options.out = value()?.into(),
                "--mouth" => options.mouth = Some(point(value()?)?),
                "--eyes" => options.eyes = Some([point(value()?)?, point(value()?)?]),
                "--width" => {
                    let w = value()?;
                    options.width =
                        Some(w.parse().ok().filter(|n: &f32| *n > 0. && *n <= head::SIZE).ok_or_else(|| {
                            Fault::new(format!("invalid width `{w}`")).fix("use a positive width in squares up to 24")
                        })?);
                }
                "--way" => {
                    let way = value()?;
                    if !matches!(way.as_str(), "cards" | "cut") {
                        return Err(
                            Fault::new(format!("unknown way `{way}`")).fix(closest(way, ["cards", "cut"].into_iter()))
                        );
                    }
                    options.way = Some(way.clone());
                }
                s if s.starts_with('-') => {
                    return Err(Fault::new(format!("unknown option `{s}`")).fix(closest(
                        s,
                        ["--head", "--out", "--look", "--mouth", "--eyes", "--width", "--way"].into_iter(),
                    )));
                }
                file if options.input.as_os_str().is_empty() => options.input = file.into(),
                _ => return Err(Fault::new("more than one model").fix(HELP)),
            }
        }
        if options.input.as_os_str().is_empty() {
            return Err(Fault::new("no input model").fix(HELP));
        }
        if options.mouth.is_none() && options.eyes.is_none() && options.width.is_none() && options.way.is_none() {
            options.look = true;
        }
        if options.look
            && (options.mouth.is_some() || options.width.is_some() || options.eyes.is_some() || options.way.is_some())
        {
            return Err(
                Fault::new("--look draws the grid before you choose the marks").fix("omit --look when making the face")
            );
        }
        if options.out.as_os_str().is_empty() {
            options.out = options.input.with_extension(if options.look { "look.png" } else { "face.glb" });
        }
        let extension = if options.look { "png" } else { "glb" };
        if options.out.extension().is_none_or(|s| s != extension) {
            return Err(Fault::new(format!("the output must end in .{extension}")).fix(HELP));
        }
        if options.out == options.input {
            return Err(Fault::new("the output would replace the original").fix("give a new name with --out"));
        }
        Ok(options)
    }
}

fn propose(skeleton: &Skeleton, names: &[&str], moods: &[Mood]) -> String {
    let mut text = String::from("[face.shapes]\n");
    for name in names {
        text += &format!("{name} = \"{name}\"\n");
    }
    let mut bones = std::collections::BTreeMap::new();
    for bone in &skeleton.bones {
        let name = bone.name.rsplit([':', '|']).next().unwrap_or_default().to_lowercase();
        let side = if name.contains("left") || name.ends_with(".l") || name.ends_with("_l") {
            "Left"
        } else if name.contains("right") || name.ends_with(".r") || name.ends_with("_r") {
            "Right"
        } else {
            ""
        };
        let (control, angle) = if name.contains("jaw") {
            ("jawOpen".to_owned(), 18)
        } else if name.contains("brow") {
            (if side.is_empty() { "browInnerUp".into() } else { format!("browOuterUp{side}") }, -9)
        } else if (name.contains("eye") || name.contains("pupil")) && !side.is_empty() && !name.contains("lid") {
            (format!("eyeLookUp{side}"), -20)
        } else {
            continue;
        };
        bones.entry(control).or_insert((&bone.name, angle));
    }
    if !bones.is_empty() {
        text += "\n[face.bones]\n";
        for (control, (name, angle)) in bones {
            text += &format!("{control} = {{ bone = {}, turn = [{angle}, 0, 0] }}\n", serde_json::json!(name));
        }
    }
    text += "\n[face.moods]\n";
    for (name, controls) in moods {
        let values: Vec<_> = controls.iter().map(|(key, w)| format!("{key} = {w}")).collect();
        text += &format!("{name} = {{ {} }}\n", values.join(", "));
    }
    text
}

// The reader can renumber nodes when a child is added. Compare the actual
// targets and payloads, not the paths of embedded images or the node numbers.
fn verify(source: &Gltf, result: &Gltf, names: &[&str]) -> Result<()> {
    let same_images = source.images.iter().map(|(_, tex)| tex).eq(result.images.iter().map(|(_, tex)| tex));
    if !same_images
        || source.model.animations.len() != result.model.animations.len()
        || source.model.keys() != result.model.keys()
    {
        return Err(Fault::new("the new face changed the pictures or animation keys")
            .fix("keep the original GLB and check its embedded data"));
    }
    let model = &result.model;
    let drawn = model.nodes.iter().filter_map(|n| n.mesh).filter(|&m| model.morph(m).is_some());
    if !drawn.eq(model.morphs.iter().map(|m| m.mesh)) {
        return Err(Fault::new("the meshes and nodes disagree on the order of morph weights")
            .fix("export one node per mesh with shapes"));
    }
    for &name in names {
        let mut found = model.morphs.iter().flat_map(|m| m.names.iter().enumerate().map(move |(i, n)| (m, i, n)));
        let Some((m, i, _)) = found.find(|(_, _, n)| *n == name) else {
            return Err(
                Fault::new(format!("the new face is missing `{name}`")).fix("check the mesh and its existing weights")
            );
        };
        if found.any(|(_, _, n)| n == name) || m.weights[i] != 0. {
            return Err(Fault::new(format!("the new face needs one `{name}` at zero weight"))
                .fix("remove duplicate shapes or existing weights before export"));
        }
        if !(0..m.first.len())
            .any(|s| model.morph_offsets(m, s, i).iter().any(|(p, _)| *p != agentengine_core::Vec3::ZERO))
        {
            return Err(Fault::new(format!("the shape `{name}` moves no vertices"))
                .fix("adjust the marks, add vertices around them or use --way cards"));
        }
    }
    Ok(())
}

fn run(options: &Options) -> Result<()> {
    let path = options.input.display().to_string();
    let bytes = fs::read(&options.input).map_err(|e| Fault::from(e).at(&path, 0).fix("give a readable GLB file"))?;
    let mut file = File::read(&bytes).map_err(|e| e.at(&path, 0))?;
    let source = read_gltf(&path, &bytes, |_| None).map_err(|e| e.at(&path, 0))?;
    let rig = Rig::of(&source.model);
    let head = Head::new(&source.model, &rig, options.head.as_deref())?;
    let out = &options.out;
    if options.look {
        output::publish(&[(out.clone(), Image(&picture::grid(&source, &head.parts)))])?;
        println!("{}   X right, Y up, width in squares", out.display());
        return Ok(());
    }
    let (at, width) =
        options.mouth.zip(options.width).ok_or_else(|| Fault::new("missing --mouth or --width").fix(HELP))?;
    let mouth = Mouth::new(&source.model, &head, at, width, options.eyes)?;
    let way = options.way.as_deref().unwrap_or(if mouth.painted || mouth.eyes.is_none() { "cards" } else { "cut" });
    if let Some(name) = source.model.morphs.iter().flat_map(|m| &m.names).find(|n| NAMES[..15].contains(&n.as_str())) {
        return Err(Fault::new(format!("the model already has a mouth shape named `{name}`"))
            .fix("use the original model without a mouth"));
    }
    let (names, moods, card) = if way == "cards" {
        let card = cards::add(&mut file, &source, &rig, &head, &mouth)?;
        (&NAMES[..15], [("glad", vec![("E", 0.8)]), ("surprised", vec![("oh", 0.9)])], Some(card))
    } else {
        cut::add(&mut file, &head, &mouth)?;
        (
            &NAMES[..],
            [
                ("glad", vec![("mouthSmileLeft", 0.85), ("mouthSmileRight", 0.85)]),
                ("surprised", vec![("jawOpen", 0.9)]),
            ],
            None,
        )
    };
    file.order_morphs(&source.model, card)?;
    let table = propose(&rig.skeleton, names, &moods);
    let bytes = file.finish()?;
    let name = out.display().to_string();
    let result = read_gltf(&name, &bytes, |_| None).map_err(|e| e.at(&name, 0))?;
    verify(&source, &result, names).map_err(|e| e.at(&name, 0))?;
    let pictures = result.images.iter().map(|(name, tex)| (name.clone(), Picture::from(tex))).collect();
    let report = review(&name, &result.model, &pictures);
    eprintln!("{} ({way}, {} shapes, {} bytes)\n{}", out.display(), names.len(), bytes.len(), report.text());
    let (sheet, strip) = picture::sheet(&result, head.grid, names, &moods)?;
    output::publish(&[
        (out.with_extension("toml"), Bytes(table.as_bytes())),
        (out.with_extension("png"), Image(&sheet)),
        (out.with_extension("strip.png"), Image(&strip)),
        (out.clone(), Bytes(&bytes)),
    ])?;
    print!("{table}");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|s| s == "--help") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match Options::parse(&args).and_then(|options| run(&options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
