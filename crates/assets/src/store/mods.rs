//! The same ACP1 layout, with a stricter reader for files supplied by players.
//! Check the index, extents and total expanded size before decompressing even the first asset.
use super::{MAGIC, Place, Store, hash, lock, manifest_text};
use crate::figure::{Interpolation, Path as Property};
use crate::{Asset, Assets, Codec, Echo, Entry, Kind, Manifest, Model, Numbers, Sound, Texture, blob};
use agentengine_core::{Fault, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

const LIMIT: usize = 512 << 20;
const INDEX: usize = 4 << 20;
const HEADER: usize = 8 << 20;
const TEXT: usize = 16 << 20;
const SIDE: u32 = 8192;
const TRIANGLES: u64 = 2_000_000;
/// Of nodes and of surfaces in one model. A game names, places and draws each of them.
const PARTS: usize = 8192;
/// Surfaces in one model, counted again for each node that shows or bends them.
const SHOWN: usize = 65_536;
/// What a game may keep for one of those.
const SHOWN_BYTES: usize = 512;
/// What a game keeps of a vertex for each node that shows it: 72 bytes for the shape and 48 for eight joints.
const VERTEX: usize = 120;
/// What it keeps of a vertex for each morph target, and the size of an empty list of them.
const OFFSET: usize = 24;
/// Of nodes in a model that moves, of animations and of meshes with morph targets. Fitting the clips of one figure to
/// another compares all bones with each other, and what is above them.
const RIG: usize = 1024;
/// Seconds of all animations of one model. To fit them to another figure a game makes `RATE` keys for each second.
const SECONDS: f64 = 1200.;
const RATE: f64 = 30.;
/// Steps for all those keys: one for each channel, and those from each node up to the top.
const STEPS: f64 = 134_217_728.;
/// What a font takes beside its file: its tables again, and pages for its letters.
const LETTERS: usize = 4 << 20;
/// Bytes in a name inside a model.
const NAME: usize = 256;
/// Objects in the description of one asset. The largest of them takes fewer bytes than `OBJECT`.
const OBJECTS: usize = 131_072;
const OBJECT: usize = 256;

fn bad(why: impl Into<String>) -> Fault {
    Fault::new(why).fix("correct the source and pack the mod again")
}

/// `files` has what each file takes. The largest are the ones to change.
fn too_large(files: &BTreeMap<&str, usize>) -> Fault {
    let mut largest: Vec<_> = files.iter().filter(|(_, size)| **size > 0).collect();
    largest.sort_by_key(|(_, size)| std::cmp::Reverse(**size));
    let names: Vec<_> =
        largest.iter().take(3).map(|(name, size)| format!("`{name}` {:.1} MiB", **size as f64 / 1048576.)).collect();
    let names = if names.is_empty() { String::new() } else { format!(". The largest are {}", names.join(", ")) };
    Fault::new(format!("the mod needs more than 512 MiB, packed or expanded{names}"))
        .fix("shorten sounds or lower their sample rate, make pictures smaller or compress them, and simplify models")
}

impl Assets {
    /// Pack a freshly cooked **authoring** folder. All sounds are stored as PCM, so installed
    /// mods need neither a stream decoder nor a second, unbounded expansion step.
    pub fn pack_mod(folder: &Path) -> Result<Vec<u8>> {
        let _lock = lock(folder)?;
        let store = Store::open(folder)?;
        let mut manifest = store.manifest.clone();
        let mut blobs = BTreeMap::new();
        let mut left = LIMIT;
        let mut files: BTreeMap<&str, usize> =
            store.manifest.assets.iter().map(|(path, entry)| (&**path, entry.bytes as usize)).collect();
        for (path, entry) in &mut manifest.assets {
            if !super::is_blob(&entry.blob) || entry.bytes > LIMIT as u64 {
                return Err(bad("invalid cooked blob").at(path, 0));
            }
            let mut bytes = store.read(entry)?;
            if entry.kind == Kind::Sound {
                let sound = Sound::decode(path, &bytes).map_err(|f| f.at(path, 0))?;
                let size = sound_bytes(&sound).map_err(|f| f.at(path, 0))?;
                if sound.codec != Codec::Pcm16 {
                    let mut pcm = Vec::with_capacity(size);
                    for block in sound.stream()? {
                        let samples = block?;
                        if samples.len() > (size - pcm.len()) / 2 {
                            return Err(bad("too many sound samples").at(path, 0));
                        }
                        pcm.extend(samples.into_iter().flat_map(i16::to_le_bytes));
                    }
                    if pcm.len() != size {
                        return Err(bad("too few sound samples").at(path, 0));
                    }
                    let mut header = sound;
                    header.codec = Codec::Pcm16;
                    bytes = blob::pack(&header, pcm)?;
                    entry.blob = hash(&bytes);
                    entry.bytes = bytes.len() as u64;
                }
            }
            if !blobs.contains_key(&entry.blob) {
                files.insert(store.manifest.assets.get_key_value(path).map_or("", |(path, _)| path), bytes.len());
                left = left.checked_sub(bytes.len()).ok_or_else(|| too_large(&files))?;
                blobs.insert(entry.blob.clone(), bytes);
            }
        }
        let index = manifest_text(&manifest)?;
        if index.len() > INDEX || index.len() + 12 > left {
            return Err(too_large(&files));
        }
        let mut out = Vec::with_capacity(LIMIT - left + 12 + index.len());
        begin_pack(&mut out, &index);
        for bytes in blobs.into_values() {
            out.extend_from_slice(&bytes);
        }
        Ok(out)
    }

    /// The same for a mod without any files.
    pub fn pack_empty_mod() -> Result<Vec<u8>> {
        let mut out = Vec::new();
        begin_pack(&mut out, &manifest_text(&Manifest::default())?);
        Ok(out)
    }

    /// Validate all bytes of an installed mod and keep an immutable snapshot. No paths in
    /// the manifest are opened on disk. `allowance` is the remaining expanded byte budget.
    pub fn from_mod_pack(bytes: Vec<u8>, allowance: &mut usize) -> Result<Self> {
        // A fault can quote names of a stranger, and goes to a terminal or a page.
        read_pack(bytes, allowance).map_err(|mut fault| {
            for text in [&mut fault.file, &mut fault.cause, &mut fault.fix] {
                *text = shown(text).replace('\n', " ");
            }
            fault
        })
    }

    /// The name in `shaders/NAME.wgsl`, the only form in which a mod brings a surface function.
    pub fn surface_name(path: &str) -> Option<&str> {
        path.strip_prefix("shaders/")?.strip_suffix(".wgsl").filter(|name| !name.contains('/'))
    }

    /// Check an asset-relative name before staging authoring files or reading a packed index.
    pub fn check_mod_path(path: &str) -> Result<()> {
        visible(path)?;
        if path.len() > 512 || path.split('/').count() > 16 {
            return Err(bad("the path of an asset may have at most 512 bytes and 16 parts").at(path, 0));
        }
        for (depth, part) in path.split('/').enumerate() {
            if let Some(why) = wrong(part, depth == 0) {
                return Err(Fault::new(format!("`{part}` in the path {why}"))
                    .fix("rename this file or folder, and what refers to it")
                    .at(path, 0));
            }
        }
        if Self::surface_name(path).is_some() {
            return Ok(());
        }
        let file = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
        if matches!(
            file.as_str(),
            "mod.toml" | "cargo.toml" | "rust-toolchain.toml" | "mod-api.json" | "manifest.json" | "package.json"
        ) || matches!(
            file.rsplit_once('.').map(|(_, ending)| ending),
            Some(
                "svg" | "motion" | "echo" | "wgsl" | "glsl" | "spv" | "ttc" | "woff" | "woff2" | "wasm" | "pem" | "key"
            )
        ) {
            let cause = "manifests, keys, code, shaders, SVG, .motion, .echo and fonts other than TTF and OTF are not \
                mod assets";
            let fault = match file.rsplit_once('.') {
                Some((_, "echo")) => bad(cause).fix("bring the recording as echo/NAME.wav"),
                Some((_, "motion")) => bad(cause).fix("remove it, a mod cannot bring one"),
                Some((_, "wgsl")) => Fault::new("a mod has surface functions only as shaders/NAME.wgsl")
                    .fix("move it there, or remove it"),
                _ => bad(cause),
            };
            return Err(fault.at(path, 0));
        }
        Ok(())
    }
}

/// What is wrong with a file or folder in the path of an asset, if anything.
fn wrong(part: &str, top: bool) -> Option<&'static str> {
    let lower = part.to_ascii_lowercase();
    let device = lower.split('.').next().unwrap_or("");
    let port = device.strip_prefix("com").or(device.strip_prefix("lpt"));
    Some(match part {
        "" => "is empty",
        _ if part.starts_with('.') => "begins with a dot",
        _ if part.ends_with([' ', '.']) => "ends with a space or a dot",
        _ if part.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) => r#"has one of \ : * ? " < > |"#,
        _ if top && matches!(&*lower, "src" | "target" | "build" | "keys" | "assets") => {
            "is no folder for assets at the top of a mod"
        }
        _ if matches!(device, "con" | "prn" | "aux" | "nul")
            || matches!(port.map(str::as_bytes), Some([b'1'..=b'9'])) =>
        {
            "is a name that Windows keeps for devices"
        }
        _ => return None,
    })
}

