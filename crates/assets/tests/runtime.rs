//! Cooking, loading and reloading with a few small sources.
use agentengine_assets::{
    Assets, Change, Format, Kind, Model, Motion, Report, Root, Rules, Sound, Text, Texture, Watcher, cook,
    cook_for_edit, write_pack,
};
use agentengine_core::{Reload, Table};
use serde::Deserialize;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// Sources in a temporary folder and the place they are cooked to.
struct Studio {
    folder: tempfile::TempDir,
}

impl Studio {
    fn new() -> Self {
        let studio = Self { folder: tempfile::tempdir().unwrap() };
        studio.image("hull.png", [200, 100, 50, 255]);
        studio.image("icons/a.png", [10, 20, 30, 255]);
        studio.image("icons/b.png", [40, 50, 60, 255]);
        studio
    }

    fn sources(&self) -> PathBuf {
        self.folder.path().join("sources")
    }

    fn out(&self) -> PathBuf {
        self.folder.path().join("cooked")
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.sources().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn image(&self, name: &str, colour: [u8; 4]) {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba(colour)).write_to(&mut png, image::ImageFormat::Png).unwrap();
        self.write(name, png.into_inner());
    }

    fn roots(&self) -> Vec<Root> {
        vec![Root::new("", self.sources())]
    }

    fn cook(&self) -> Report {
        cook(&self.roots(), &self.out()).unwrap()
    }

    fn assets(&self) -> Assets {
        assert!(self.cook().faults.is_empty());
        Assets::open(self.out()).unwrap()
    }
}

fn colour(texture: &Texture) -> [u8; 4] {
    texture.level(0, 0)[..4].try_into().unwrap()
}

fn texts(report: &Report) -> Vec<String> {
    report.faults.iter().map(ToString::to_string).collect()
}

#[test]
fn motion_sources_are_bounded_before_stamping_and_recordings_are_not_read() {
    let studio = Studio::new();
    let oversized = studio.sources().join("take.motion");
    studio.write("take.bvh", "not a game asset");
    File::create(&oversized).unwrap().set_len(300 << 20).unwrap();
    let report = studio.cook();
    assert_eq!(report.faults.len(), 1);
    assert!(report.faults[0].cause.contains("size limit"));
    let stamps = std::fs::read_to_string(studio.out().join("state.json")).unwrap();
    assert!(!stamps.contains("take.bvh") && !stamps.contains("take.motion"));
}

#[test]
fn motion_sets_travel_in_packs_without_the_source_recordings() {
    let studio = Studio::new();
    let path = "motions/walks.motion";
    let mut data = b"AEMO".to_vec();
    data.extend(Motion::VERSION.to_le_bytes());
    data.extend([7; 32]);
    // The shortest searchable clip has one eligible frame and a 32-frame tail.
    data.extend([1, 0, 1, 0, b'x']);
    data.extend(33u32.to_le_bytes());
    data.extend([0; 4]); // no events or tracks
    for i in 0..33u32 {
        data.extend([0; 2]); // clip zero
        data.extend(i.to_le_bytes());
        data.push(if i == 0 { 0 } else { 4 });
        data.extend([0; 16]); // position and heading
    }
    data.extend([0; 33 * 64 + 4 * 128]); // features, three small boxes and a large one
    for _ in 0..27 {
        data.extend([0; 4]);
        data.extend(1f32.to_le_bytes());
    }
    data.extend(0.5f32.to_le_bytes());
    data.extend(Motion::checksum(&data));
    studio.write(path, &data);
    studio.write("motions/walks/step.bvh", "HIERARCHY");
    let assets = studio.assets();
    assert_eq!(assets.named(Kind::Motion, "walks"), [path]);
    assert_eq!(assets.get::<Motion>(path).unwrap().0, data);
    assert!(!assets.contains("motions/walks/step.bvh"));
    let mut encoder = zstd::bulk::Compressor::new(5).unwrap();
    encoder.include_checksum(true).unwrap();
    let compressed = encoder.compress(&data).unwrap();
    studio.write(path, &compressed);
    let cooked = studio.assets();
    assert_eq!(cooked.blob(path), assets.blob(path));
    assert_eq!(cooked.get::<Motion>(path).unwrap().0, data);
    let pack = studio.folder.path().join("assets.pack");
    write_pack(&studio.out(), &pack).unwrap();
    let packed = Assets::open(&pack).unwrap();
    assert_eq!(packed.get::<Motion>(path).unwrap().0, data);
    studio.write(path, &compressed[..compressed.len() - 1]);
    let report = studio.cook();
    assert_eq!(report.faults.len(), 1);
    assert!(report.faults[0].cause.contains("damaged compressed motion set"));
    assert!(report.faults[0].fix.contains("zstd"));
    assert_eq!(Assets::open(studio.out()).unwrap().get::<Motion>(path).unwrap().0, data);
    let mut changed = data.clone();
    changed[43] ^= 1;
    let mut malformed = data[..44].to_vec();
    malformed[42..].copy_from_slice(&61474u16.to_le_bytes());
    malformed.extend(Motion::checksum(&malformed));
    let path_fix = Motion::tables(r"motions\folder\walks.motion", &malformed).unwrap_err().fix;
    assert_eq!(path_fix, "cook again with `agentengine motions folder/walks`");
    for bad in [&data[..3], b"AEMO\0\0\0\0", &data[..40], &data[..44], &changed, &malformed] {
        studio.write(path, bad);
        let report = studio.cook();
        assert_eq!(report.faults.len(), 1);
        assert!(report.faults[0].fix.contains("agentengine motions walks"));
        assert_eq!(report.failed[path].file, report.faults[0].file);
        assert_eq!(Assets::open(studio.out()).unwrap().get::<Motion>(path).unwrap().0, data);
    }
}

#[test]
fn a_folder_with_only_cooking_rules_can_be_opened_and_packed() {
    let studio = Studio { folder: tempfile::tempdir().unwrap() };
    studio.write("assets.toml", "# All drawing is in code.\n");
    assert!(studio.assets().list(Kind::Text, "").is_empty());
    let pack = studio.folder.path().join("assets.pack");
    write_pack(&studio.out(), &pack).unwrap();
    assert!(Assets::open(&pack).unwrap().list(Kind::Text, "").is_empty());
    let first = std::fs::read(&pack).unwrap();
    std::fs::write(studio.out().join("manifest.json"), "{").unwrap();
    assert!(studio.cook().faults.is_empty());
    write_pack(&studio.out(), &pack).unwrap();
    assert_eq!(first, std::fs::read(&pack).unwrap());
}

