use super::*;
use agentengine_core::math::real;
use std::f32::consts::TAU;
use std::fs;

// A vowel made of two tones, then silence, then another vowel.
fn recording() -> Recording {
    let mut samples = vec![0.; 16000];
    for (at, hz) in [(1600, 660.0), (9600, 310.0)] {
        for (i, sample) in samples[at..at + 2400].iter_mut().enumerate() {
            let time = i as f32 / 16000.;
            *sample = 0.5 * real::sinf(TAU * hz * time) + 0.25 * real::sinf(TAU * 1550. * time);
        }
    }
    Recording { samples, rate: 16000 }
}

fn wave() -> Vec<u8> {
    let line = recording();
    let mut bytes = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    bytes.extend(line.rate.to_le_bytes());
    bytes.extend((line.rate * 2).to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend((line.samples.len() as u32 * 2).to_le_bytes());
    bytes.extend(line.samples.iter().flat_map(|s| ((*s * 32767.0) as i16).to_le_bytes()));
    let size = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

#[test]
fn hears_both_sides_of_a_pause_and_leads_the_sound() {
    let line = recording().align("a i", "letters").unwrap();
    assert_eq!(line.words.len(), 2);
    for (i, expected) in [(0, 10), (1, 60)] {
        let word = &line.words[i];
        assert!(word.start.abs_diff(expected) <= 2, "{word:?}");
        assert!(word.end.abs_diff(expected + 15) <= 2, "{word:?}");
        assert_eq!(line.keys[2 * i + 1].0 + 4, word.start);
    }
    assert_eq!(line.keys.iter().map(|key| key.1).collect::<Vec<_>>(), [0, 10, 0, 12, 0]);
    assert!((0.0..=1.0).contains(&line.score));
    let line = recording().align("pa fi", "letters").unwrap();
    assert!(line.keys.windows(2).all(|w| w[0].0 < w[1].0));
    for shape in [1, 2] {
        assert!(line.keys.iter().any(|&(_, s, strength)| s == shape && strength >= 0.9));
    }
}

#[test]
fn pronunciations_and_letters_agree_on_a_closed_lip() {
    for (language, word) in [
        ("en-US", "bread"),
        ("zh", "马"),
        ("ko", "마"),
        ("fr", "pomme"),
        ("es", "pan"),
        ("sv", "mat"),
        ("pt", "pão"),
        ("pt-PT", "pão"),
        ("de", "Bär"),
        ("ja", "ま"),
        ("ja", "マ"),
    ] {
        let parts = words::parts(word, language).unwrap();
        assert_eq!(parts[1].shape, 1, "{language}");
        assert_eq!(parts[1].first, Some(word));
        assert!(parts[2..].iter().any(|part| part.shape >= 10), "{language}");
    }
    let shapes = |word| words::parts(word, "en").unwrap().into_iter().map(|part| part.shape).collect::<Vec<_>>();
    assert_eq!(shapes("phone"), [0, 2, 13, 14, 8, 0]);
    assert!(words::parts("山", "ja").is_err());
    assert!(words::parts("!!!", "en").is_err());
}

#[test]
fn rereads_the_transcript_and_preserves_hand_edits() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("word.wav");
    let output = file.with_extension("mouth.toml");
    let transcript = file.with_extension("txt");
    let wav = wave();
    fs::write(&file, &wav).unwrap();
    fs::write(dir.path().join("click.ogg"), []).unwrap();
    let text = "a \"i\"\n\\\x7f.";
    fs::write(&transcript, text).unwrap();
    assert_eq!(sources(&[dir.path().to_owned()]).unwrap(), std::slice::from_ref(&file));
    prepare(&file, None, Some("letters")).unwrap().unwrap();
    let generated = fs::read_to_string(&output).unwrap();
    let table = generated.parse::<toml::Table>().unwrap();
    assert_eq!(table["text"].as_str(), Some(text));
    assert_eq!(table["language"].as_str(), Some("letters"));
    assert_eq!(table["sound"].as_str().unwrap(), &blake3::hash(&wav).to_hex()[..32]);
    assert!(table["keys"].as_str().unwrap().starts_with("0.00 sil, "));
    fs::remove_file(&transcript).unwrap();
    prepare(&file, None, None).unwrap().unwrap();
    assert_eq!(fs::read_to_string(&output).unwrap(), generated);
    let manual = "keys = '0.00 sil, 0.05 aa'";
    fs::write(&output, manual).unwrap();
    assert!(prepare(&file, Some("other"), None).unwrap().is_none());
    assert_eq!(fs::read_to_string(&output).unwrap(), manual);
    for broken in ["sound = '", "sound = false", "sound = 'a'\ntext = 1"] {
        fs::write(&output, broken).unwrap();
        assert!(prepare(&file, None, None).is_err());
        assert_eq!(fs::read_to_string(&output).unwrap(), broken);
    }
    assert!(sources(&[file.clone(), file.with_extension("ogg")]).is_err());
}

#[test]
fn rejects_damage_and_impossible_timings() {
    let wav = wave();
    for extension in ["wav", "qoa", "ogg", "other"] {
        for bytes in [&wav[..0], &wav[..11], &wav[..39], &wav[..wav.len() - 1]] {
            let err = decode(extension, bytes).err().unwrap();
            assert!(!err.cause.is_empty() && !err.fix.is_empty());
        }
    }
    let mut short = recording();
    short.samples.truncate(3200);
    assert!(short.align("This line has many more words than will fit.", "en").is_err());
    for value in [0.0, f32::NAN] {
        short.samples.fill(value);
        assert!(short.align("a", "en").is_err());
    }
}

#[test]
fn warnings_name_the_word_and_its_time() {
    let mut line = recording().align("a i", "letters").unwrap();
    line.score = 0.4;
    for word in &mut line.words {
        word.score = 0.8;
    }
    line.words[1].score = 0.7;
    let when = format!("{:.2}s", line.words[1].start as f32 / 100.0);
    let warning = &line.warnings()[0];
    assert!(warning.contains("`i`") && warning.contains(&when));
    line.words[1].long = true;
    assert!(line.warnings()[0].contains("three times"));
    line.words[0].score = 0.49;
    assert_eq!(line.warnings().len(), 2);
}

#[test]
fn malformed_and_unpronounceable_text_has_a_fix() {
    for (text, language) in [("", "en"), ("!!!", "pt"), ("Hi", ""), ("Hi", "en?"), ("字", "letters")] {
        let fault = words::parts(text, language).err().unwrap();
        assert!(!fault.cause.is_empty() && !fault.fix.is_empty());
    }
}

#[test]
fn a_short_word_in_a_long_pause_keeps_its_start() {
    let mut padded = Recording { samples: vec![0.; 160000], rate: 16000 };
    padded.samples[80000..82400].copy_from_slice(&recording().samples[1600..4000]);
    let line = padded.align("a", "letters").unwrap();
    assert!(line.words[0].start.abs_diff(500) <= 2, "{:?}", line.words);
    assert!(line.words[0].end.abs_diff(515) <= 2, "{:?}", line.words);
}

#[test]
fn tone_markers_are_not_a_prefix_of_every_word() {
    for (word, language) in [("tone", "letters"), ("Töne", "de"), ("tones", "letters")] {
        let parts = words::parts(word, language).unwrap();
        assert_eq!(parts[1].first, Some(word));
        assert!(parts.iter().any(|part| part.shape >= 10));
    }
}

#[test]
fn sources_cannot_alias_a_destination() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("child")).unwrap();
    let wav = root.join("one.wav");
    fs::write(&wav, wave()).unwrap();
    fs::write(root.join("one.ogg"), []).unwrap();
    let collides = |other| sources(&[wav.clone(), other]).unwrap_err().cause.contains("share a mouth file");
    assert!(collides(root.join("child/../one.ogg")));
    #[cfg(any(windows, target_os = "macos"))]
    assert!(collides(root.join("ONE.ogg")));
    #[cfg(unix)]
    {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        symlink(root, root.join("alias")).unwrap();
        assert!(collides(root.join("alias/one.ogg")));
        let bad = root.join(std::ffi::OsStr::from_bytes(b"bad\xff.wav"));
        assert!(sources(&[bad]).unwrap_err().cause.contains("UTF-8"));
    }
}