fn visible(path: &str) -> Result<()> {
    let Some(c) = path.chars().find(|c| hidden(*c)) else { return Ok(()) };
    let seen: String = path.chars().filter(|c| !hidden(*c)).collect();
    Err(Fault::new(format!("the name `{seen}` has the hidden character U+{:04X}", c as u32))
        .fix("give the file a name without it"))
}

/// The path of a model and the name of a picture inside it. That is no file, so it can have any name.
fn picture_inside(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.match_indices('#').map(|(at, _)| (&path[..at], &path[at + 1..]));
    parts.find(|(model, _)| model.ends_with(".glb") || model.ends_with(".gltf"))
}

fn begin_pack(out: &mut Vec<u8>, index: &[u8]) {
    out.extend(MAGIC);
    out.extend((index.len() as u64).to_le_bytes());
    out.extend(index);
}

fn read_pack(bytes: Vec<u8>, allowance: &mut usize) -> Result<Assets> {
    if bytes.len() > LIMIT {
        return Err(too_large(&BTreeMap::new()));
    }
    let head = bytes.strip_prefix(MAGIC).and_then(|rest| rest.split_first_chunk::<8>());
    let (len, rest) = head.ok_or_else(|| bad("missing ACP1 mod assets"))?;
    let len = usize::try_from(u64::from_le_bytes(*len)).ok().filter(|&n| n <= INDEX);
    let index = len.and_then(|n| rest.get(..n)).ok_or_else(|| bad("invalid length of the mod index"))?;
    let manifest: Manifest = serde_json::from_slice(index).map_err(|e| bad(format!("invalid mod index: {e}")))?;
    // Also rejects repeated JSON keys, ignored fields and alternate spellings of an entry.
    if manifest.assets.len() > 32_768 || manifest_text(&manifest)? != index {
        return Err(bad("expected one canonical mod index with at most 32768 entries"));
    }
    let mut names = BTreeSet::new();
    let mut unique = BTreeMap::new();
    for (path, entry) in &manifest.assets {
        let named = |f: Fault| f.at(path, 0);
        validate_path(path, entry.kind)?;
        if !names.insert(path.to_lowercase()) {
            return Err(named(bad("two assets have the same name ignoring case")));
        }
        if !super::is_blob(&entry.blob) || entry.bytes == 0 || entry.bytes > LIMIT as u64 {
            return Err(named(bad("invalid blob name or size")));
        }
        if !entry.shaders.is_empty() {
            return Err(named(bad("mods cannot provide shaders")));
        }
        for image in &entry.uses {
            if !manifest.assets.get(image).is_some_and(|e| e.kind == Kind::Texture) {
                return Err(named(bad(format!("missing image `{image}`"))));
            }
        }
        let (first, name, count) = unique.entry(&entry.blob).or_insert((entry, path, 0usize));
        if first.bytes != entry.bytes || first.kind != entry.kind {
            return Err(named(bad("aliases disagree about the kind or size of a blob")));
        }
        // Decode once, under the stricter name if a table also serves as a height image.
        if entry.kind == Kind::Numbers && path.ends_with(".png") {
            *name = path;
        }
        *count += 1;
    }
    let mut start = 12 + index.len();
    let mut needed = start;
    let mut files = BTreeMap::new();
    let mut ranges = BTreeMap::new();
    let mut work = Vec::new();
    for (key, (entry, path, count)) in unique {
        let end = start + entry.bytes as usize;
        let data = bytes.get(start..end).ok_or_else(|| bad("truncated mod asset").at(path, 0))?;
        if hash(data) != *key {
            return Err(bad("damaged mod asset").at(path, 0));
        }
        let frame = data.strip_prefix(b"ACB1").ok_or_else(|| bad("missing ACB1 header").at(path, 0))?;
        let size = zstd::bulk::Decompressor::upper_bound(frame)
            .filter(|&n| (4..=LIMIT).contains(&n) && (entry.kind != Kind::Text || n <= TEXT + 8))
            .filter(|&n| entry.kind != Kind::Echo || n <= Echo::MAX_BYTES)
            .filter(|_| zstd::zstd_safe::find_frame_compressed_size(frame) == Ok(frame.len()))
            .ok_or_else(|| bad("invalid or oversized compressed asset").at(path, 0))?;
        // An alias may be read as another scene or uploaded as another image.
        needed += size * count;
        files.insert(&**path, size * count);
        ranges.insert(key.clone(), start..end);
        work.push((path, entry, data, size, count));
        start = end;
    }
    if start != bytes.len() {
        return Err(bad("extra bytes after the last mod asset"));
    }
    let budget = (*allowance).min(LIMIT);
    let mut left = budget.checked_sub(needed).ok_or_else(|| too_large(&files))?;
    // The largest first, so that a fault about the budget knows all that they take.
    work.sort_by_key(|(.., size, count)| std::cmp::Reverse(size * count));
    for (path, entry, data, size, count) in work {
        let mut charge = |n: usize| {
            let n = n.saturating_mul(count);
            let own = files.entry(path).or_default();
            *own = own.saturating_add(n);
            left = left.checked_sub(n).ok_or_else(|| too_large(&files))?;
            Ok(())
        };
        check_asset(path, entry, data, size, &mut charge).map_err(|mut f| {
            if f.fix.is_empty() {
                f.fix = "correct the source and pack the mod again".into();
            }
            f.at(path, 0)
        })?;
    }
    *allowance -= budget - left;
    Ok(Assets::new(Path::new(""), Store::new(manifest, Place::Mod(bytes, ranges))))
}

/// Whether a reader cannot see this character, or it changes how those around it are shown: control characters, marks
/// without a width or for the direction, and letters that are drawn as nothing.
pub fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Words of a stranger without their [`hidden`] characters, for a page or a fault. Lines stay lines.
pub fn shown(text: &str) -> String {
    text.chars().filter(|c| *c == '\n' || !hidden(*c)).collect()
}

fn validate_path(path: &str, kind: Kind) -> Result<()> {
    let inside = picture_inside(path).filter(|_| kind == Kind::Texture);
    visible(path)?;
    Assets::check_mod_path(inside.map_or(path, |(model, _)| model))?;
    if inside.is_some_and(|(_, image)| image.is_empty() || path.len() > 512) {
        return Err(bad("a picture in a model needs a name, with the path of the model at most 512 bytes").at(path, 0));
    }
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    let allowed = match kind {
        Kind::Text => matches!(ext, "toml" | "json" | "tmj" | "tsj" | "csv" | "txt" | "wgsl"),
        Kind::Model => matches!(ext, "glb" | "gltf"),
        Kind::Numbers => matches!(ext, "npy" | "cube") || path.starts_with("heights/") && ext == "png",
        Kind::Echo => ext == "wav" && path.starts_with("echo/"),
        Kind::Sound => matches!(ext, "qoa" | "ogg") || ext == "wav" && !path.starts_with("echo/"),
        Kind::Font => matches!(ext, "ttf" | "otf"),
        Kind::Texture => inside.is_some() || matches!(ext, "png" | "jpeg" | "jpg" | "webp" | "dds" | "atlas" | "array"),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(bad(format!("unsupported mod asset or wrong extension for {kind:?}")).at(path, 0))
    }
}

fn sound_bytes(sound: &Sound) -> Result<usize> {
    if !(1..=2).contains(&sound.channels)
        || !(1..=192_000).contains(&sound.rate)
        || sound.frames == 0
        || u64::from(sound.frames) > u64::from(sound.rate) * 600
    {
        return Err(bad("a mod sound needs one or two channels, at most 192000 Hz and at most 10 minutes"));
    }
    Ok(sound.frames as usize * sound.channels as usize * 2)
}

/// `charge` takes what the values need in memory before any of them is read. The shortest element of a list is `""` with
/// a comma, for 24 bytes, and objects are counted by themselves, because all their fields can be left out.
fn metadata<T>(header: &[u8], charge: &mut dyn FnMut(usize) -> Result<()>) -> Result<T>
where
    T: serde::de::DeserializeOwned + serde::Serialize,
{
    let objects = header.iter().filter(|byte| **byte == b'{').count();
    if objects > OBJECTS {
        return Err(bad(format!("the description of an asset may have at most {OBJECTS} parts")));
    }
    charge(header.len() * 8 + objects * OBJECT)?;
    let malformed = |e| bad(format!("invalid asset metadata: {e}"));
    let parsed: T = serde_json::from_slice(header).map_err(malformed)?;
    if serde_json::to_vec(&parsed).map_err(malformed)? != header {
        return Err(bad("unexpected fields or non-canonical asset metadata"));
    }
    Ok(parsed)
}

