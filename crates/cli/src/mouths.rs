//! Prepare mouth movements beside recorded speech, with a timeline for checking the fit.
use crate::args::Args;
use crate::out::Context;
use crate::pictures::Picture;
use crate::problem::{Problem, Result};
use crate::{kept, sheets};
use agentengine_mouth::{LICENSES, Line, SHAPES, prepare, sources};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::Path;

pub fn run(context: &mut Context, words: &[String]) -> Result<()> {
    let mut args = Args::new("mouths", words.iter().map(|s| s.as_str().into()).collect());
    if args.flag("--licenses") {
        args.end()?;
        if context.json {
            context.say(&json!({"licenses": LICENSES}).to_string());
        } else {
            context.say(LICENSES);
        }
        return Ok(());
    }
    let text = args.text("--text")?;
    let language = args.text("--language")?;
    let sheet = match args.text("--sheet") {
        Err(_) => Some(String::new()),
        Ok(Some(name)) if !name.to_ascii_lowercase().ends_with(".png") => {
            args.put(name);
            Some(String::new())
        }
        Ok(path) => path,
    };
    let root = kept::root(&context.folder).unwrap_or_else(|| context.folder.clone());
    let mut names: Vec<_> = args.rest()?.iter().map(|w| context.folder.join(&w.text)).collect();
    if names.is_empty() {
        names.push(root.join("assets/sounds"));
    }
    let files = sources(&names)?;
    if files.is_empty() {
        return Err(Problem::no("no speech recordings found")
            .fix("name a .wav, .ogg or .qoa file with --text, or put a .txt transcript beside it"));
    }
    if files.len() > 1 && (text.is_some() || sheet.as_ref().is_some_and(|s| !s.is_empty())) {
        return Err(Problem::usage("a single transcript or sheet name needs one recording")
            .fix("supply one file, or use a .txt per recording and --sheet without a name"));
    }

    let mut messages = Vec::new();
    let mut results = Vec::new();
    for (i, file) in files.iter().enumerate() {
        context.go_on()?;
        let output = file.with_extension("mouth.toml");
        let Some(line) = prepare(file, text.as_deref(), language.as_deref())? else {
            messages.push(format!("kept {} (edited by hand)", output.display()));
            results.push(json!({"sound":file, "file":output, "kept":true}));
            continue;
        };
        let warnings = line.warnings();
        messages.push(format!("{}  {} keys  score {:.2}", output.display(), line.keys.len(), line.score));
        messages.extend(warnings.iter().map(|s| format!("  {s}")));
        let mut result =
            json!({"sound":file, "file":output, "keys":line.keys.len(), "score":line.score, "warnings":warnings});
        if let Some(name) = &sheet {
            let stem = file.file_stem().unwrap_or_default().to_string_lossy();
            let name =
                if name.is_empty() { format!("mouth-{}-{}", i + 1, stem.replace('.', "-")) } else { name.clone() };
            let path = sheets::place(&context.folder, &root, &name)?;
            if path.is_symlink() {
                return Err(Problem::no(format!("{} is a link", path.display())).fix("give --sheet a new PNG path"));
            }
            write_sheet(&timeline(&line, file)?, &path)?;
            messages.push(format!("  {}", path.display()));
            result["sheet"] = json!(path);
            context.pictures.push(path);
        }
        results.push(result);
    }
    context.answer(messages, &json!({"files":results}), "name fewer recordings or use --json");
    Ok(())
}

