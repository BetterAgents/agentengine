//! `compare`: whether two recordings, pictures or saves are the same, and where they differ.
use crate::kept;
use crate::out::Context;
use crate::problem::{Problem, Result};
use crate::sheets;
use crate::show;
use serde_json::{Value, json};
use std::io::{Cursor, Write};
use std::path::Path;

/// Steps of one colour channel that nobody sees and that differ between graphics cards.
const UNSEEN: u8 = 3;

pub fn run(context: &mut Context, a: &str, b: &str, out: Option<&str>) -> Result<()> {
    let [a, b] = [a, b].map(|file| sheets::find(&context.folder, file));
    let read = |path: &Path| std::fs::read(path).map_err(|e| Problem::file(path, &e));
    let (first, second) = (read(&a)?, read(&b)?);
    if first.starts_with(b"\x89PNG") && second.starts_with(b"\x89PNG") {
        let root = kept::root(&context.folder).unwrap_or_else(|| context.folder.clone());
        let out = out.map(|file| sheets::place(&context.folder, &root, file)).transpose()?;
        let (a, b) = (decode(&a, &first, usize::MAX)?, decode(&b, &second, usize::MAX)?);
        return pictures(context, &a, &b, out.as_deref());
    }
    if first == second {
        context.answer(vec!["the files are equal".into()], &json!({"same": true}), "");
        return Ok(());
    }
    match (hashes(&first), hashes(&second)) {
        (Some(a), Some(b)) => return recordings(context, &a, &b),
        (None, None) => {}
        _ => return Err(Problem::usage("only one of the two files is a recording that can be read")),
    }
    let states = [&first, &second].map(|bytes| serde_json::from_slice::<Value>(bytes));
    let [Ok(before), Ok(after)] = states else {
        return Err(Problem::no("the files differ")
            .fix("only recordings, PNG pictures and saves in JSON can be compared in detail"));
    };
    let mut lines = Vec::new();
    show::diff("", &before, &after, &mut lines);
    let count = lines.len();
    context.answer(lines.clone(), &json!({"same": false, "changes": lines}), "`--lines N` or `--all`");
    Err(Problem::no(format!("the files differ in {}", crate::compile::many(count, "part"))))
}

/// The hash after each tick that a recording holds. It reads the format of `agentengine_sim::Replay` by
/// itself, because that crate would double the time to build this program. A test keeps the two together.
fn hashes(file: &[u8]) -> Option<Vec<(u64, u64)>> {
    let mut rest = file.strip_prefix(b"ARCR")?;
    let mut word = |skip: usize| {
        let (word, after) = rest.get(skip..)?.split_first_chunk::<8>()?;
        rest = after;
        Some(u64::from_le_bytes(*word))
    };
    if word(0)? != 1 {
        return None;
    }
    // The seed, the first tick and the last.
    (0..3).try_for_each(|_| word(0).map(drop))?;
    let state = usize::try_from(word(0)?).ok()?;
    let commands = word(state)?;
    let mut skip = 0;
    for _ in 0..commands {
        word(skip)?;
        skip = usize::try_from(word(0)?).ok()?;
    }
    let count = word(skip)?;
    (0..count).map(|_| Some((word(0)?, word(0)?))).collect()
}

fn recordings(context: &mut Context, a: &[(u64, u64)], b: &[(u64, u64)]) -> Result<()> {
    let both: Vec<(u64, bool)> = a
        .iter()
        .filter_map(|(tick, hash)| {
            let at = b.binary_search_by_key(tick, |(tick, _)| *tick).ok()?;
            Some((*tick, b[at].1 == *hash))
        })
        .collect();
    if both.is_empty() {
        return Err(Problem::no("no tick has a hash in both recordings"));
    }
    let Some(wrong) = both.iter().position(|(_, same)| !same) else {
        let text = format!("all {} hashes agree, up to tick {}", both.len(), both[both.len() - 1].0);
        context.answer(vec![text], &json!({"same": true, "hashes": both.len()}), "");
        return Ok(());
    };
    let agreed = wrong.checked_sub(1).map(|i| both[i].0);
    let before = agreed.map_or("nothing before it agrees".to_owned(), |tick| format!("tick {tick} still agrees"));
    if context.json {
        context.answer(Vec::new(), &json!({"same": false, "tick": both[wrong].0, "agreed": agreed}), "");
    }
    Err(Problem::no(format!("the recordings differ from tick {} on; {before}", both[wrong].0)))
}

pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// Red, green, blue and alpha.
    pub pixels: Vec<u8>,
}