/// No format-specific decoder gets a length until the frame, metadata and individual bounds agree.
/// `charge` takes what a game needs beyond the expanded bytes.
fn check_asset(
    path: &str,
    entry: &Entry,
    bytes: &[u8],
    size: usize,
    charge: &mut dyn FnMut(usize) -> Result<()>,
) -> Result<()> {
    if entry.kind == Kind::Echo {
        // Its decoder is strict for the files of a game too: one frame, at most six seconds and no value out of range.
        return match Echo::decode(path, bytes)?.source {
            crate::echo::Source::Recording(_) => Ok(()),
            crate::echo::Source::Baked(_) => Err(bad("the echo of a room in a mod has to be a recording")),
        };
    }
    let mut frame = zstd::stream::read::Decoder::with_buffer(&bytes[4..])?;
    frame.window_log_max(27)?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(size).map_err(|_| bad(format!("no memory for the {size} bytes of the asset")))?;
    frame.by_ref().take(size as u64).read_to_end(&mut raw)?;
    if raw.len() != size || frame.read(&mut [0])? != 0 {
        return Err(bad("compressed asset length does not match its header"));
    }
    let (part, len) = raw.split_last_chunk::<4>().ok_or_else(|| bad("missing asset header"))?;
    let len = u32::from_le_bytes(*len) as usize;
    let at = part.len().checked_sub(len).filter(|_| len <= HEADER).ok_or_else(|| bad("invalid asset header length"))?;
    let (data, header) = part.split_at(at);
    match entry.kind {
        Kind::Text => {
            if header != b"null" || std::str::from_utf8(data).is_err() {
                return Err(bad("invalid UTF-8 text asset"));
            }
        }
        // Whoever shows the font reads its outlines and rules, with limits of its own.
        Kind::Font => {
            if header != b"null" {
                return Err(bad("unexpected description of a font"));
            }
            crate::font::check(data)?;
            charge(data.len() + LETTERS)?;
        }
        Kind::Sound => {
            let sound: Sound = metadata(header, charge)?;
            if sound.codec != Codec::Pcm16
                || sound_bytes(&sound)? != data.len()
                || sound.looped.is_some_and(|[a, b]| a >= b || b > sound.frames)
            {
                return Err(bad("expected a cooked PCM sound with matching samples and loop"));
            }
            // A game keeps stereo f32 frames, even of a mono sound, and lets go of the samples once it has made them.
            charge(sound.frames as usize * size_of::<[f32; 2]>() - data.len())?;
        }
        Kind::Texture => {
            let image: Texture = metadata(header, charge)?;
            if !(1..=SIDE).contains(&image.width)
                || !(1..=SIDE).contains(&image.height)
                || !(1..=2048).contains(&image.layers)
                || !(1..=1 + image.width.max(image.height).ilog2()).contains(&image.levels)
            {
                return Err(bad(
                    "a mod picture may have at most 8192 texels along each side, 2048 layers and a valid mip chain",
                ));
            }
            let side = image.format.block();
            if !image.width.is_multiple_of(side) || !image.height.is_multiple_of(side) {
                return Err(bad(format!("a picture in blocks needs sides that {side} divides")));
            }
            let rgba: usize = (0..image.levels)
                .map(|level| {
                    let (w, h) = image.level_size(level);
                    w as usize * h as usize * 4 * image.layers as usize
                })
                .sum();
            if rgba > LIMIT {
                return Err(bad("a mod picture may have at most 512 MiB of unpacked texels in all layers and levels"));
            }
            let size = (0..image.levels)
                .map(|level| {
                    let (w, h) = image.level_size(level);
                    image.format.size(w, h) * image.layers as usize
                })
                .sum::<usize>();
            if size != data.len() {
                return Err(bad("the picture's size does not match its pixels"));
            }
            if image.format.is_astc() {
                crate::astc::check(image.format, data)?;
            }
            for (name, region) in &image.regions {
                let inside = |from: i64, size: i64, side: u32| {
                    from >= 0 && size > 0 && from.checked_add(size).is_some_and(|end| end <= i64::from(side))
                };
                let (from, size) = (region.rect.position, region.rect.size);
                if region.layer >= image.layers
                    || !inside(from.x(), size.x(), image.width)
                    || !inside(from.y(), size.y(), image.height)
                {
                    return Err(bad(format!("region `{name}` lies outside the picture")));
                }
            }
            // Desktop cards read BC blocks as they are. Most of them cannot read ASTC and get all texels.
            if image.format.is_astc() {
                charge(rgba.saturating_sub(data.len()))?;
            }
        }
        Kind::Numbers => {
            let numbers: Numbers = metadata(header, charge)?;
            if path.ends_with(".png") && numbers.shape.iter().any(|&d| d > SIDE as usize) {
                return Err(bad("a mod height image may have at most 8192 texels along each side"));
            }
            let n = numbers.shape.iter().try_fold(4usize, |n, &d| n.checked_mul(d));
            if numbers.shape.is_empty()
                || numbers.shape.len() > 16
                || numbers.shape.contains(&0)
                || n != Some(data.len())
                || numbers.kind == crate::NumberType::F32
                    && data.as_chunks::<4>().0.iter().any(|v| !f32::from_le_bytes(*v).is_finite())
            {
                return Err(bad("invalid shape, size or non-finite value in a mod table"));
            }
        }
        Kind::Model => {
            let mut model: Model = metadata(header, charge)?;
            raw.truncate(at);
            model.data = raw;
            check_model(&model, charge)?;
        }
        _ => return Err(bad("unsupported kind of mod asset")),
    }
    Ok(())
}

#[derive(Default)]
struct Geometry {
    indices: u64,
    vertices: u64,
    lods: u64,
}

impl Geometry {
    fn add(&mut self, mesh: &Self) -> Result<()> {
        self.indices += mesh.indices;
        self.vertices += mesh.vertices;
        self.lods += mesh.lods;
        if self.indices > 3 * TRIANGLES || self.vertices > 3 * TRIANGLES || self.lods > 9 * TRIANGLES {
            return Err(bad("a mod model may have at most 2 million triangles"));
        }
        Ok(())
    }
}

