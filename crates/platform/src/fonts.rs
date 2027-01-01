//! Resolve a missing scalar to an installed outline font. The caller caches
//! results and keeps the file bytes alive for its own shaping library.
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;

/// A file with this letter and the index of the font in it. Chinese, Japanese and Korean share codes for letters that they
/// write differently, so the language counts: `ja`, `ko`, `zh-Hans`, `zh-Hant`, `zh-HK`. Empty: that of the player.
///
/// The system takes milliseconds for a new character. All threads share the answers, so the
/// window has the one that the layout of the page asked for before.
pub fn system_font(ch: char, language: &str) -> Option<(PathBuf, u32)> {
    type Known = BTreeMap<String, BTreeMap<char, Option<(PathBuf, u32)>>>;
    static KNOWN: Mutex<Known> = Mutex::new(BTreeMap::new());
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if !known.contains_key(language) {
        // Nobody reads so many, but a name can come from anywhere.
        if known.len() >= 32 {
            known.clear();
        }
        known.insert(language.to_owned(), BTreeMap::new());
    }
    known.get_mut(language)?.entry(ch).or_insert_with(|| lookup(ch, language)).clone()
}
fn lookup(ch: char, language: &str) -> Option<(PathBuf, u32)> {
    #[cfg(target_os = "linux")]
    return linux::lookup(ch, language);
    #[cfg(target_os = "macos")]
    return mac::lookup(ch, language);
    #[cfg(windows)]
    return win::lookup(ch, language);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (ch, language);
        None
    }
}

#[test]
#[cfg(any(target_os = "macos", windows))]
fn resolves_installed_face() {
    let (path, _) = system_font('Ж', "").expect("system Cyrillic font");
    assert!(path.is_file());
}

#[test]
#[cfg(target_os = "macos")]
fn each_language_has_a_font_with_outlines() {
    let files = ["ja", "ko", "zh-Hans", "zh-Hant", "zh-HK"].map(|language| {
        let ch = if language == "ko" { '한' } else { '直' };
        system_font(ch, language).unwrap_or_else(|| panic!("no font for {language}"))
    });
    // Each writes this letter in its own way.
    assert!(files[0] != files[2] && files[2] != files[3] && files[0] != files[3], "{files:?}");
    // These have only pictures, which nobody here can draw.
    assert_eq!(system_font('🦀', ""), None);
}