#[test]
fn only_what_changed_is_cooked() {
    let studio = Studio::new();
    assert_eq!(studio.cook().cooked, ["hull.png", "icons/a.png", "icons/b.png"]);
    let again = studio.cook();
    assert_eq!((again.cooked.len(), again.unchanged), (0, 3));

    studio.image("hull.png", [1, 2, 3, 255]);
    let one = studio.cook();
    assert_eq!((one.cooked, one.unchanged), (vec!["hull.png".into()], 2));

    // Settings are an input too, and only for the files they name.
    studio.write("assets.toml", "[[texture]]\nfiles = [\"icons/a.png\"]\nmipmaps = false\n");
    assert_eq!(studio.cook().cooked, ["icons/a.png"]);

    std::fs::remove_file(studio.sources().join("icons/b.png")).unwrap();
    let fewer = studio.cook();
    assert_eq!((fewer.cooked.len(), fewer.removed), (0, vec!["icons/b.png".to_owned()]));
    // A lost blob is made again.
    std::fs::remove_dir_all(studio.out().join("blobs")).unwrap();
    assert_eq!(studio.cook().cooked.len(), 2);
}

#[test]
fn the_result_does_not_depend_on_the_place_or_the_order() {
    let (one, two) = (Studio::new(), Studio::new());
    one.image("hull.png", [9, 9, 9, 255]);
    one.cook();
    one.image("hull.png", [200, 100, 50, 255]);
    let packed = |studio: &Studio| {
        studio.cook();
        let pack = studio.folder.path().join("game.pack");
        write_pack(&studio.out(), &pack).unwrap();
        std::fs::read(pack).unwrap()
    };
    assert!(packed(&one) == packed(&two));
}

#[test]
fn a_damaged_source_keeps_its_last_good_version() {
    let studio = Studio::new();
    let assets = studio.assets();
    let hull = assets.load::<Texture>("hull.png");
    hull.wait().unwrap();

    studio.write("hull.png", b"not an image");
    let report = studio.cook();
    assert_eq!(report.faults.len(), 1, "{:?}", texts(&report));
    assert!(report.faults[0].file.ends_with("hull.png"));
    assert!(assets.refresh().unwrap().is_empty());
    assert_eq!(colour(&hull.wait().unwrap()), [200, 100, 50, 255]);
    // It is reported until it is repaired.
    assert_eq!(studio.cook().faults.len(), 1);
}

#[test]
fn recipes_name_the_line_of_a_mistake() {
    let studio = Studio::new();
    studio.write("assets.toml", "[[texture]]\nfiles = [\"hull.png\",\n  \"gone/*.png\"]\nmipmaps = false\n");
    let report = studio.cook();
    assert_eq!(report.faults.len(), 1, "{:?}", texts(&report));
    assert_eq!(report.faults[0].line, 3);
    assert!(report.faults[0].file.ends_with("assets.toml"));

    studio.write("assets.toml", "[[texture]]\nfiles = []\nmipmap = false\n");
    let fault = cook(&studio.roots(), &studio.out()).unwrap_err();
    assert_eq!(fault.line, 3, "{fault}");

    studio.write("assets.toml", "");
    studio.write("notes.doc", "hello");
    let report = studio.cook();
    assert!(texts(&report)[0].contains("notes.doc: no asset uses this file"));
}

#[test]
fn sheets_and_layers() {
    let studio = Studio::new();
    studio.write("assets.toml", "[[atlas]]\npath = \"icons.atlas\"\nimages = [\"icons/*.png\"]\n");
    let assets = studio.assets();
    let icons = assets.get::<Texture>("icons.atlas").unwrap();
    assert_eq!(icons.regions.len(), 2);
    assert!(!assets.contains("icons/a.png"));

    studio.write("assets.toml", "[[array]]\npath = \"icons.array\"\nlayers = [\"icons/b.png\", \"icons/a.png\"]\n");
    let icons = studio.assets().get::<Texture>("icons.array").unwrap();
    assert_eq!(icons.layers, 2);
    assert_eq!(icons.level(0, 0)[..4], [40, 50, 60, 255]);
    assert_eq!(icons.level(1, 0)[..4], [10, 20, 30, 255]);
}

#[test]
fn a_folder_brings_its_own_recipe_and_pictures_can_be_compressed() {
    let studio = Studio::new();
    studio.image("walls/oak/color.png", [200, 100, 50, 255]);
    studio.image("walls/oak/normal.png", [128, 128, 255, 255]);
    studio.image("walls/oak/plain.png", [200, 100, 50, 255]);
    studio.write("assets.toml", "[[texture]]\nfiles = [\"walls/*/*.png\"]\nmipmaps = false\ncompress = \"none\"\n");
    let own = "[[texture]]\nfiles = [\"color.png\"]\ncompress = \"color\"\n\
               [[texture]]\nfiles = [\"normal.png\"]\ncompress = \"normal\"\n";
    studio.write("walls/oak/assets.toml", own);
    let sky = image::RgbaImage::from_pixel(1024, 512, image::Rgba([90, 130, 200, 255]));
    let mut png = std::io::Cursor::new(Vec::new());
    sky.write_to(&mut png, image::ImageFormat::Png).unwrap();
    studio.write("skies/day.png", png.into_inner());
    studio.image("skies/small.png", [9, 9, 9, 255]);
    let assets = studio.assets();
    let get = |path: &str| assets.get::<Texture>(path).unwrap();

    let color = get("walls/oak/color.png");
    assert_eq!((color.format, color.levels, color.data().len()), (Format::Bc7, 1, 8 * 8));
    let texel = &color.rgba(0, 0)[..4];
    assert!(texel.iter().zip([200u8, 100, 50, 255]).all(|(a, b)| a.abs_diff(b) <= 1), "{texel:?}");
    assert_eq!(get("walls/oak/normal.png").format, Format::Bc5);
    assert_eq!(get("walls/oak/plain.png").format, Format::Rgba8);
    assert_eq!(get("skies/day.png").format, Format::Bc7);
    assert_eq!(get("skies/small.png").format, Format::Rgba8);

    studio.image("odd.png", [1, 2, 3, 255]);
    studio.write("odd.svg", "<svg xmlns='http://www.w3.org/2000/svg' width='6' height='6'/>");
    studio.write("assets.toml", "[[texture]]\nfiles = [\"odd.*\"]\ncompress = \"color\"\n");
    let faults = texts(&studio.cook());
    assert!(faults.len() == 1 && faults[0].contains("6 x 6 texels cannot be compressed"), "{faults:?}");
}