fn check_model(model: &Model, charge: &mut dyn FnMut(usize) -> Result<()>) -> Result<()> {
    if u64::from(model.indices) > 12 * TRIANGLES || u64::from(model.vertices) > 3 * TRIANGLES {
        return Err(bad("a mod model may have at most 2 million triangles"));
    }
    if model.materials.iter().any(|m| m.shader.is_some()) {
        return Err(bad("a mod model cannot select a shader"));
    }
    let surfaces = model.meshes.iter().map(|mesh| mesh.surfaces.len()).sum::<usize>();
    if model.nodes.len() > PARTS || surfaces > PARTS {
        return Err(bad(format!("a mod model may have at most {PARTS} nodes and {PARTS} surfaces")));
    }
    // A surface without corners costs nothing below, but a game goes through all of them for each node.
    let bent = model.skins.iter().flat_map(|skin| &skin.nodes).filter_map(|node| model.nodes.get(*node as usize));
    let mut pairs = 0;
    for mesh in model.nodes.iter().chain(bent).filter_map(|node| node.mesh) {
        pairs += model.meshes.get(mesh as usize).ok_or_else(|| bad("missing mesh for a node"))?.surfaces.len();
        if pairs > SHOWN {
            return Err(bad(format!("the nodes of a mod model may show at most {SHOWN} surfaces")));
        }
    }
    if (!model.skins.is_empty() || !model.animations.is_empty()) && model.nodes.len() > RIG {
        return Err(Fault::new(format!(
            "a mod model with a skin or an animation may have at most {RIG} nodes, not {}",
            model.nodes.len()
        ))
        .fix("split it: export what moves as one model and the rest as others, or join parts that move together"));
    }
    let morphs: BTreeSet<u32> = model.morphs.iter().map(|morph| morph.mesh).collect();
    let targets = model.morphs.iter().map(|morph| morph.names.len()).sum::<usize>();
    if morphs.len() != model.morphs.len() || morphs.len() > RIG || targets > 4 * RIG || model.animations.len() > RIG {
        return Err(bad(format!(
            "a mod model may have at most {RIG} animations, {RIG} meshes with morph targets and {} of those, \
             in one list for each mesh",
            4 * RIG
        )));
    }
    // Each of those surfaces has a list for each target of the model, even if it is empty.
    charge(pairs * (SHOWN_BYTES + targets * OFFSET))?;
    let names = model.nodes.iter().map(|node| &node.name).chain(model.animations.iter().map(|a| &a.name));
    if names.chain(model.morphs.iter().flat_map(|morph| &morph.names)).any(|name| name.len() > NAME) {
        return Err(bad(format!("a name in a mod model may have at most {NAME} bytes")));
    }
    // A mesh is stored once but copied into a solid or a picture for each visible node.
    // Sum its surfaces once, even when many nodes point to it.
    let mut stored = Geometry::default();
    let mut sizes = Vec::with_capacity(model.meshes.len());
    for mesh in &model.meshes {
        let mut size = Geometry::default();
        for surface in &mesh.surfaces {
            let mut largest = surface.indices;
            for level in &surface.lods {
                largest = largest.max(level.indices);
                size.lods += u64::from(level.indices);
            }
            size.indices += u64::from(largest);
            size.vertices += u64::from(surface.vertices);
        }
        stored.add(&size)?;
        sizes.push(size);
    }
    let mut shown = Geometry::default();
    let targets = model.targets();
    for mesh in model.nodes.iter().filter(|node| node.visible).filter_map(|node| node.mesh) {
        let size = sizes.get(mesh as usize).ok_or_else(|| bad("missing mesh for a visible node"))?;
        shown.add(size)?;
        let own = targets.get(&mesh).map_or(0, |(_, count)| *count);
        charge(size.vertices as usize * (VERTEX + own * OFFSET))?;
    }
    // The geometry checker visits the vertices once for each skinned node. Bound that work too.
    let mut visits = 0u64;
    for &node in model.skins.iter().flat_map(|s| &s.nodes) {
        let size = model.nodes.get(node as usize).and_then(|n| n.mesh).and_then(|id| sizes.get(id as usize));
        visits += size.ok_or_else(|| bad("missing mesh for a skinned node"))?.vertices;
        if visits > 3 * TRIANGLES {
            return Err(bad("too many skinned vertices in a mod model"));
        }
    }
    model.check_geometry()?;
    let keys = model.keys();
    if !keys.iter().all(|key| key.is_finite()) {
        return Err(bad("non-finite animation key in a mod model"));
    }
    // The steps from each node up to the top, with itself. A parent comes first.
    let mut ways = Vec::<u32>::with_capacity(model.nodes.len());
    for node in &model.nodes {
        ways.push(1 + node.parent.map_or(0, |parent| ways[parent as usize]));
    }
    let ways: f64 = ways.into_iter().map(f64::from).sum();
    let (mut seconds, mut steps, mut frames) = (0., 0., 0.);
    for animation in &model.animations {
        let (mut from, mut to) = (f64::INFINITY, f64::from(animation.length));
        let mut moved = BTreeSet::new();
        for channel in &animation.channels {
            if !moved.insert((channel.node, channel.path)) {
                return Err(bad(format!("animation {} moves the same part of a node twice", animation.name)));
            }
            let [first, last] = [0, channel.count - 1].map(|i| f64::from(keys[(channel.times + i) as usize]));
            (from, to) = (from.min(first), to.max(last));
            let width = match channel.path {
                Property::Rotation => 4,
                Property::Translation | Property::Scale => 3,
                Property::Weights => {
                    let mesh = model.nodes[channel.node as usize].mesh;
                    mesh.and_then(|mesh| targets.get(&mesh)).map_or(0, |(_, count)| *count)
                }
            };
            let parts = if channel.interpolation == Interpolation::Cubic { 3 } else { 1 };
            // Channels can share their keys in the file, but not in a clip.
            charge((channel.count as usize).saturating_mul(4 * (1 + width * parts)))?;
        }
        let length = if from < to { to - from } else { 0. };
        seconds += length;
        frames += length * RATE + 2.;
        steps += (length * RATE + 2.) * (ways + animation.channels.len() as f64);
    }
    if seconds > SECONDS || steps > STEPS {
        return Err(Fault::new(format!(
            "the animations of a mod model may last {} minutes together, and less with hundreds of nodes in a chain. \
             These last {seconds:.0} seconds",
            SECONDS / 60.
        ))
        .fix("split the animations over several models, or shorten the chains of nodes"));
    }
    // A clip that is fitted to another figure has a turn for each bone and frame. This also bounds what many models take.
    charge(frames as usize * model.nodes.len() * size_of::<[f32; 4]>())?;
    Ok(())
}

