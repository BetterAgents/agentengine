//! A transcript may travel beside a recording or in a generated mouth file.
//! A file without a sound hash belongs to its editor, even if given new text.
use crate::{Line, SHAPES, decode};
use agentengine_core::{Fault, Result};
use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

fn problem(file: &Path, error: std::io::Error) -> Fault {
    Fault::from(error).at(file.display().to_string(), 0).fix("check the path and its permissions")
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

/// Discover only recordings with text or a previous mouth. An explicit file
/// can have its text on the command line. Never pick up all effects or music.
pub fn sources(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    fn scan(path: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(path).map_err(|e| problem(path, e))? {
            let entry = entry.map_err(|e| problem(path, e))?;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let file = entry.path();
            let kind = entry.file_type().map_err(|e| problem(&file, e))?;
            if kind.is_dir() {
                scan(&file, files)?;
            } else if kind.is_file()
                && matches!(extension(&file).as_str(), "wav" | "ogg" | "qoa")
                && (file.with_extension("txt").is_file() || file.with_extension("mouth.toml").is_file())
            {
                files.push(file);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            scan(path, &mut files)?;
        } else if !matches!(extension(path).as_str(), "wav" | "ogg" | "qoa") {
            return Err(Fault::new(format!("expected a recording at {}", path.display()))
                .fix("name a .wav, .ogg or .qoa file, or a directory with recordings and transcripts"));
        } else {
            files.push(path.clone());
        }
    }
    files.sort();
    files.dedup();
    let mut outputs = std::collections::BTreeMap::new();
    for file in &files {
        let output = file.with_extension("mouth.toml");
        let folder = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let folder = folder.canonicalize().map_err(|e| problem(folder, e))?;
        // A directory may appear via a symlink or through `..`. Compare its actual location
        // and reject ambiguous stems even on a volume which folds the case of filenames.
        if file.to_str().is_none() {
            return Err(Fault::new(format!("the sound path `{}` is not UTF-8", file.display()))
                .fix("rename the file or its folder with a UTF-8 name"));
        }
        let leaf = output.file_name().unwrap_or_default().to_string_lossy();
        let key =
            (folder, if cfg!(any(windows, target_os = "macos")) { leaf.to_lowercase() } else { leaf.into_owned() });
        if let Some(other) = outputs.insert(key, file) {
            return Err(Fault::new(format!("{} and {} would share a mouth file", file.display(), other.display()))
                .fix("give the recordings different names"));
        }
    }
    Ok(files)
}

fn optional(file: &Path) -> Result<Option<String>> {
    const LIMIT: u64 = 1024 * 1024;
    let input = match fs::File::open(file) {
        Ok(input) => input,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(problem(file, e)),
    };
    let mut text = String::new();
    input
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|e| problem(file, e).fix("check the path, permissions and UTF-8 text"))?;
    if text.len() as u64 > LIMIT {
        return Err(Fault::new("over 1 MiB of mouth data or text")
            .at(file.display().to_string(), 0)
            .fix("use the transcript or keys for just this recording"));
    }
    Ok(Some(text))
}

fn write(path: &Path, old: Option<&str>, new: &str) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp).map_err(|e| problem(&tmp, e))?;
    let written = file.write_all(new.as_bytes());
    drop(file);
    let publish = || {
        written.map_err(|e| problem(&tmp, e))?;
        if path.is_symlink() || optional(path)?.as_deref() != old {
            return Err(Fault::new("mouth file changed during alignment or is a link")
                .at(path.display().to_string(), 0)
                .fix("check the file before running mouths again"));
        }
        fs::rename(&tmp, path).map_err(|e| problem(path, e))
    };
    let result = publish();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn encode(line: &Line, bytes: &[u8], text: &str, language: &str) -> String {
    let hash = blake3::hash(bytes).to_hex();
    let quote = |s: &str| toml::Value::String(s.to_owned()).to_string();
    let mut out = format!(
        "# Remove sound to keep edits made by hand.\nsound = \"{}\"\ntext = {}\nlanguage = {}\nscore = {:.3}\nkeys = \"",
        &hash[..32],
        quote(text),
        quote(language),
        line.score
    );
    for (i, &(step, shape, strength)) in line.keys.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{}.{:02} {}", step / 100, step % 100, SHAPES[shape as usize]);
        if strength < 0.995 {
            let _ = write!(out, " {strength:.2}");
        }
    }
    out.push_str("\"\n");
    out
}

/// Write one recording's sibling `.mouth.toml`. None means a hand edit was kept.
pub fn prepare(file: &Path, text: Option<&str>, language: Option<&str>) -> Result<Option<Line>> {
    let output = file.with_extension("mouth.toml");
    let old = optional(&output)?;
    let mut head = toml::Table::new();
    if let Some(previous) = &old {
        head = previous.parse::<toml::Table>().map_err(|e| {
            let line = e
                .span()
                .map_or(0, |span| 1 + previous.as_bytes()[..span.start].iter().filter(|&&c| c == b'\n').count() as u32);
            Fault::new(e.message())
                .at(output.display().to_string(), line)
                .fix("repair the mouth file before replacing it")
        })?;
        if !head.contains_key("sound") {
            return Ok(None);
        }
        for key in ["sound", "text", "language"] {
            if head.get(key).is_some_and(|value| !value.is_str()) {
                return Err(Fault::new(format!("expected a string for `{key}`"))
                    .at(output.display().to_string(), 0)
                    .fix("put the value in quotes, or remove sound to keep hand edits"));
            }
        }
    }
    let transcript = file.with_extension("txt");
    let beside = if text.is_none() { optional(&transcript)? } else { None };
    let text = text
        .or(beside.as_deref())
        .or_else(|| head.get("text")?.as_str())
        .ok_or_else(|| {
            Fault::new("no transcript")
                .at(file.display().to_string(), 0)
                .fix(format!("use --text or put the words in {}", transcript.display()))
        })?
        .trim();
    let language = language.or_else(|| head.get("language")?.as_str()).unwrap_or("en");
    // Two minutes of 192 kHz stereo PCM and room for metadata.
    const LIMIT: u64 = 128 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(file)
        .and_then(|input| input.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| problem(file, e))?;
    if bytes.len() as u64 > LIMIT {
        return Err(Fault::new("over 128 MiB of sound")
            .at(file.display().to_string(), 0)
            .fix("export just the spoken line, at most two minutes"));
    }
    let at_file = |fault: Fault| fault.at(file.display().to_string(), 0);
    let recording = decode(&extension(file), &bytes).map_err(at_file)?;
    let line = recording.align(text, language).map_err(at_file)?;
    let new = encode(&line, &bytes, text, language);
    if old.as_deref() != Some(&new) {
        write(&output, old.as_deref(), &new)?;
    }
    Ok(Some(line))
}