pub fn decode(path: &Path, bytes: &[u8], most: usize) -> Result<Picture> {
    let wrong = |cause: String| {
        let mut problem = Problem::no(cause);
        problem.place = path.display().to_string();
        problem
    };
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| wrong(e.to_string()))?;
    let (width, height) = reader.info().size();
    if u64::from(width) * u64::from(height) > (most / 4) as u64 {
        return Err(wrong("the picture is too large".into()));
    }
    let size = reader.output_buffer_size().ok_or_else(|| wrong("the picture is too large".into()))?;
    let mut bytes = vec![0; size];
    let info = reader.next_frame(&mut bytes).map_err(|e| wrong(e.to_string()))?;
    bytes.truncate(info.buffer_size());
    let pixels = match info.color_type {
        png::ColorType::GrayscaleAlpha => bytes.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => bytes,
    };
    Ok(Picture { width: info.width, height: info.height, pixels })
}

struct Difference {
    count: u64,
    most: u8,
    area: [u32; 4],
    marked: Vec<u8>,
}

/// The first and last changed pixel on each axis, as in `compare`.
pub fn changed(a: &Picture, b: &Picture) -> Result<Option<[u32; 4]>> {
    let diff = difference(a, b, false)?;
    Ok((diff.count > 0).then_some(diff.area))
}

fn difference(a: &Picture, b: &Picture, mark: bool) -> Result<Difference> {
    if (a.width, a.height) != (b.width, b.height) {
        return Err(Problem::no(format!("the sizes differ: {}x{} and {}x{}", a.width, a.height, b.width, b.height)));
    }
    let (mut count, mut most) = (0_u64, 0);
    let mut area = [u32::MAX, u32::MAX, 0, 0];
    let mut marked = Vec::new();
    if a.pixels == b.pixels {
        return Ok(Difference { count, most, area, marked });
    }
    for (i, (p, q)) in a.pixels.chunks_exact(4).zip(b.pixels.chunks_exact(4)).enumerate() {
        if !mark && p == q {
            continue;
        }
        let far = p.iter().zip(q).map(|(p, q)| p.abs_diff(*q)).max().unwrap_or(0);
        let differs = far > UNSEEN;
        if differs {
            let (x, y) = (i as u32 % a.width, i as u32 / a.width);
            area = [area[0].min(x), area[1].min(y), area[2].max(x), area[3].max(y)];
            count += 1;
            most = most.max(far);
        }
        if mark {
            marked.extend(if differs { [255, 0, 60, 255] } else { [q[0] / 3, q[1] / 3, q[2] / 3, 255] });
        }
    }
    Ok(Difference { count, most, area, marked })
}

fn pictures(context: &mut Context, a: &Picture, b: &Picture, out: Option<&Path>) -> Result<()> {
    let Difference { count, most, area, marked } = difference(a, b, out.is_some())?;
    if count == 0 {
        let text = if a.pixels == b.pixels { "the pictures are equal" } else { "the pictures look the same" };
        context.answer(vec![text.into()], &json!({"same": true}), "");
        return Ok(());
    }
    let share = 100.0 * count as f64 / (f64::from(a.width) * f64::from(a.height));
    let [left, top, right, bottom] = area;
    if let Some(out) = out {
        let file = std::fs::File::create(out).map_err(|e| Problem::file(out, &e))?;
        write(file, a.width, a.height, &marked).map_err(|e| Problem::no(format!("{}: {e}", out.display())))?;
        context.pictures.push(out.to_owned());
    }
    let value = json!({"same": false, "pixels": count, "share": share, "most": most, "area": area, "file": out});
    let text = format!(
        "{count} pixels differ ({}%), by up to {most} of 255, between {left},{top} and {right},{bottom}",
        show::brief(&json!((share * 1000.0).round() / 1000.0))
    );
    let file = out.map_or_else(String::new, |out| format!("\n{}", crate::pictures::named(out)));
    if context.json {
        context.answer(Vec::new(), &value, "");
    }
    let problem = Problem::no(text + &file);
    Err(if out.is_some() { problem } else { problem.fix("`--out FILE.png` marks them in a picture") })
}

pub fn write(out: impl Write, width: u32, height: u32, pixels: &[u8]) -> std::result::Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.write_header().and_then(|mut writer| writer.write_image_data(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_core::Tick;
    use agentengine_sim::Replay;

    #[test]
    fn reads_what_the_simulation_writes() {
        let replay = Replay {
            seed: 7,
            from: Tick(3),
            start: vec![1, 2, 3],
            until: Tick(5),
            commands: vec![(Tick(4), vec![9; 5]), (Tick(5), Vec::new())],
            hashes: vec![(Tick(3), 10), (Tick(4), 11), (Tick(5), 12)],
        };
        let bytes = replay.to_bytes();
        assert_eq!(hashes(&bytes).unwrap(), [(3, 10), (4, 11), (5, 12)]);
        // A damaged file is no recording, and no panic.
        for end in 0..bytes.len() - 9 {
            assert_eq!(hashes(&bytes[..end]), None, "{end}");
        }
    }
}