impl Assets {
    /// Bound a source before the authoring cooker sees it. The companion callback can read
    /// only other staged mod files, never arbitrary paths named in a model.
    pub fn mod_source_size(path: &str, bytes: &[u8], companion: impl Fn(&str) -> Option<Vec<u8>>) -> Result<usize> {
        let ext = path.rsplit('.').next().unwrap_or("");
        let picture = |w: u32, h: u32| {
            if !(1..=SIDE).contains(&w) || !(1..=SIDE).contains(&h) {
                return Err(bad("a mod picture must fit in 8192 by 8192 texels"));
            }
            Ok(w as usize * h as usize * 4)
        };
        let size = |bytes: &[u8]| {
            let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
            let (w, h) = reader.into_dimensions().map_err(|e| bad(e.to_string()))?;
            picture(w, h)
        };
        match ext {
            "png" | "jpg" | "jpeg" | "webp" => size(bytes),
            "dds" => {
                let word = |at: usize| {
                    bytes
                        .get(at..)
                        .and_then(|data| data.first_chunk::<4>())
                        .map(|b| u32::from_le_bytes(*b))
                        .ok_or_else(|| bad("short DDS header"))
                };
                picture(word(16)?, word(12)?)
            }
            "wav" if path.starts_with("echo/") => {
                if bytes.len() > crate::echo::MAX_WAV {
                    return Err(bad("the recording of a room exceeds 16 MiB"));
                }
                Ok(Echo::MAX_BYTES)
            }
            "wav" | "qoa" | "ogg" => crate::sound::mod_size(ext, bytes),
            "glb" | "gltf" => crate::gltf::mod_size(path, bytes, &companion, size),
            "toml" | "json" | "tmj" | "tsj" | "csv" | "txt" | "wgsl" if bytes.len() > TEXT => {
                Err(bad("a mod text exceeds 16 MiB"))
            }
            _ => Ok(bytes.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Format, Text};
    use serde_json::json;

    fn entry(kind: Kind, bytes: &[u8]) -> Entry {
        Entry { kind, blob: hash(bytes), bytes: bytes.len() as u64, uses: Vec::new(), shaders: Vec::new() }
    }

    fn pack(index: &[u8], bytes: &[u8]) -> Vec<u8> {
        [MAGIC.as_slice(), &(index.len() as u64).to_le_bytes(), index, bytes].concat()
    }

    fn one(name: &str, kind: Kind, data: &[u8]) -> Vec<u8> {
        let assets = [(name.into(), entry(kind, data))].into();
        pack(&manifest_text(&Manifest { assets }).unwrap(), data)
    }

    fn read(bytes: Vec<u8>) -> Result<Assets> {
        let mut remaining = LIMIT;
        Assets::from_mod_pack(bytes, &mut remaining)
    }

    fn problem(bytes: Vec<u8>) -> Fault {
        let fault = read(bytes).err().expect("expected a bad pack");
        assert!(!fault.fix.is_empty(), "{fault}");
        fault
    }

    #[test]
    fn strict_indexes_and_immutable_asset_bytes() -> Result<()> {
        let data = blob::pack(&(), b"hello".to_vec())?;
        let bytes = one("dialog.txt", Kind::Text, &data);
        let layer = read(bytes.clone())?;
        assert_eq!(layer.get::<Text>("dialog.txt")?.0, "hello");
        assert!(layer.refresh().is_err());
        assert_eq!(layer.get::<Text>("dialog.txt")?.0, "hello");
        for len in 0..bytes.len() {
            problem(bytes[..len].to_vec());
        }
        let mut broken = bytes.clone();
        *broken.last_mut().unwrap() ^= 1;
        assert_eq!(problem(broken).file, "dialog.txt");
        let mut broken = bytes.clone();
        broken.push(0);
        problem(broken);
        let mut broken = bytes;
        broken[4..12].copy_from_slice(&u64::MAX.to_le_bytes());
        problem(broken);
        for index in [r#"{"assets":{},"assets":{}}"#, r#"{"assets":{},"more":1}"#, r#"{"assets":{}}"#] {
            problem(pack(index.as_bytes(), &[]));
        }
        for n in 0..5 {
            let mut e = entry(Kind::Text, &data);
            match n {
                0 => e.bytes = u64::MAX,
                1 => e.bytes = 0,
                2 => e.blob = "../x".into(),
                3 => e.uses.push("absent.png".into()),
                _ => e.shaders.push("other".into()),
            }
            let index = manifest_text(&Manifest { assets: [("a.txt".into(), e)].into() })?;
            assert_eq!(problem(pack(&index, &data)).file, "a.txt");
        }
        Ok(())
    }

    #[test]
    fn expansion_is_charged_for_each_alias_before_use() -> Result<()> {
        let data = blob::pack(&(), vec![b'x'; 8192])?;
        let a = entry(Kind::Text, &data);
        let b = a.clone();
        let manifest = Manifest { assets: [("a.txt".into(), a), ("b.txt".into(), b)].into() };
        let index = manifest_text(&manifest)?;
        let bytes = pack(&index, &data);
        let required = 12 + index.len() + 2 * (8192 + 8);
        assert!(bytes.len() < required);
        let mut left = required - 1;
        assert!(Assets::from_mod_pack(bytes.clone(), &mut left).is_err());
        assert_eq!(left, required - 1);
        let mut left = required;
        let layer = Assets::from_mod_pack(bytes, &mut left)?;
        assert_eq!(left, 0);
        assert_eq!(layer.get::<Text>("b.txt")?.0.len(), 8192);
        let mut indexes = manifest;
        indexes.assets.get_mut("b.txt").unwrap().bytes -= 1;
        problem(pack(&manifest_text(&indexes)?, &data));
        let entry = indexes.assets.remove("b.txt").unwrap();
        indexes.assets.insert("A.txt".into(), entry);
        assert!(problem(pack(&manifest_text(&indexes)?, &data)).cause.contains("case"));
        Ok(())
    }

    #[test]
    fn a_height_image_keeps_its_side_limit_under_a_table_alias() -> Result<()> {
        let height = "heights/a.png";
        for width in [8192, 8193] {
            let data = Numbers::of(vec![1, width], vec![0.; width])?.encode()?;
            read(one("a.npy", Kind::Numbers, &data))?;
            let table = entry(Kind::Numbers, &data);
            let assets = [("a.npy".into(), table.clone()), (height.into(), table)].into();
            let bytes = pack(&manifest_text(&Manifest { assets })?, &data);
            if width == 8192 {
                assert_eq!(read(bytes)?.get::<Numbers>(height)?.shape, [1, width]);
            } else {
                let fault = problem(bytes);
                assert_eq!(fault.file, height);
                assert!(fault.cause.contains("8192"));
            }
        }
        Ok(())
    }

    #[test]
    fn a_model_counts_triangles_for_each_visible_instance() -> Result<()> {
        let (text, data) = crate::gltf::tests::triangle();
        let mut model = crate::gltf::tests::cook("tri.gltf", text.as_bytes(), &data)?;
        model.add_corners(&[0, 2, 1].repeat(999));
        model.meshes[0].surfaces[0].indices = 3000;
        let mut node = model.nodes[0].clone();
        node.visible = true;
        model.nodes = vec![node; 2001];
        model.nodes[0].visible = false;
        read(one("tri.glb", Kind::Model, &model.clone().encode()?))?;
        model.nodes[0].visible = true;
        let fault = problem(one("tri.glb", Kind::Model, &model.clone().encode()?));
        assert_eq!(fault.file, "tri.glb");
        assert!(fault.cause.contains("2 million"));
        // A supplied level can have more corners than the default surface.
        let surface = &mut model.meshes[0].surfaces[0];
        surface.indices = 3;
        surface.lods.push(crate::Lod { edge: 1., first_index: 0, indices: 3000 });
        assert!(problem(one("tri.glb", Kind::Model, &model.encode()?)).cause.contains("2 million"));
        Ok(())
    }

    fn triangle() -> Result<Model> {
        let (text, data) = crate::gltf::tests::triangle();
        crate::gltf::tests::cook("tri.gltf", text.as_bytes(), &data)
    }

    fn model(model: &Model) -> Result<Vec<u8>> {
        Ok(one("a.glb", Kind::Model, &model.clone().encode()?))
    }

    #[test]
    fn surfaces_without_corners_are_counted_for_each_node() -> Result<()> {
        let plain = triangle()?;
        let mut empty = plain.meshes[0].surfaces[0].clone();
        (empty.vertices, empty.indices) = (0, 0);
        let with = |nodes: usize, surfaces: usize, bent: usize| {
            let mut made = plain.clone();
            made.nodes = vec![plain.nodes[0].clone(); nodes];
            made.nodes.iter_mut().for_each(|node| (node.mesh, node.visible) = (Some(0), false));
            made.meshes[0].surfaces = vec![empty.clone(); surfaces];
            if bent > 0 {
                let nodes = (0..nodes as u32).cycle().take(bent).collect();
                made.skins = vec![crate::Skin { name: "s".into(), nodes, joints: vec![], inverse_binds: vec![] }];
            }
            model(&made)
        };
        read(with(PARTS, 1, 0)?)?;
        read(with(1, PARTS, 0)?)?;
        for pack in [with(PARTS + 1, 1, 0)?, with(1, PARTS + 1, 0)?] {
            assert!(problem(pack).cause.contains("8192"));
        }
        read(with(1024, 32, 1024)?)?;
        for pack in [with(1024, 32, 1025)?, with(1025, 64, 0)?, with(PARTS, PARTS, 0)?] {
            assert!(problem(pack).cause.contains("65536"));
        }
        // And over all models together, by what each of them takes from the allowance.
        let mut left = SHOWN * SHOWN_BYTES;
        assert!(Assets::from_mod_pack(with(1024, 64, 0)?, &mut left).err().unwrap().cause.contains("512 MiB"));
        Ok(())
    }

    #[test]
    fn a_channel_of_weights_needs_a_morph_and_a_mesh_has_only_one() -> Result<()> {
        let mut made = triangle()?;
        let node = made.nodes.iter().position(|node| node.mesh.is_some()).unwrap() as u32;
        (made.offsets, made.keys) = (3, 2);
        made.data.extend([0; 3 * 24 + 2 * 4]);
        let channel = crate::Channel {
            node,
            path: Property::Weights,
            interpolation: Interpolation::Linear,
            count: 1,
            times: 0,
            values: 1,
        };
        let animation = crate::Animation { name: "talk".into(), length: 0., channels: vec![channel], events: vec![] };
        made.animations = vec![animation];
        assert!(problem(model(&made)?).cause.contains("morph targets that are not there"));
        let morph = crate::Morph { mesh: 0, names: vec!["smile".into()], weights: vec![0.], first: vec![0] };
        made.morphs = vec![morph.clone()];
        read(model(&made)?)?;
        made.morphs.push(morph);
        assert!(problem(model(&made)?).cause.contains("one list for each mesh"));
        Ok(())
    }

    #[test]
    fn the_keys_of_each_channel_are_charged() -> Result<()> {
        let mut made = triangle()?;
        made.keys = 50_000;
        made.data.extend(vec![0; 4 * 50_000]);
        let channel = crate::Channel {
            node: 0,
            path: Property::Scale,
            interpolation: Interpolation::Linear,
            count: 10_000,
            times: 0,
            values: 10_000,
        };
        made.nodes = vec![made.nodes[0].clone(); RIG];
        let each = |node| [Property::Translation, Property::Scale, Property::Rotation].map(|path| (node, path));
        let channels = (0..RIG as u32).flat_map(each);
        let channels = channels.map(|(node, path)| crate::Channel { node, path, ..channel }).collect();
        made.animations = vec![crate::Animation { name: "a".into(), length: 0., channels, events: vec![] }];
        assert!(problem(model(&made)?).cause.contains("512 MiB"));
        made.animations[0].channels.truncate(100);
        read(model(&made)?)?;
        made.nodes = vec![made.nodes[0].clone(); RIG + 1];
        let fault = problem(model(&made)?);
        assert!(fault.cause.contains("at most 1024 nodes, not 1025") && fault.fix.contains("split it"), "{fault}");
        made.nodes.truncate(RIG);
        read(model(&made)?)?;
        made.nodes[0].name = "n".repeat(NAME + 1);
        assert!(problem(model(&made)?).cause.contains("256 bytes"));
        Ok(())
    }

    #[test]
    fn animations_move_a_part_once_and_have_bounded_frames_together() -> Result<()> {
        // Clips of a chain of nodes, each with one channel whose keys lie at 0 and at `end`.
        let with = |nodes: u32, clips: usize, end: f32, twice: bool| {
            let mut made = triangle()?;
            made.nodes = vec![crate::Node { mesh: None, parent: None, ..made.nodes[0].clone() }; nodes as usize];
            (1..nodes).for_each(|i| made.nodes[i as usize].parent = Some(i - 1));
            made.keys = 8;
            made.data.extend([0., end, 0., 0., 0., 0., 0., 0.].iter().flat_map(|key: &f32| key.to_le_bytes()));
            let (path, interpolation) = (Property::Translation, Interpolation::Linear);
            let channel = crate::Channel { node: 0, path, interpolation, count: 2, times: 0, values: 2 };
            let channels = vec![channel; 1 + usize::from(twice)];
            made.animations = vec![crate::Animation { name: "a".into(), length: 1., channels, events: vec![] }; clips];
            model(&made)
        };
        read(with(100, 100, 7., false)?)?;
        read(with(1024, 7, 1., false)?)?;
        assert!(problem(with(1, 1, 1., true)?).cause.contains("moves the same part of a node twice"));
        // Too long together, too many steps up a chain, and keys far beyond the length of the clip.
        for pack in [with(1, 100, 13., false)?, with(1024, 9, 1., false)?, with(1, 1, 3e38, false)?] {
            let fault = problem(pack);
            assert!(fault.cause.contains("20 minutes together") && fault.fix.contains("split"), "{fault}");
        }
        let cost = |end: f32| -> Result<usize> {
            let mut left = LIMIT;
            Assets::from_mod_pack(with(50, 1, end, false)?, &mut left)?;
            Ok(LIMIT - left)
        };
        assert!(cost(1000.)? - cost(1.)? > 990 * 30 * 50 * 16, "the turns of a fitted clip");
        Ok(())
    }

    #[test]
    fn each_visible_node_is_charged_for_its_vertices_and_their_morph_targets() -> Result<()> {
        const TARGETS: usize = 1000;
        let mut made = triangle()?;
        let node = made.nodes.iter().find(|node| node.mesh.is_some()).unwrap().clone();
        made.offsets = 3 * TARGETS as u32;
        made.data.extend(vec![0; 3 * TARGETS * 24]);
        let names = (0..TARGETS).map(|i| i.to_string()).collect();
        made.morphs = vec![crate::Morph { mesh: 0, names, weights: vec![0.; TARGETS], first: vec![0] }];
        let mut cost = |visible: bool| -> Result<usize> {
            made.nodes = vec![crate::Node { visible, ..node.clone() }; 1000];
            let mut left = LIMIT;
            Assets::from_mod_pack(model(&made)?, &mut left)?;
            Ok(LIMIT - left)
        };
        let (hidden, shown) = (cost(false)?, cost(true)?);
        assert!(shown - hidden > 1000 * 3 * (VERTEX + 24 * TARGETS) - 10_000, "{hidden} {shown}");
        assert!(hidden > 1000 * 24 * TARGETS, "a list for each target of each surface");
        // Lists without a target cost nothing above, but all channels and nodes look for theirs.
        made.morphs = vec![crate::Morph { mesh: 0, names: vec![], weights: vec![], first: vec![0] }; RIG + 1];
        made.meshes = vec![made.meshes[0].clone(); RIG + 1];
        (0..).zip(&mut made.morphs).for_each(|(mesh, morph)| morph.mesh = mesh);
        assert!(problem(model(&made)?).cause.contains("1024 meshes with morph targets"));
        Ok(())
    }

    #[test]
    fn an_album_and_large_pictures_in_blocks_fit_and_a_fault_names_the_largest_files() -> Result<()> {
        let aliases = |name: &str, kind: Kind, count: usize, data: &[u8]| {
            let assets = (0..count).map(|i| (format!("{i}{name}"), entry(kind, data))).collect();
            Ok::<_, Fault>(pack(&manifest_text(&Manifest { assets })?, data))
        };
        // Four minutes in stereo.
        let frames = 240 * 48_000;
        let header = json!({"codec":"pcm16","rate":48000,"channels":2,"frames":frames});
        let song = blob::pack(&header, vec![0; frames * 4])?;
        read(aliases(".wav", Kind::Sound, 5, &song)?)?;
        let fault = problem(aliases(".wav", Kind::Sound, 6, &song)?);
        assert!(fault.cause.contains("The largest are `0.wav` 527.3 MiB"), "{fault}");
        assert!(fault.fix.contains("shorten sounds"));
        let mut image = Texture::new(1, 1, vec![0; 4])?;
        (image.format, image.width, image.height, image.levels) = (Format::Bc7, 4096, 4096, 13);
        let size = (0..13).map(|level| image.format.size(4096 >> level, 4096 >> level)).sum();
        read(aliases(".png", Kind::Texture, 6, &blob::pack(&image, vec![0; size])?)?)?;

        let text = |mib: usize| blob::pack(&(), vec![b'x'; mib << 20]);
        let mut blobs: Vec<_> = (1..5).map(|mib| Ok((format!("{mib}.txt"), text(mib)?))).collect::<Result<_>>()?;
        let assets = blobs.iter().map(|(name, data)| (name.clone(), entry(Kind::Text, data))).collect();
        blobs.sort_by_key(|(_, data)| hash(data));
        let data: Vec<u8> = blobs.into_iter().flat_map(|(_, data)| data).collect();
        let mut left = 9 << 20;
        let fault = Assets::from_mod_pack(pack(&manifest_text(&Manifest { assets })?, &data), &mut left).err().unwrap();
        assert!(fault.cause.ends_with("`4.txt` 4.0 MiB, `3.txt` 3.0 MiB, `2.txt` 2.0 MiB"), "{fault}");
        Ok(())
    }

    #[test]
    fn a_fault_quotes_a_name_without_what_steers_a_terminal() -> Result<()> {
        let mut made = triangle()?;
        let name = "wa\u{1b}[2Jlk\nok: all fine".into();
        made.animations = vec![crate::Animation { name, length: 0., channels: vec![], events: vec![] }];
        let channel = crate::Channel {
            node: 0,
            path: Property::Scale,
            interpolation: Interpolation::Linear,
            count: 9,
            times: 0,
            values: 0,
        };
        made.animations[0].channels = vec![channel];
        let fault = problem(model(&made)?);
        assert!(fault.cause.contains("wa[2Jlk ok: all fine is out of range"), "{fault}");
        Ok(())
    }

    #[test]
    fn a_description_is_charged_before_it_is_read() -> Result<()> {
        let sizes = [
            size_of::<crate::Node>(),
            size_of::<crate::Mesh>(),
            size_of::<crate::Surface>(),
            size_of::<crate::Lod>(),
            size_of::<crate::Material>(),
            size_of::<crate::Finish>(),
            size_of::<crate::Skin>(),
            size_of::<crate::Animation>(),
            size_of::<crate::Channel>(),
            size_of::<crate::Event>(),
            size_of::<crate::Morph>(),
            size_of::<crate::Light>(),
            size_of::<(String, crate::Region)>(),
        ];
        assert!(sizes.iter().all(|size| *size <= OBJECT), "{sizes:?}");
        // Not even a description that cannot be read becomes large first.
        let objects = |n: usize| format!("[{}{{}}]", "{},".repeat(n - 1));
        let mut asked = 0;
        let mut ask = |n: usize| {
            asked += n;
            Err(bad("enough"))
        };
        assert!(metadata::<Model>(objects(OBJECTS).as_bytes(), &mut ask).is_err());
        assert!(asked > OBJECTS * OBJECT);
        let mut free = |_: usize| Ok(());
        let fault = metadata::<Model>(objects(OBJECTS + 1).as_bytes(), &mut free).err().unwrap();
        assert!(fault.cause.contains("131072"), "{fault}");
        let made = Model { notes: vec![String::new(); 1 << 20], ..Default::default() };
        let pack = model(&made)?;
        assert!(pack.len() < 4096, "{}", pack.len());
        let mut left = 16 << 20;
        assert!(Assets::from_mod_pack(pack, &mut left).is_err());
        Ok(())
    }

    #[test]
    fn pictures_in_blocks_need_whole_and_legal_blocks() -> Result<()> {
        let pack = |format: Format, side: u32, data: Vec<u8>| -> Result<Vec<u8>> {
            let mut image = Texture::new(1, 1, vec![0; 4])?;
            (image.format, image.width, image.height) = (format, side, side);
            Ok(one("a.png", Kind::Texture, &blob::pack(&image, data)?))
        };
        // One colour for the whole block, for any place in the picture.
        let plain = [0xfc, 0xfd, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0xff, 0xff];
        for (format, side) in
            [(Format::Bc3, 4), (Format::Bc5, 4), (Format::Bc7, 4), (Format::Astc4, 4), (Format::Astc6, 6)]
        {
            read(pack(format, side, plain.to_vec())?)?;
            let fault = problem(pack(format, side + 1, plain.repeat(4))?);
            assert!(fault.cause.contains(&format!("sides that {side} divides")), "{fault}");
            if format.is_astc() {
                assert!(problem(pack(format, side, vec![0; 16])?).cause.contains("invalid or HDR blocks"));
            }
        }
        Ok(())
    }

    #[test]
    fn names_have_no_hidden_characters() -> Result<()> {
        let text = blob::pack(&(), b"ok".to_vec())?;
        for path in ["wölfe/über uns.txt", "лис.txt", "狐.txt", "e\u{301}.txt"] {
            read(one(path, Kind::Text, &text))?;
        }
        for c in
            ['\u{7}', '\u{1b}', '\n', '\u{9b}', '\u{ad}', '\u{200b}', '\u{202e}', '\u{2066}', '\u{feff}', '\u{e0041}']
        {
            let fault = problem(one(&format!("a/b{c}c.txt"), Kind::Text, &text));
            assert!(fault.cause.contains(&format!("U+{:04X}", c as u32)), "{fault}");
            assert!(!fault.to_string().contains(c));
        }
        assert_eq!(shown("one\ntw\u{202e}o\u{1b}[2J"), "one\ntwo[2J");
        Ok(())
    }

    #[test]
    fn valid_hashes_do_not_excuse_malformed_frames_and_headers() -> Result<()> {
        let good = blob::pack(&(), b"ok".to_vec())?;
        let frame = |data: &[u8]| [b"ACB1".as_slice(), &zstd::bulk::compress(data, 1).unwrap()].concat();
        for bytes in [
            b"ACB1".to_vec(),
            b"ACB1bad".to_vec(),
            frame(&u32::MAX.to_le_bytes()),
            frame(b"abcd\x04\0\0\0"),
            blob::pack(&(), vec![255])?,
            [good.as_slice(), &good[4..]].concat(),
            [good.as_slice(), b"extra"].concat(),
        ] {
            assert_eq!(problem(one("name.txt", Kind::Text, &bytes)).file, "name.txt");
        }
        Ok(())
    }

    #[test]
    fn paths_cannot_escape_or_introduce_foreign_formats() -> Result<()> {
        let text = blob::pack(&(), b"ok".to_vec())?;
        for path in [
            "",
            "/a.txt",
            "a//b.txt",
            "../b.txt",
            "a/../b.txt",
            "a/./b.txt",
            "a\\b.txt",
            "C:/b.txt",
            "nul.txt",
            "aux/a.txt",
            "a. /b.txt",
            ".hidden/a.txt",
            "src/code.toml",
            "assets/a.txt",
            "Cargo.toml",
            "mod.toml",
            "keys/private.txt",
            "font.ttf",
            "font.OTF",
            "draw.wgsl",
            "shaders/a/draw.wgsl",
            "shaders/draw.WGSL",
            "Shaders/draw.wgsl",
            "program.wasm",
            "pic.svg",
            "shader.spv",
            "picture.png",
            "unsupported.abc",
        ] {
            assert!(read(one(path, Kind::Text, &text)).is_err(), "{path}");
        }
        for path in
            ["shaders/lava.wgsl", "models/keys/a.txt", "build.txt", "my/src/target/build/a.txt", "command/com10.txt"]
        {
            read(one(path, Kind::Text, &text))?;
        }
        for (path, why) in [
            ("build/wall.txt", "`build` in the path is no folder for assets at the top"),
            ("walls/a: b.txt", "`a: b.txt` in the path has one of"),
            ("walls/COM7.txt", "`COM7.txt` in the path is a name that Windows"),
            ("walls//a.txt", "`` in the path is empty"),
        ] {
            let fault = problem(one(path, Kind::Text, &text));
            assert!(fault.cause.starts_with(why) && fault.file == path, "{fault}");
        }
        // The name of a picture inside a model comes from its author's tool and is no file.
        let image = Texture::new(1, 1, vec![0; 4])?.encode()?;
        for path in ["trees#1/oak.glb#wood: base", "a.gltf#../leaf.svg", "a.glb#nul#2"] {
            read(one(path, Kind::Texture, &image))?;
        }
        for path in ["build/a.glb#wood", "a.glb#", "a.png#wood", "a.glb#wo\u{1b}od"] {
            problem(one(path, Kind::Texture, &image));
        }
        for kind in [Kind::Font, Kind::Pieces, Kind::PiecePage] {
            problem(one("a.txt", kind, &text));
        }
        Ok(())
    }

    #[test]
    fn a_font_is_whole_and_its_tables_do_not_overlap() -> Result<()> {
        let tags = [b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"glyf", b"loca"];
        // The checksum of zeros is zero.
        let font = |count: usize, start: usize, length: usize| {
            let mut file = [b"\0\x01\0\0".as_slice(), &(count as u16).to_be_bytes(), &[0; 6]].concat();
            for i in 0..count {
                file.extend(tags[i % tags.len()]);
                file.extend([0, start, length].map(|n| (n as u32).to_be_bytes()).concat());
            }
            file.resize(file.len() + 1024, 0);
            file
        };
        let cooked = |file: Vec<u8>| blob::pack(&(), file);
        read(one("a.ttf", Kind::Font, &cooked(font(7, 124, 1024 / 7))?))?;
        assert!(problem(one("a.ttf", Kind::Font, &cooked(font(60_000, 960_012, 1024))?)).cause.contains("overlap"));
        assert!(problem(one("a.otf", Kind::Font, &cooked(font(6, 108, 100))?)).cause.contains("`loca`"));
        assert!(problem(one("a.ttf", Kind::Font, &cooked(vec![0; 100])?)).cause.contains("not a TrueType"));
        problem(one("a.ttf", Kind::Font, &blob::pack(&json!({}), font(7, 124, 1024 / 7))?));
        for path in ["a.ttc", "a.woff2", "a.txt"] {
            problem(one(path, Kind::Font, &cooked(font(7, 124, 1024 / 7))?));
        }
        // Each takes some memory for its letters, so there cannot be thousands.
        let data = cooked(font(7, 124, 1024 / 7))?;
        let many = |count: usize| {
            let assets = (0..count).map(|i| (format!("{i}.ttf"), entry(Kind::Font, &data))).collect();
            pack(&manifest_text(&Manifest { assets }).unwrap(), &data)
        };
        read(many(100))?;
        assert!(problem(many(130)).cause.contains("512"));
        Ok(())
    }

    #[test]
    fn a_sound_takes_what_its_stereo_playback_keeps_even_if_it_is_mono() -> Result<()> {
        for channels in [1, 2] {
            let header = json!({"codec":"pcm16","rate":48000,"channels":channels,"frames":1024});
            let data = blob::pack(&header, vec![0; 1024 * 2 * channels])?;
            let bytes = one("beat.wav", Kind::Sound, &data);
            let mut left = LIMIT;
            Assets::from_mod_pack(bytes.clone(), &mut left)?;
            let required = LIMIT - left;
            // The samples of the file are gone when the frames are there.
            assert!((8 * 1024..9 * 1024).contains(&required), "{required}");
            let mut short = required - 1;
            let fault = Assets::from_mod_pack(bytes.clone(), &mut short).err().unwrap();
            assert_eq!(fault.file, "beat.wav");
            assert_eq!(short, required - 1);
            let mut exact = required;
            Assets::from_mod_pack(bytes, &mut exact)?;
            assert_eq!(exact, 0);
        }
        Ok(())
    }

    #[test]
    fn the_echo_of_a_room_is_a_short_recording_in_its_folder() -> Result<()> {
        let wave = crate::echo::tests::mono(48_000, &[0, 16384, -8192, 4096]);
        let data = crate::echo::cook("echo/hall.wav", &wave)?;
        let layer = read(one("echo/hall.wav", Kind::Echo, &data))?;
        assert_eq!(*layer.get::<Echo>("echo/hall.wav")?, Echo::decode("", &data)?);
        for path in ["hall.wav", "echo/hall.echo", "echo/hall.ogg", "more/echo/hall.wav"] {
            problem(one(path, Kind::Echo, &data));
        }
        let pcm = json!({"codec":"pcm16","rate":48000,"channels":1,"frames":2});
        let pcm = blob::pack(&pcm, vec![0; 4])?;
        read(one("hall.wav", Kind::Sound, &pcm))?;
        problem(one("echo/hall.wav", Kind::Sound, &pcm));
        problem(one("echo/hall.wav", Kind::Echo, &pcm));
        let table = crate::echo::Table {
            seconds: 0.25,
            early: [[[0; 4]; 20]; 4],
            late: [[0; 92]; 4],
            from: [0; 3],
            reflections: vec![crate::echo::Reflection { delay: 0.04, gain: [0.3; 4], from: [1., 0., 0.] }],
        };
        let baked = crate::echo::cook("echo/hall.echo", &table.encode()?)?;
        assert!(problem(one("echo/hall.wav", Kind::Echo, &baked)).cause.contains("a recording"));
        let long = blob::pack(&"Baked", vec![0; Echo::MAX_BYTES + 1])?;
        assert!(problem(one("echo/hall.wav", Kind::Echo, &long)).cause.contains("oversized"));
        let size = |n: usize| Assets::mod_source_size("echo/hall.wav", &vec![0; n], |_| None);
        assert_eq!(size(16 << 20)?, Echo::MAX_BYTES);
        assert!(size((16 << 20) + 1).unwrap_err().cause.contains("16 MiB"));
        Ok(())
    }

    #[test]
    fn typed_data_and_exact_decoded_lengths() -> Result<()> {
        let header = json!({"codec":"pcm16","rate":1,"channels":1,"frames":600});
        let data = blob::pack(&header, vec![0; 1200])?;
        let asset = read(one("sound.wav", Kind::Sound, &data))?;
        assert_eq!(asset.get::<Sound>("sound.wav")?.samples()?.len(), 600);
        for (key, value) in [
            ("frames", json!(601)),
            ("channels", json!(0)),
            ("rate", json!(0)),
            ("codec", json!("qoa")),
            ("loop", json!([5, 601])),
            ("extra", json!(1)),
        ] {
            let mut changed = header.clone();
            changed[key] = value;
            let data = blob::pack(&changed, vec![0; 1200])?;
            problem(one("sound.wav", Kind::Sound, &data));
        }
        let image = Texture::new(2, 1, vec![1; 8])?;
        let good = blob::pack(&image, image.data().to_vec())?;
        assert_eq!(*read(one("a.png", Kind::Texture, &good))?.get::<Texture>("a.png")?, image);
        for (key, size) in [("width", 8193), ("height", 0), ("levels", 32), ("layers", 2049), ("width", 3)] {
            let mut changed = serde_json::to_value(&image).unwrap();
            changed[key] = size.into();
            let data = blob::pack(&changed, image.data().to_vec())?;
            problem(one("a.png", Kind::Texture, &data));
        }
        let mut large = image;
        large.width = SIDE;
        large.height = SIDE;
        large.layers = 3;
        large.format = Format::Bc7;
        assert!(problem(one("a.png", Kind::Texture, &blob::pack(&large, vec![])?)).cause.contains("512"));
        let numbers = Numbers::of(vec![1, 2], [3., 4.])?.encode()?;
        assert_eq!(read(one("n.npy", Kind::Numbers, &numbers))?.get::<Numbers>("n.npy")?.floats(), Some(vec![3., 4.]));
        for shape in [json!([usize::MAX, 3]), json!([0]), json!([1])] {
            let data = blob::pack(&json!({"kind":"f32","shape":shape}), f32::NAN.to_le_bytes().to_vec())?;
            problem(one("n.npy", Kind::Numbers, &data));
        }
        let model = Model { vertices: 6_000_001, ..Default::default() };
        let data = blob::pack(&model, vec![])?;
        assert!(problem(one("a.glb", Kind::Model, &data)).cause.contains("2 million"));
        Ok(())
    }

    #[test]
    fn authoring_limits_are_checked_before_decoding() {
        let estimate = |name, bytes: &[u8]| Assets::mod_source_size(name, bytes, |_| None);
        let mut wave = crate::sound::tests::wave(&[0; 601], &[]);
        wave[24..28].copy_from_slice(&1u32.to_le_bytes());
        assert!(estimate("a.wav", &wave).unwrap_err().cause.contains("10 minutes"));
        let mut dds = [0; 20];
        dds[12..16].copy_from_slice(&1u32.to_le_bytes());
        dds[16..20].copy_from_slice(&8193u32.to_le_bytes());
        assert!(estimate("a.dds", &dds).unwrap_err().cause.contains("8192"));
        let gltf = br#"{"asset":{"version":"2.0"},"accessors":[{"componentType":5126,"type":"VEC3","count":6000003}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]}"#;
        assert!(estimate("a.gltf", gltf).unwrap_err().cause.contains("2 million"));
    }

    #[test]
    fn mod_skins_charge_joints_and_implicit_inverse_binds() -> Result<()> {
        let mut nodes = vec![json!({}); 100];
        nodes[0]["children"] = json!((1..100).collect::<Vec<_>>());
        let mut rig = json!({"asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}], "nodes": nodes});
        let bare = Assets::mod_source_size("rig.gltf", &serde_json::to_vec(&rig).unwrap(), |_| None)?;
        rig["skins"] = json!([{"joints": (0..100).collect::<Vec<_>>()}]);
        let bytes = serde_json::to_vec(&rig).unwrap();
        assert!(bytes.len() < 2048);
        let model = crate::read_gltf("rig.gltf", &bytes, |_| None)?.model;
        let skin = &model.skins[0];
        assert_eq!((model.nodes.len(), skin.joints.len(), skin.inverse_binds.len()), (100, 100, 100));
        let estimate = Assets::mod_source_size("rig.gltf", &bytes, |_| None)?;
        assert!(estimate > 2048, "the expanded rig was charged only {estimate} bytes");
        assert!(bare >= size_of_val(&model.nodes[..]));
        let joints = size_of_val(&skin.joints[..]) + size_of_val(&skin.inverse_binds[..]);
        assert!(estimate >= bare + size_of_val(skin) + joints);
        Ok(())
    }

    #[test]
    fn mod_models_charge_the_joints_past_the_fourth() -> Result<()> {
        let estimate = |more: bool| {
            let mut attributes = json!({"POSITION": 0, "NORMAL": 0, "JOINTS_0": 1, "WEIGHTS_0": 1});
            if more {
                attributes["JOINTS_1"] = json!(1);
                attributes["WEIGHTS_1"] = json!(1);
            }
            let model = json!({"asset": {"version": "2.0"}, "meshes": [{"primitives": [{"attributes": attributes}]}],
                "accessors": [{"componentType": 5126, "count": 3000, "type": "VEC3"},
                    {"componentType": 5123, "count": 3000, "type": "VEC4"}]});
            Assets::mod_source_size("bent.gltf", &serde_json::to_vec(&model).unwrap(), |_| None)
        };
        assert_eq!(estimate(true)?, estimate(false)? + 3000 * 32);
        Ok(())
    }

    #[test]
    fn mod_skins_charge_the_whole_inverse_bind_accessor_on_each_use() -> Result<()> {
        // Each skin keeps just one bind, but the reader converts the entire accessor for each skin.
        let estimate = |rows: usize, uses: usize| {
            let rig = json!({
                "asset": {"version": "2.0"}, "nodes": [{}],
                "skins": vec![json!({"joints": [0], "inverseBindMatrices": 0}); uses],
                "accessors": [{"componentType": 5126, "type": "MAT4", "count": rows}]
            });
            Assets::mod_source_size("rig.gltf", &serde_json::to_vec(&rig).unwrap(), |_| None)
        };
        let row = size_of::<[f32; 16]>() + size_of::<agentengine_core::Transform3D>();
        assert!(estimate(100, 2)? >= estimate(100, 1)? + 100 * row);
        // No large buffers are needed to check the aggregate limit.
        assert!(estimate(3_000_000, 1).is_ok());
        assert!(estimate(3_000_000, 2).unwrap_err().cause.contains("512 MiB"));
        Ok(())
    }

    #[test]
    fn mod_models_charge_default_materials_and_each_placed_light() -> Result<()> {
        let mut materials = vec![json!({}); 16];
        materials[0] = json!({"doubleSided": true});
        let lamp = json!({"extensions": {"KHR_lights_punctual": {"light": 0}}});
        let bytes = serde_json::to_vec(&json!({
            "asset": {"version": "2.0"}, "materials": materials,
            "extensionsUsed": ["KHR_lights_punctual"],
            "extensions": {"KHR_lights_punctual": {"lights": [{"type": "point"}]}},
            "scenes": [{"nodes": (0..16).collect::<Vec<_>>()}], "nodes": vec![lamp; 16]
        }))
        .unwrap();
        let model = crate::read_gltf("lamps.gltf", &bytes, |_| None)?.model;
        assert_eq!((model.finishes.len(), model.lights.len()), (16, 16));
        let materials = size_of_val(&model.materials[..]) + size_of_val(&model.finishes[..]);
        let placed = size_of_val(&model.nodes[..]) + size_of_val(&model.lights[..]);
        assert!(Assets::mod_source_size("lamps.gltf", &bytes, |_| None)? >= materials + placed);
        Ok(())
    }

    #[test]
    fn flat_mod_surfaces_charge_vertices_and_morphs_per_corner() {
        // Accessor counts suffice. No vertex or index buffers need to be allocated.
        let estimate = |mode: u32, indices: usize, normals: bool, targets: usize| {
            let mut attributes = json!({"POSITION": 0});
            if normals {
                attributes["NORMAL"] = json!(0);
            }
            let model = json!({
                "accessors": [
                    {"componentType": 5126, "type": "VEC3", "count": 400_000},
                    {"componentType": 5125, "type": "SCALAR", "count": indices}
                ],
                "meshes": [{"primitives": [{
                    "mode": mode, "attributes": attributes, "indices": 1,
                    "targets": vec![json!({"POSITION": 0}); targets]
                }]}]
            });
            Assets::mod_source_size("flat.gltf", &serde_json::to_vec(&model).unwrap(), |_| None)
        };
        for (mode, indices) in [(4, 2_400_000), (5, 800_002), (6, 800_002)] {
            assert!(estimate(mode, indices, false, 10).unwrap_err().cause.contains("512 MiB"));
            assert_eq!(estimate(mode, indices, false, 1).unwrap(), 2_400_000 * (28 + 24 + 4));
            assert_eq!(estimate(mode, indices, true, 10).unwrap(), 400_000 * (28 + 10 * 24) + 2_400_000 * 4);
        }
        // Even a single triangle reads all the source positions and offsets before flattening.
        assert_eq!(estimate(4, 3, false, 1).unwrap(), 400_000 * (28 + 24) + 3 * 4);
    }

    #[test]
    fn flat_mod_surfaces_include_padded_streams_and_targets() -> Result<()> {
        // Only the second surface supplies these attributes, but the first gets a row per corner too.
        let text = json!({
            "accessors": [
                {"componentType": 5126, "type": "VEC3", "count": 3},
                {"componentType": 5125, "type": "SCALAR", "count": 30},
                {"componentType": 5126, "type": "VEC2", "count": 3},
                {"componentType": 5126, "type": "VEC4", "count": 3},
                {"componentType": 5121, "type": "VEC4", "count": 3}
            ],
            "meshes": [{"primitives": [
                {"attributes": {"POSITION": 0}, "indices": 1},
                {"attributes": {
                    "POSITION": 0, "NORMAL": 0, "TEXCOORD_1": 2, "TANGENT": 3, "JOINTS_0": 4, "WEIGHTS_0": 3
                }, "targets": [{"POSITION": 0}]}
            ]}]
        });
        let bytes = crate::gltf::tests::glb(&text.to_string(), &[]);
        let estimate = Assets::mod_source_size("flat.glb", &bytes, |_| None)?;
        let model = crate::read_gltf("flat.glb", &bytes, |_| None)?.model;
        assert_eq!(model.offsets, 33);
        assert!(estimate >= model.data.len(), "{estimate} bytes estimated for {} bytes of data", model.data.len());
        Ok(())
    }
}