// The destination can be another name for the recording itself. Replace its directory entry
// only after the entire PNG is written, without ever truncating the existing file.
fn write_sheet(picture: &Picture, path: &Path) -> Result<()> {
    let bytes = picture.bytes(usize::MAX)?;
    let tmp = path.with_extension(format!("{}.part", std::process::id()));
    let mut file = fs::File::create_new(&tmp).map_err(|error| Problem::file(&tmp, &error))?;
    let written = file.write_all(&bytes);
    drop(file);
    written
        .and_then(|()| fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
        .map_err(|error| Problem::file(path, &error))
}

// The clock, level, words and actual playback keys share a 10 ms grid.
// The built-in font covers ASCII. A number identifies other words in order.
fn timeline(line: &Line, path: &Path) -> Result<Picture> {
    const STEPS: usize = 300;
    const PX: usize = 5;
    const LEFT: usize = 24;
    const WIDTH: usize = LEFT * 2 + STEPS * PX;
    const ROW: usize = 146;
    let height = 64 + ROW * line.levels.len().div_ceil(STEPS);
    let mut pic = Picture { width: WIDTH, height, pixels: [18, 23, 32].repeat(WIDTH * height) };
    let font = png::Decoder::new(std::io::Cursor::new(include_bytes!("letters.png"))).read_info();
    let bad =
        |e: png::DecodingError| Problem::no(format!("cannot read the sheet font: {e}")).fix("reinstall agentengine");
    let mut font = font.map_err(bad)?;
    let mut ink = vec![0; font.output_buffer_size().unwrap_or(0)];
    let info = font.next_frame(&mut ink).map_err(bad)?;
    let label = |pic: &mut Picture, mut x: usize, y: usize, end: usize, text: &str| {
        for ch in text.chars() {
            let start = if (' '..='~').contains(&ch) { (ch as usize - 32) * 20 } else { 31 * 20 };
            let rows = || ink.chunks_exact(info.width as usize);
            let mut used = (start..start + 20).filter(|&i| rows().any(|row| row[i] > 24));
            let first = used.next().unwrap_or(start);
            let last = used.next_back().unwrap_or(if ch == ' ' { first + 4 } else { first });
            if x + last - first >= end {
                break;
            }
            for (j, row) in rows().enumerate() {
                let at = 3 * ((y + j) * WIDTH + x);
                for (i, &alpha) in row[first..=last].iter().enumerate() {
                    for value in &mut pic.pixels[at + 3 * i..at + 3 * i + 3] {
                        *value = ((u32::from(*value) * (255 - u32::from(alpha)) + 240 * u32::from(alpha)) / 255) as u8;
                    }
                }
            }
            x += last - first + 3;
        }
    };
    let rect = |pic: &mut Picture, x: usize, y: usize, w: usize, h: usize, color: [u8; 3]| {
        for j in y..y + h {
            let at = (j * WIDTH + x) * 3;
            for pixel in pic.pixels[at..at + w * 3].chunks_exact_mut(3) {
                pixel.copy_from_slice(&color)
            }
        }
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    label(&mut pic, LEFT, 16, 740, &format!("{}    /    score {:.2}", name, line.score));
    label(
        &mut pic,
        760,
        16,
        WIDTH - LEFT,
        "Level    /    spoken words (orange to check)    /    mouth keys (40 ms early)",
    );
    for (row, levels) in line.levels.chunks(STEPS).enumerate() {
        let start = row * STEPS;
        let top = 50 + ROW * row;
        let x = |t: usize| LEFT + PX * t.saturating_sub(start).min(levels.len());
        for j in (0..levels.len()).step_by(25) {
            let left = x(start + j);
            let color = if j % 100 == 0 { [91, 113, 132] } else { [49, 61, 76] };
            rect(&mut pic, left, top + 24, 1, 99, color);
            label(&mut pic, left, top, WIDTH - LEFT, &format!("{:.2}s", (start + j) as f32 / 100.0));
        }
        for (j, level) in levels.iter().enumerate() {
            let h = ((level + 50.) * 0.36).clamp(0., 18.) as usize;
            rect(&mut pic, x(start + j), top + 44 - h, PX - 1, 2 * h + 1, [88, 196, 187]);
        }
        for (j, word) in line.words.iter().enumerate() {
            let (a, b) = (x(word.start), x(word.end));
            if a >= b {
                continue;
            }
            let color = if word.long || word.score < 0.5 { [157, 70, 27] } else { [46, 71, 98] };
            rect(&mut pic, a, top + 67, b - a - 1, 26, color);
            let text = if word.text.is_ascii() { word.text.clone() } else { format!("#{}", j + 1) };
            label(&mut pic, a + 3, top + 69, b, &text);
        }
        for (j, &(t, shape, _)) in line.keys.iter().enumerate() {
            let a = x(t);
            let b = x(line.keys.get(j + 1).map_or(line.levels.len(), |key| key.0));
            if a >= b {
                continue;
            }
            let color = match shape {
                0 => [37, 43, 55],
                1 | 2 => [117, 68, 121],
                3..=9 => [49, 84, 120],
                _ => [26, 99, 88],
            };
            rect(&mut pic, a, top + 96, b - a - 1, 27, color);
            label(&mut pic, a + 2, top + 99, b, SHAPES[shape as usize]);
        }
    }
    Ok(pic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_mouth_and_sheet_and_leaves_hand_edits_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut context = Context::new(dir.path().into(), None, crate::out::PATIENCE);
        context.collect();
        context.json = true;
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend(b"\x02\0\x10\0data");
        wav.extend(8000u32.to_le_bytes());
        for i in 0..4000 {
            let sample: i16 = if !(800..2600).contains(&i) {
                0
            } else if i % 16 < 8 {
                10000
            } else {
                -10000
            };
            wav.extend(sample.to_le_bytes());
        }
        let len = wav.len() as u32 - 8;
        wav[4..8].copy_from_slice(&len.to_le_bytes());
        let source = dir.path().join("line.wav");
        fs::write(&source, &wav).unwrap();
        fs::hard_link(&source, dir.path().join("line.png")).unwrap();
        let args = ["line.wav", "--text", "map", "--sheet", "line.png"].map(String::from);
        run(&mut context, &args).unwrap();
        let answer: serde_json::Value = serde_json::from_str(&context.take()).unwrap();
        assert!(answer["files"][0]["keys"].as_u64().unwrap() > 1);
        let png = dir.path().join("line.png");
        assert_eq!(context.pictures, std::slice::from_ref(&png));
        assert_eq!(fs::read(&source).unwrap(), wav);
        let pic = Picture::read(&png).unwrap();
        assert!(pic.width > 100 && pic.height > 100);
        let file = dir.path().join("line.mouth.toml");
        assert!(fs::read_to_string(&file).unwrap().contains(" PP"));
        fs::write(&file, "keys = '0 sil'").unwrap();
        run(&mut context, &args).unwrap();
        assert!(context.take().contains("\"kept\":true"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "keys = '0 sil'");
    }
}