#[test]
fn loading() {
    let studio = Studio::new();
    let assets = studio.assets();
    // The same asset is loaded once and shared.
    let (a, b) = (assets.load::<Texture>("hull.png"), assets.load::<Texture>("hull.png"));
    assert!(std::sync::Arc::ptr_eq(&a.wait().unwrap(), &b.wait().unwrap()));
    assert!(a.get().is_some() && a.fault().is_none() && a.version() == 1);
    assert_eq!(assets.list(Kind::Texture, "icons/"), ["icons/a.png", "icons/b.png"]);

    let message = |fault: agentengine_core::Fault| fault.to_string();
    assert_eq!(
        message(assets.get::<Texture>("hul.png").unwrap_err()),
        "hul.png: no such asset (fix: did you mean hull.png?)"
    );
    assert!(message(assets.get::<Sound>("hull.png").unwrap_err()).contains("is a Texture, not a Sound"));
    let missing = assets.load::<Model>("ship.gltf");
    assert!(missing.wait().is_err() && missing.get().is_none() && missing.fault().is_some());
}

#[test]
fn a_pack_holds_the_same_assets() {
    let studio = Studio::new();
    let folder = studio.assets();
    let path = studio.folder.path().join("game.pack");
    write_pack(&studio.out(), &path).unwrap();
    let pack = Assets::open(&path).unwrap();
    for name in folder.list(Kind::Texture, "") {
        let (a, b) = (folder.get::<Texture>(&name), pack.get::<Texture>(&name));
        assert_eq!(a.unwrap().data(), b.unwrap().data());
    }

    let whole = std::fs::read(&path).unwrap();
    for damaged in [&whole[..whole.len() - 1], &whole[..40], b"", b"nonsense, but long enough"] {
        std::fs::write(&path, damaged).unwrap();
        let fault = Assets::open(&path).err().unwrap().to_string();
        assert!(fault.contains("damaged asset pack"), "{fault}");
    }
    assert!(Assets::open(studio.folder.path().join("nowhere")).is_err());
}

#[test]
fn a_pack_is_checked_once() {
    let studio = Studio::new();
    studio.assets();
    let (path, memory) = (studio.folder.path().join("game.pack"), studio.folder.path().join("checked"));
    write_pack(&studio.out(), &path).unwrap();
    // The last bytes belong to a compressed image.
    let flip_a_bit = |time: SystemTime| {
        let mut bytes = std::fs::read(&path).unwrap();
        let at = bytes.len() - 20;
        bytes[at] ^= 1;
        std::fs::write(&path, bytes).unwrap();
        File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
    };
    let time = std::fs::metadata(&path).unwrap().modified().unwrap();
    flip_a_bit(time);
    let fault = Assets::open_pack(&path, &memory).err().unwrap();
    assert_eq!(fault.cause, "damaged asset pack");
    assert!(!memory.exists(), "a damaged pack must not count as checked");
    let checked_on_reading = Assets::open(&path).unwrap();
    assert!(checked_on_reading.list(Kind::Texture, "").iter().any(|p| checked_on_reading.get::<Texture>(p).is_err()));

    flip_a_bit(time);
    let pack = Assets::open_pack(&path, &memory).unwrap();
    assert_eq!(colour(&pack.get::<Texture>("hull.png").unwrap()), [200, 100, 50, 255]);
    // The same file is trusted, one with another date is not.
    flip_a_bit(time);
    assert!(Assets::open_pack(&path, &memory).is_ok());
    let file = File::options().write(true).open(&path).unwrap();
    file.set_modified(time + Duration::from_secs(5)).unwrap();
    assert!(Assets::open_pack(&path, &memory).is_err());
}

const SHIP: &str = r#"{"asset": {"version": "2.0"}, "scenes": [{"nodes": []}], "nodes": [],
"materials": [{"name": "Glass", "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}, "extras": {"shader": "windows"}}],
"textures": [{"source": 0}], "images": [{"uri": "hull.png"}], "buffers": [{"uri": "ship.bin", "byteLength": 0}]}"#;

fn model(studio: &Studio) -> Arc<Model> {
    Assets::open(studio.out()).unwrap().get::<Model>("ship.gltf").unwrap()
}

#[test]
fn a_model_waits_for_its_images() {
    let studio = Studio::new();
    studio.write("ship.gltf", SHIP);
    studio.write("ship.bin", "");
    studio.assets();
    let manifest = std::fs::read_to_string(studio.out().join("manifest.json")).unwrap();
    assert!(
        manifest.contains("\"uses\": [\n        \"hull.png\"\n      ],\n      \"shaders\": [\n        \"windows\""),
        "{manifest}"
    );

    // A new model with an image that does not exist.
    studio.write("ship.gltf", SHIP.replace("hull.png", "gone.png").replace("Glass", "Ice"));
    for _ in 0..2 {
        let report = studio.cook();
        assert!(texts(&report)[0].contains("ship.gltf: uses gone.png, which is not an image"), "{:?}", texts(&report));
        assert_eq!(model(&studio).materials[0].name, "Glass");
    }
    // With an image that exists but is damaged.
    studio.write("gone.png", "damaged");
    assert_eq!(studio.cook().faults.len(), 2);
    assert_eq!(model(&studio).materials[0].name, "Glass");
    // All good at last.
    studio.image("gone.png", [1, 1, 1, 255]);
    assert_eq!((texts(&studio.cook()), model(&studio).materials[0].name.as_str()), (vec![], "Ice"));

    // The image of an unchanged model goes away: both stay until that is settled.
    std::fs::remove_file(studio.sources().join("gone.png")).unwrap();
    for _ in 0..2 {
        let report = studio.cook();
        assert_eq!((report.faults.len(), report.removed.len()), (1, 0));
        let assets = Assets::open(studio.out()).unwrap();
        assert_eq!(colour(&assets.get::<Texture>("gone.png").unwrap()), [1, 1, 1, 255]);
    }
    std::fs::remove_file(studio.sources().join("ship.gltf")).unwrap();
    std::fs::remove_file(studio.sources().join("ship.bin")).unwrap();
    assert_eq!(studio.cook().removed, ["gone.png", "ship.gltf"]);
}

/// A `.glb` file with nothing but a material and the image it uses.
fn robot(colour: [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(1, 1, image::Rgba(colour));
    wearing(&[("skin", image)], r#""pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}"#)
}

/// A `.glb` file with one material and its images.
fn wearing(images: &[(&str, image::RgbaImage)], material: &str) -> Vec<u8> {
    let (mut data, mut list, mut views, mut textures) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, (name, image)) in images.iter().enumerate() {
        let mut png = std::io::Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        views.push(format!(r#"{{"buffer": 0, "byteOffset": {}, "byteLength": {}}}"#, data.len(), png.len()));
        list.push(format!(r#"{{"name": "{name}", "bufferView": {i}}}"#));
        textures.push(format!(r#"{{"source": {i}}}"#));
        data.extend(png);
    }
    let mut text = format!(
        r#"{{"nodes": [{{"name": "robot"}}], "materials": [{{{material}}}], "textures": [{}], "images": [{}],
"bufferViews": [{}], "buffers": [{{"byteLength": {}}}]}}"#,
        textures.join(", "),
        list.join(", "),
        views.join(", "),
        data.len()
    );
    text.push_str(&" ".repeat(text.len().next_multiple_of(4) - text.len()));
    data.resize(data.len().next_multiple_of(4), 0);
    let number = |n: usize| (n as u32).to_le_bytes();
    let head = [number(2), number(28 + text.len() + data.len()), number(text.len())];
    [b"glTF", head.as_flattened(), b"JSON", text.as_bytes(), &number(data.len()), b"BIN\0", &data].concat()
}

#[test]
fn bc7_bytes_match_across_processors_at_both_efforts() {
    let studio = Studio::new();
    // Opaque on the left, low contrast below. With its smaller levels this uses all eight modes at each effort.
    let mut image = image::RgbaImage::new(40, 40);
    blake3::Hasher::new().finalize_xof().fill(&mut image);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        if x < 20 {
            pixel[3] = 255;
        }
        if y >= 20 {
            for channel in &mut pixel.0[..3] {
                *channel >>= 5;
            }
        }
    }
    image.save(studio.sources().join("noise.png")).unwrap();
    studio.write("assets.toml", r#"texture = [{ files = ["noise.png"], compress = "color" }]"#);
    let hash = |assets: Assets| {
        let texture = assets.get::<Texture>("noise.png").unwrap();
        assert_eq!((texture.format, texture.levels), (Format::Bc7, 6));
        blake3::hash(texture.data()).to_hex()
    };
    assert!(cook_for_edit(&studio.roots(), &studio.out()).unwrap().faults.is_empty());
    assert_eq!(&hash(Assets::open(studio.out()).unwrap())[..16], "7baed8cc269de827");
    assert_eq!(&hash(studio.assets())[..16], "0f98b4f3998b79be");
}

#[test]
fn a_cook_for_players_replaces_fast_blocks_including_those_inside_models() {
    use pnblock::{Effort, Pixels, bc7};
    let studio = Studio::new();
    let image = image::RgbaImage::from_fn(512, 512, |x, y| {
        image::Rgba([x as u8, y as u8, ((2 * (x % 256) + y % 256) / 3) as u8, 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    studio.write("wall.png", png.get_ref());
    studio.write("layer.png", png.get_ref());
    let [editing, full] = [Effort::Fast, Effort::Default].map(|effort| {
        let mut bytes = vec![0; 512 * 512];
        let encoder = bc7::Encoder::new(bc7::Settings::new(effort).with_exact_extremes(true));
        encoder.encode(Pixels::rgba8(&image, 512, 512, 512 * 4), &mut bytes).unwrap();
        blake3::hash(&bytes)
    });
    assert_ne!(editing, full);
    let material = r#""pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}"#;
    studio.write("wall.glb", wearing(&[("paint", image)], material));
    studio.write(
        "assets.toml",
        r#"
        texture = [
            { files = ["wall.png", "layer.png"], compress = "color" },
            { files = ["hull.png"], compress = "normal" },
        ]
        array = [{ path = "walls.array", layers = ["layer.png"] }]
        model = [{ files = ["wall.glb"], compress = true }]
    "#,
    );
    let blocks = |assets: &Assets| {
        let get = |path| assets.get::<Texture>(path).unwrap();
        let image = get("wall.png");
        assert_eq!((image.format, image.levels), (Format::Bc7, 10));
        assert!(get("walls.array").data() == image.data());
        assert!(get("wall.glb#paint").data() == image.data());
        blake3::hash(image.level(0, 0))
    };
    assert_eq!(blocks(&studio.assets()), full);
    let state = studio.out().join("state.json");
    let before = std::fs::read(&state).unwrap();
    let changed = ["wall.glb", "wall.png", "walls.array"];
    let edit = || cook_for_edit(&studio.roots(), &studio.out()).unwrap();
    assert_eq!(edit().cooked, changed);
    assert!(edit().cooked.is_empty());
    assert_eq!(blocks(&Assets::open(studio.out()).unwrap()), editing);
    assert_eq!(studio.cook().cooked, changed);
    assert!(studio.cook().cooked.is_empty());
    let pack = studio.folder.path().join("walls.pack");
    write_pack(&studio.out(), &pack).unwrap();
    assert_eq!(blocks(&Assets::open(pack).unwrap()), full);

    // Interrupted after publishing the edit but before writing its state. The model blob itself did not change.
    assert_eq!(edit().cooked, changed);
    std::fs::write(state, before).unwrap();
    assert_eq!(studio.cook().cooked, changed);
    assert_eq!(blocks(&Assets::open(studio.out()).unwrap()), full);
}

#[test]
fn small_images_follow_the_destination_and_only_recook_the_jobs_that_use_it() {
    use agentengine_assets::{TextureTarget, cook_for};
    let studio = Studio::new();
    let paint = |file: &str, w, h, color| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba(color)).write_to(&mut png, image::ImageFormat::Png).unwrap();
        studio.write(file, png.into_inner());
    };
    paint("skies/sky.png", 24, 12, [32, 64, 96, 255]);
    paint("red.png", 12, 12, [255, 0, 0, 255]);
    paint("blue.png", 12, 12, [0, 0, 255, 255]);
    paint("odd.png", 13, 11, [1, 2, 3, 255]);
    // The material has no emissive factor, so the model no longer samples the third image.
    let material = r#""normalTexture": {"index": 1}, "emissiveTexture": {"index": 2},
"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}"#;
    let color = image::RgbaImage::from_pixel(516, 516, image::Rgba([50, 100, 150, 255]));
    let normal = image::RgbaImage::from_pixel(516, 516, image::Rgba([128, 128, 255, 255]));
    let dark = image::RgbaImage::from_pixel(12, 12, image::Rgba([0, 0, 0, 255]));
    studio.write("wall.glb", wearing(&[("paint", color), ("bumps", normal), ("dark", dark)], material));
    studio.write(
        "assets.toml",
        r#"
        texture = [{ files = ["*.png", "skies/*.png"], compress = "small" }]
        array = [{ path = "panels", layers = ["red.png", "blue.png"] }]
        model = [{ files = ["wall.glb"], compress = "small" }]
    "#,
    );
    let cook_to = |target| {
        let report = cook_for(&studio.roots(), &studio.out(), target).unwrap();
        assert!(report.faults.is_empty(), "{:?}", texts(&report));
        report.cooked
    };
    let get = |name| Assets::open(studio.out()).unwrap().get::<Texture>(name).unwrap();
    let astc = TextureTarget { astc: true, bc: false };
    cook_to(astc);
    assert!(cook_to(astc).is_empty());
    let native = |kind| if cfg!(feature = "astc-encoder") { kind } else { Format::Rgba8 };
    assert_eq!(get("hull.png").format, native(Format::Astc4));
    assert_eq!(get("odd.png").format, Format::Rgba8);
    assert_eq!(get("wall.glb#bumps").format, Format::Rgba8);
    for name in ["skies/sky.png", "panels", "wall.glb#paint"] {
        assert_eq!(get(name).format, native(Format::Astc6), "{name}");
    }
    let array = get("panels");
    assert_eq!((array.layers, array.levels), (2, 4));
    for level in 0..array.levels {
        assert_eq!(array.rgba(0, level)[..4], [255, 0, 0, 255]);
        assert_eq!(array.rgba(1, level)[..4], [0, 0, 255, 255]);
    }
    let both = TextureTarget { astc: true, bc: true };
    let affected = cook_to(both);
    assert_eq!(affected, ["hull.png", "odd.png", "panels", "skies/sky.png", "wall.glb"]);
    let hashes = || {
        let assets = Assets::open(studio.out()).unwrap();
        ["panels", "wall.glb#paint", "wall.glb#bumps", "wall.glb#dark"].map(|name| assets.blob(name).unwrap())
    };
    let first = hashes();
    assert_eq!(get("wall.glb#bumps").format, Format::Bc5);
    let recooked = cook_to(TextureTarget::DESKTOP);
    if cfg!(feature = "astc-encoder") {
        assert_eq!(recooked, affected);
        assert_ne!(first[0], hashes()[0]);
        assert_ne!(first[1], hashes()[1]);
    } else {
        assert!(recooked.is_empty());
    }
    assert_eq!(first[2], hashes()[2]);
    let desktop = hashes();
    assert!(studio.cook().cooked.is_empty());
    assert_eq!(hashes(), desktop);
    let pack = studio.folder.path().join("players.pack");
    write_pack(&studio.out(), &pack).unwrap();
    let players = Assets::open(&pack).unwrap();
    for name in ["hull.png", "skies/sky.png", "panels", "wall.glb#paint"] {
        assert_eq!(players.get::<Texture>(name).unwrap().format, Format::Bc7, "{name}");
    }
    assert_eq!(players.get::<Texture>("odd.png").unwrap().format, Format::Rgba8);
    assert_eq!(players.get::<Texture>("wall.glb#bumps").unwrap().format, Format::Bc5);
    assert_eq!(players.get::<Texture>("panels").unwrap().data().len(), 480);
    assert_eq!(cook_to(both), recooked);
    assert_eq!(hashes(), first);
    assert_eq!(get("panels").data().len(), if cfg!(feature = "astc-encoder") { 224 } else { 480 });
}

#[test]
fn large_images_inside_a_model_can_be_kept_in_blocks() {
    let studio = Studio::new();
    let soft = |x: u32, y: u32| image::Rgba([(x / 4) as u8, (y / 4) as u8, 200, 255]);
    let noise = |x: u32, y: u32| {
        let seed = x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663);
        image::Rgba([(seed >> 3) as u8, (seed >> 7) as u8, (seed >> 11) as u8, 255])
    };
    let images = [
        ("color", image::RgbaImage::from_fn(512, 512, soft)),
        (
            "bumps",
            image::RgbaImage::from_fn(512, 512, |x, y| image::Rgba([(x / 8 + 96) as u8, (y / 8 + 96) as u8, 250, 255])),
        ),
        ("small", image::RgbaImage::from_fn(256, 256, soft)),
        ("noise", image::RgbaImage::from_fn(512, 512, noise)),
    ];
    let material = r#""normalTexture": {"index": 1}, "emissiveTexture": {"index": 2}, "occlusionTexture": {"index": 3},
"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}"#;
    studio.write("robot.glb", wearing(&images, material));
    let formats = || {
        assert_eq!(texts(&studio.cook()), Vec::<String>::new());
        let assets = Assets::open(studio.out()).unwrap();
        images.each_ref().map(|(name, _)| assets.get::<Texture>(&format!("robot.glb#{name}")).unwrap().format)
    };
    let plain = Format::Rgba8;
    assert_eq!(formats(), [plain; 4]);
    // Fine noise would suffer, and a small one saves nothing.
    studio.write("assets.toml", "[[model]]\nfiles = [\"**/*.glb\"]\ncompress = true\n");
    assert_eq!(formats(), [Format::Bc7, Format::Bc5, plain, plain]);
    assert!(Rules::read(&studio.sources()).unwrap().compresses("robot.glb"));
    // The same rule is right for a game without such files, and one for a certain file is not.
    std::fs::remove_file(studio.sources().join("robot.glb")).unwrap();
    assert_eq!(texts(&studio.cook()), Vec::<String>::new());
    studio.write("assets.toml", "[[model]]\nfiles = [\"robot.glb\"]\nlods = true\n");
    assert!(texts(&studio.cook())[0].contains("no file matches `robot.glb`"));
    // For other kinds nobody has written such a rule without a file in mind.
    studio.write("assets.toml", "[[texture]]\nfiles = [\"**/*.jpgg\"]\nmipmaps = false\n");
    assert!(texts(&studio.cook())[0].contains("no file matches `**/*.jpgg`"));
}

#[test]
fn images_inside_a_model_live_with_it() {
    let studio = Studio::new();
    let skin = || {
        let assets = Assets::open(studio.out()).unwrap();
        colour(&assets.get::<Texture>("robot.glb#skin").unwrap())
    };
    studio.write("robot.glb", robot([1, 2, 3, 255]));
    assert_eq!(texts(&studio.cook()), Vec::<String>::new());
    assert_eq!(skin(), [1, 2, 3, 255]);
    let again = studio.cook();
    assert_eq!((again.unchanged, again.removed.len(), skin()), (4, 0, [1, 2, 3, 255]));
    // A lost image is made again although the model is still there.
    let manifest = std::fs::read_to_string(studio.out().join("manifest.json")).unwrap();
    let blob = manifest.split("robot.glb#skin").last().unwrap().split("\"blob\": \"").nth(1).unwrap();
    std::fs::remove_file(studio.out().join("blobs").join(blob.split('"').next().unwrap())).unwrap();
    assert_eq!((studio.cook().cooked.len(), skin()), (1, [1, 2, 3, 255]));
    // A damaged file leaves the last good one, image included.
    studio.write("robot.glb", &robot([9, 9, 9, 255])[..200]);
    assert_eq!((studio.cook().faults.len(), skin()), (1, [1, 2, 3, 255]));
    studio.write("robot.glb", robot([9, 9, 9, 255]));
    assert_eq!((studio.cook().faults.len(), skin()), (0, [9, 9, 9, 255]));
    std::fs::remove_file(studio.sources().join("robot.glb")).unwrap();
    assert_eq!(studio.cook().removed, ["robot.glb", "robot.glb#skin"]);
}

#[test]
fn a_model_finds_data_with_another_name() {
    let studio = Studio::new();
    studio
        .write("a/box.gltf", r#"{"nodes": [{"name": "box"}], "buffers": [{"uri": "data%200.bin", "byteLength": 2}]}"#);
    assert!(texts(&studio.cook())[0].contains("its data a/data 0.bin is not there"));
    studio.write("a/data 0.bin", "ab");
    assert_eq!(texts(&studio.cook()), Vec::<String>::new());
    studio.write("a/data 0.bin", "a");
    assert!(texts(&studio.cook())[0].contains("data 0.bin has 1 bytes instead of 2"));
}

#[test]
fn layers_never_move_up() {
    let studio = Studio::new();
    studio.write("assets.toml", "[[array]]\npath = \"icons.array\"\nlayers = [\"icons/a.png\", \"icons/b.png\"]\n");
    studio.assets();
    let second = || {
        let assets = Assets::open(studio.out()).unwrap();
        let array = assets.get::<Texture>("icons.array").unwrap();
        (array.layers, array.level(1, 0)[0])
    };
    let whole = std::fs::read(studio.sources().join("icons/a.png")).unwrap();
    std::fs::remove_file(studio.sources().join("icons/a.png")).unwrap();
    let report = studio.cook();
    assert!(texts(&report)[0].contains("assets.toml:3: no file matches `icons/a.png`"), "{:?}", texts(&report));
    assert_eq!(second(), (2, 40));
    studio.write("icons/a.png", &whole[..whole.len() / 2]);
    assert_eq!((studio.cook().faults.len(), second()), (1, (2, 40)));
    studio.write("icons/a.png", whole);
    assert_eq!((texts(&studio.cook()), second()), (vec![], (2, 40)));
}

/// Run `work` on several threads at once.
fn together<T: Send>(threads: usize, work: impl Fn() -> T + Sync) -> Vec<T> {
    std::thread::scope(|scope| {
        let running: Vec<_> = (0..threads).map(|_| scope.spawn(&work)).collect();
        running.into_iter().map(|thread| thread.join().unwrap()).collect()
    })
}

#[test]
fn many_writers_do_not_disturb_each_other() {
    let studio = Studio::new();
    // All of them become the same blob.
    (0..80).for_each(|i| studio.image(&format!("twins/{i}.png"), [7, 7, 7, 255]));
    let reports = together(5, || studio.cook());
    assert!(reports.iter().all(|report| report.faults.is_empty() && report.cooked.len() + report.unchanged == 83));
    assert_eq!(reports.iter().map(|report| report.cooked.len()).sum::<usize>(), 83, "the others wait and find it done");
    let assets = Assets::open(studio.out()).unwrap();
    assert_eq!(assets.list(Kind::Texture, "twins/").len(), 80);

    let pack = studio.folder.path().join("game.pack");
    together(5, || write_pack(&studio.out(), &pack)).into_iter().for_each(|result| result.unwrap());
    assert_eq!(Assets::open(&pack).unwrap().list(Kind::Texture, "").len(), 83);
    let left: Vec<_> = std::fs::read_dir(studio.folder.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 3, "sources, cooked and the pack: {left:?}");
}

#[test]
fn an_interrupted_cook_is_noticed() {
    let studio = Studio::new();
    studio.assets();
    let (state, source) = (studio.out().join("state.json"), studio.sources().join("hull.png"));
    let first = (std::fs::read(&state).unwrap(), std::fs::read(&source).unwrap());
    let time = std::fs::metadata(&source).unwrap().modified().unwrap();
    studio.image("hull.png", [1, 2, 3, 255]);
    studio.cook();
    // The manifest was written, the state was not, and the image is undone.
    std::fs::write(&state, first.0).unwrap();
    std::fs::write(&source, first.1).unwrap();
    File::options().write(true).open(&source).unwrap().set_modified(time).unwrap();
    assert_eq!(studio.cook().cooked, ["hull.png"]);
    assert_eq!(colour(&studio.assets().get::<Texture>("hull.png").unwrap()), [200, 100, 50, 255]);
}

#[test]
fn damaged_blobs_are_noticed_and_repaired() {
    let studio = Studio::new();
    studio.assets();
    for entry in std::fs::read_dir(studio.out().join("blobs")).unwrap() {
        let path = entry.unwrap().path();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[16] ^= 1;
        std::fs::write(path, bytes).unwrap();
    }
    let assets = Assets::open(studio.out()).unwrap();
    let fault = assets.get::<Texture>("hull.png").unwrap_err();
    assert_eq!((fault.cause.as_str(), fault.fix.as_str()), ("damaged cooked file", "cook the assets again"));
    assert_eq!(studio.cook().cooked.len(), 3);
    assert_eq!(colour(&assets.get::<Texture>("hull.png").unwrap()), [200, 100, 50, 255]);
}

fn open_read_only(out: &Path) -> Assets {
    let original = out.metadata().unwrap().permissions();
    let mut read_only = original.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(out, read_only).unwrap();
    let opened = Assets::open(out);
    std::fs::set_permissions(out, original).unwrap();
    opened.unwrap()
}

fn install_without_local_files(out: &Path) {
    for name in ["lock", "state.json", ".asset-readers"] {
        std::fs::remove_file(out.join(name)).unwrap();
    }
}

const READER: &str = "ASSETS_TEST_READER";
const READ_ONLY: &str = "ASSETS_TEST_READ_ONLY";

#[test]
fn another_cook_keeps_an_unread_blob_until_the_reader_exits() {
    if let Some(folder) = std::env::var_os(READER) {
        let folder = PathBuf::from(folder);
        let out = folder.join("cooked");
        let read_only = std::env::var_os(READ_ONLY).is_some();
        let assets = if read_only { open_read_only(&out) } else { Assets::open(&out).unwrap() };
        let saved = assets.snapshot();
        drop(assets);
        let sources = folder.join("sources");
        for text in ["n = 22", "n = 333"] {
            std::fs::write(sources.join("later.toml"), text).unwrap();
            let cook = std::process::Command::new(env!("CARGO_BIN_EXE_cook"))
                .arg("--out")
                .arg(&out)
                .arg(&sources)
                .output()
                .unwrap();
            assert!(cook.status.success(), "{cook:?}");
            assert_eq!(Assets::open(&out).unwrap().get::<Text>("later.toml").unwrap().0, text);
        }
        assert_eq!(saved.get::<Text>("later.toml").unwrap().0, "n = 1");
        // Even if the reader exits without running destructors, the next cook can reclaim the blob.
        std::mem::forget(saved);
        return;
    }

    check_reader(false, false);
    check_reader(true, false);
    check_reader(true, true);
}

fn check_reader(read_only: bool, installed: bool) {
    let studio = Studio::new();
    studio.write("later.toml", "n = 1");
    let old = studio.out().join("blobs").join(studio.assets().blob("later.toml").unwrap());
    let files = || std::fs::read_dir(studio.out()).unwrap().count();
    let before = files();
    if installed {
        install_without_local_files(&studio.out());
    }
    let time = SystemTime::now() - Duration::from_secs(7200);
    File::options().write(true).open(&old).unwrap().set_modified(time).unwrap();
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    if read_only {
        command.env(READ_ONLY, "1");
    }
    let reader = command
        .args(["--exact", "another_cook_keeps_an_unread_blob_until_the_reader_exits"])
        .env(READER, studio.folder.path())
        .output()
        .unwrap();
    assert!(reader.status.success(), "{reader:?}");
    assert!(old.is_file());
    let live = Assets::open(studio.out()).unwrap();
    assert!(studio.cook().cooked.is_empty());
    assert!(!old.exists());
    assert_eq!(live.get::<Text>("later.toml").unwrap().0, "n = 333");
    drop(live);
    assert_eq!(files(), before, "neither reader left a marker");
}

#[test]
fn an_installed_folder_opens_read_only() {
    let studio = Studio::new();
    studio.write("later.toml", "n = 1");
    assert!(studio.cook().faults.is_empty());
    let out = studio.out();
    install_without_local_files(&out);
    let saved = open_read_only(&out).snapshot();
    assert_eq!(saved.get::<Text>("later.toml").unwrap().0, "n = 1");
    assert_eq!(std::fs::read_dir(out).unwrap().count(), 2, "only manifest and blobs");
}

#[test]
fn an_unchanged_cook_reclaims_old_installed_blobs_after_readers_close() {
    for reading in [false, true] {
        let studio = Studio { folder: tempfile::tempdir().unwrap() };
        let out = studio.out();
        studio.write("later.toml", "n = 1");
        let old = out.join("blobs").join(studio.assets().blob("later.toml").unwrap());
        studio.write("later.toml", "n = 22");
        assert_eq!(studio.cook().cooked, ["later.toml"]);
        install_without_local_files(&out);
        let time = SystemTime::now() - Duration::from_secs(7200);
        File::options().write(true).open(&old).unwrap().set_modified(time).unwrap();

        // With no local files, a read-only store locks the manifest itself.
        let saved = reading.then(|| open_read_only(&out).snapshot());
        assert!(studio.cook().faults.is_empty());
        assert_eq!(old.exists(), reading);
        if let Some(saved) = saved {
            assert_eq!(saved.get::<Text>("later.toml").unwrap().0, "n = 22");
            drop(saved);
            assert_eq!(studio.cook().unchanged, 1);
            assert!(!old.exists());
        }
    }
}

#[test]
fn cleaning_up_touches_only_what_a_cook_made() {
    let studio = Studio::new();
    studio.assets();
    let old = SystemTime::now() - Duration::from_secs(7200);
    let put = |name: &str| {
        let path = studio.out().join(name);
        std::fs::write(&path, "x").unwrap();
        File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
        path
    };
    let blob = "0123456789abcdef0123456789abcdef";
    let ours = [format!("blobs/{blob}"), format!("blobs/{blob}.12-3.part"), "manifest.json.12-3.part".into()];
    let ours = ours.map(|name| put(&name));
    let others =
        ["blobs/notes.doc", "blobs/mine.part", "blobs/0123", "notes.12-3.part", ".asset-reader.12-3.part"].map(put);
    let used: Vec<PathBuf> =
        std::fs::read_dir(studio.out().join("blobs")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(used.len(), 3 + 2 + 3);
    studio.cook();
    assert!(ours.iter().all(|path| !path.exists()));
    assert!(others.iter().all(|path| path.exists()));
    assert_eq!(std::fs::read_dir(studio.out().join("blobs")).unwrap().count(), 3 + 3);
}

#[test]
fn a_value_in_use_is_shared() {
    let studio = Studio::new();
    studio.image("copy.png", [200, 100, 50, 255]);
    let assets = studio.assets();
    let first = assets.get::<Texture>("hull.png").unwrap();
    assert!(Arc::ptr_eq(&first, &assets.get::<Texture>("hull.png").unwrap()));
    assert!(Arc::ptr_eq(&first, &assets.load::<Texture>("hull.png").wait().unwrap()));
    assert!(Arc::ptr_eq(&first, &assets.get::<Texture>("copy.png").unwrap()), "the same content");
    let memory = Arc::downgrade(&first);
    drop(first);
    // The job of `load` may just be finding out that there is nothing to do.
    let began = Instant::now();
    while memory.upgrade().is_some() {
        assert!(began.elapsed() < Duration::from_secs(10), "nobody keeps it in secret");
        std::thread::yield_now();
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    count: u32,
    mass: f64,
}

static PARTS: Table<Parts> = Table::new("data/parts.toml", "count = 3\nmass = 1.0\n").checked(|parts, problems| {
    problems.range("count", parts.count.into(), 1.0..=9.0);
    problems.range("mass", parts.mass, 0.5..=2.0);
});

/// The next news of a watcher, sorted by path.
fn next(watcher: &Watcher) -> Vec<Change> {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(20) {
        let mut changes = watcher.poll();
        if !changes.is_empty() {
            // The rest of one update is sent within the same moment.
            std::thread::sleep(Duration::from_millis(20));
            changes.extend(watcher.poll());
            changes.sort_by(|a, b| a.path.cmp(&b.path));
            return changes;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no change arrived");
}

fn good(path: &str) -> Change {
    Change { path: path.into(), faults: Vec::new() }
}

fn watch(studio: &Studio, assets: &Assets, tables: Vec<&'static dyn Reload>) -> Watcher {
    Watcher::start(assets.clone(), studio.roots(), studio.out(), studio.folder.path(), tables).unwrap()
}

#[test]
fn a_watched_color_texture_uses_the_edit_effort() {
    let studio = Studio::new();
    studio.write("assets.toml", r#"texture = [{ files = ["hull.png"], compress = "color" }]"#);
    let assets = studio.assets();
    let hull = assets.load::<Texture>("hull.png");
    assert_eq!(hull.wait().unwrap().format, Format::Bc7);
    let watcher = watch(&studio, &assets, vec![]);
    studio.image("hull.png", [1, 2, 3, 255]);
    assert_eq!(next(&watcher), [good("hull.png")]);
    assert_eq!(hull.get().unwrap().rgba(0, 0)[..4], [1, 2, 3, 255]);
    assert!(cook_for_edit(&studio.roots(), &studio.out()).unwrap().cooked.is_empty());
    assert_eq!(studio.cook().cooked, ["hull.png"]);
}

#[test]
fn images_change_while_the_game_runs() {
    let studio = Studio::new();
    let assets = studio.assets();
    let hull = assets.load::<Texture>("hull.png");
    hull.wait().unwrap();
    let watcher = watch(&studio, &assets, vec![]);

    studio.image("hull.png", [1, 2, 3, 255]);
    assert_eq!(next(&watcher), [good("hull.png")]);
    assert_eq!((colour(&hull.get().unwrap()), hull.version()), ([1, 2, 3, 255], 2));

    // An image that is gone for a while keeps its last version, and the news
    // says when it is back.
    let path = studio.sources().join("hull.png");
    let bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    let changes = next(&watcher);
    assert_eq!((changes[0].path.as_str(), changes[0].faults[0].cause.as_str()), ("hull.png", "no such asset"));
    assert!(hull.fault().is_some() && hull.get().is_some());
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(next(&watcher), [good("hull.png")]);
    assert!(hull.fault().is_none());
    assert_eq!(hull.version(), 2, "nothing to upload again");

    // A damaged one is a problem of the source, which has its end too.
    studio.write("hull.png", "damaged");
    let changes = next(&watcher);
    assert_eq!((changes.len(), changes[0].path.as_str(), changes[0].faults.len()), (1, "", 1));
    studio.image("hull.png", [1, 2, 3, 255]);
    assert_eq!(next(&watcher), [good("")]);
}

#[test]
fn tables_change_while_the_game_runs() {
    let studio = Studio::new();
    let file: &Path = &studio.folder.path().join(PARTS.path());
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "count = 3\nmass = 1.0\n").unwrap();
    let assets = studio.assets();
    let watcher = watch(&studio, &assets, vec![&PARTS]);

    std::fs::write(file, "# More\ncount = 5\nmass = 1.5\n").unwrap();
    assert_eq!(next(&watcher), [good("data/parts.toml")]);
    assert_eq!((PARTS.get().count, PARTS.get().mass), (5, 1.5));

    // Every problem at once, and the old table stays.
    std::fs::write(file, "count = 20\n\nmass = 0\n").unwrap();
    let faults: Vec<String> = next(&watcher)[0].faults.iter().map(ToString::to_string).collect();
    assert_eq!(faults[0], "data/parts.toml:1: 20 is out of range (fix: use 1 to 9)");
    assert_eq!(faults[1], "data/parts.toml:3: 0 is out of range (fix: use 0.5 to 2)");
    assert_eq!(PARTS.get().count, 5);

    // The text that is in use comes back.
    std::fs::write(file, "# More\ncount = 5\nmass = 1.5\n").unwrap();
    assert_eq!(next(&watcher), [good("data/parts.toml")]);
}

#[test]
fn texts_are_in_the_pack() {
    let studio = Studio::new();
    studio.write("scenes/level.toml", "[entities.one]\n");
    let assets = studio.assets();
    assert_eq!(assets.list(Kind::Text, ""), ["scenes/level.toml"]);
    let pack = studio.out().join("game.pack");
    agentengine_assets::write_pack(&studio.out(), &pack).unwrap();
    let text = Assets::open(&pack).unwrap().get::<Text>("scenes/level.toml").unwrap();
    assert_eq!(text.0, "[entities.one]\n");
}
