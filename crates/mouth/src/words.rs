//! Translate pronunciations to the fifteen controls used by a face.
//! Keep the original spelling for pointing out an uncertain part of the line.
use agentengine_core::{Fault, Result};
use piper::Phonemizer;
use piper_plus_g2p as piper;
use std::sync::LazyLock;

pub(crate) struct Part<'a> {
    pub shape: u8,
    pub first: Option<&'a str>,
    /// Expected duration, in 10 ms steps.
    pub length: f32,
}

const PAUSE: Part = Part { shape: 0, first: None, length: 0.0 };

fn speaker(language: &str) -> Result<Option<&'static dyn Phonemizer>> {
    // Loading the dictionaries once matters when doing a folder at a time.
    static EN: LazyLock<Result<piper::english::EnglishPhonemizer, piper::G2pError>> =
        LazyLock::new(piper::english::EnglishPhonemizer::new_bundled);
    static ZH: LazyLock<Result<piper::chinese::ChinesePhonemizer, piper::G2pError>> =
        LazyLock::new(piper::chinese::ChinesePhonemizer::new_bundled);
    let bad = |e: &piper::G2pError| {
        Fault::new(format!("cannot read the {language} dictionary: {e}"))
            .fix("reinstall agentengine or use --language letters")
    };
    let language = language.to_ascii_lowercase();
    Ok(Some(match language.split(['-', '_']).next().unwrap_or_default() {
        "en" => EN.as_ref().map_err(bad)?,
        "zh" => ZH.as_ref().map_err(bad)?,
        "es" => &piper::spanish::SpanishPhonemizer,
        "fr" => &piper::french::FrenchPhonemizer,
        "ko" => &piper::korean::KoreanPhonemizer,
        "pt" if matches!(language.as_str(), "pt-pt" | "pt_pt") => &piper::portuguese::EuropeanPortuguesePhonemizer,
        "pt" => &piper::portuguese::PortuguesePhonemizer,
        "sv" => &piper::swedish::SwedishPhonemizer,
        _ => return Ok(None),
    }))
}

fn ipa(tokens: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for token in tokens {
        // Some backends return a single private-use character for a whole
        // diphthong, a long vowel, a tone mark or an aspirated consonant.
        let token = token.parse::<char>().ok().and_then(piper::token_map::pua_to_token).unwrap_or(token);
        if matches!(token, "tone1" | "tone2" | "tone3" | "tone4" | "tone5") {
            continue;
        }
        if token == "y_vowel" {
            out.push(14);
            continue;
        }
        if token == "rr" {
            out.push(9);
            continue;
        }
        for ch in token.chars() {
            let shape = match ch {
                'p' | 'b' | 'm' => 1,
                'f' | 'v' | 'ɸ' | 'β' => 2,
                'θ' | 'ð' => 3,
                't' | 'd' | 'ʈ' | 'ɖ' => 4,
                'k' | 'ɡ' | 'g' | 'ŋ' | 'h' | 'ɦ' | 'x' | 'ɣ' | 'ç' | 'ʔ' => 5,
                'ʃ' | 'ʒ' | 'ɕ' | 'ʂ' | 'ʐ' | 'ʑ' | 'ɧ' => 6,
                's' | 'z' => 7,
                'n' | 'ɱ' | 'l' | 'ʎ' | 'ɲ' | 'ɳ' | 'ɫ' | 'ɭ' => 8,
                'ɹ' | 'ɻ' | 'ɾ' | 'r' | 'ʁ' | 'ɚ' | 'ɜ' => 9,
                'a' | 'ɑ' | 'æ' | 'ʌ' | 'ə' | 'ɐ' => 10,
                'ɛ' | 'e' | 'œ' => 11,
                'ɪ' | 'i' | 'j' | 'ɨ' => 12,
                'ɔ' | 'ɒ' | 'o' | 'ɤ' | 'ɵ' => 13,
                'ʊ' | 'u' | 'w' | 'ɯ' | 'ʉ' | 'y' | 'ø' | 'ɥ' | 'ʏ' => 14,
                _ => continue, // stress, length and other diacritics
            };
            // The stop and release of e.g. tʃ are a single sound.
            if shape == 6 && out.last() == Some(&4) {
                out.pop();
            }
            out.push(shape);
        }
    }
    out
}

/// Hiragana and katakana have the same order. The dictionary for kanji is not bundled.
fn kana(ch: char) -> Option<&'static str> {
    const ROWS: [&str; 86] = [
        "a", "a", "i", "i", "u", "u", "e", "e", "o", "o", "ka", "ga", "ki", "gi", "ku", "gu", "ke", "ge", "ko", "go",
        "sa", "za", "ʃi", "ʒi", "su", "zu", "se", "ze", "so", "zo", "ta", "da", "tʃi", "ʒi", "", "tsu", "zu", "te",
        "de", "to", "do", "na", "ni", "nu", "ne", "no", "ha", "ba", "pa", "hi", "bi", "pi", "fu", "bu", "pu", "he",
        "be", "pe", "ho", "bo", "po", "ma", "mi", "mu", "me", "mo", "ja", "ja", "ju", "ju", "jo", "jo", "ra", "ri",
        "ru", "re", "ro", "wa", "wa", "i", "e", "o", "n", "vu", "ka", "ke",
    ];
    let base = if ch >= 'ァ' { 'ァ' } else { 'ぁ' };
    ROWS.get((ch as usize).checked_sub(base as usize)?).copied()
}

fn letters(word: &str) -> Result<Vec<u8>> {
    let mut s = String::new();
    for c in word.chars().flat_map(char::to_lowercase) {
        if let Some(k) = kana(c) {
            s.push_str(k);
            continue;
        }
        let letter = match c {
            'á' | 'à' | 'â' | 'ã' | 'å' | 'ā' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ä' | 'ē' => 'e',
            'í' | 'ì' | 'î' | 'ï' | 'ī' | 'y' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'ō' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ū' => 'u',
            'ñ' => 'n',
            'ß' | 'ś' | 'ç' => 's',
            'š' | 'č' => 'ʃ',
            'q' => 'k',
            'x' => {
                s.push('k');
                's'
            }
            'a'..='z' | 'æ' | 'œ' | 'ø' | 'ð' => c,
            'ー' | '’' | '\'' | '\u{300}'..='\u{36f}' => continue,
            _ => {
                return Err(Fault::new(format!("no pronunciation for `{word}`"))
                    .fix("spell out the sounds in Latin letters or Japanese kana"));
            }
        };
        s.push(letter);
    }
    let sounds = s
        .replace("sch", "ʃ")
        .replace("sh", "ʃ")
        .replace("ch", "ʃ")
        .replace("th", "θ")
        .replace("ph", "f")
        .replace("ng", "ŋ")
        .replace('c', "k");
    Ok(ipa(&[sounds]))
}

pub(crate) fn parts<'a>(text: &'a str, language: &str) -> Result<Vec<Part<'a>>> {
    if text.len() > 16384 {
        return Err(Fault::new("too much text for one line").fix("split the recording and its text into shorter lines"));
    }
    if language.is_empty()
        || language.len() > 64
        || !language.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(Fault::new("invalid language name").fix("use a language code such as en, pt-PT, or letters"));
    }
    let speaker = speaker(language)?;
    let mut parts = vec![PAUSE];
    for word in text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '\'' | '’' | '\u{300}'..='\u{36f}'))) {
        let word = word.trim_matches(['\'', '’']);
        if word.is_empty() {
            continue;
        }
        if word.chars().count() > 256 {
            return Err(Fault::new("a word is over 256 letters long").fix("separate the words in the transcript"));
        }
        let mut shapes = Vec::new();
        if let Some(speaker) = speaker {
            let (tokens, _) = speaker.phonemize_with_prosody(&word.replace('’', "'")).map_err(|e| {
                Fault::new(format!("cannot pronounce `{word}`: {e}")).fix("spell the word as it sounds")
            })?;
            shapes = ipa(&tokens);
        }
        if shapes.is_empty() {
            shapes = letters(word)?;
        }
        if shapes.is_empty() {
            return Err(Fault::new(format!("no sounds in `{word}`")).fix("write the word as it sounds"));
        }
        for (i, &shape) in shapes.iter().enumerate() {
            let length = match shape {
                3 | 4 => 5.0,
                6 | 7 => 9.0,
                10.. if shapes.get(i + 1).is_none_or(|&next| next < 10) && (i == 0 || shapes[i - 1] < 10) => 9.0,
                _ => 6.0,
            };
            parts.push(Part { shape, first: (i == 0).then_some(word), length });
        }
        parts.push(PAUSE);
    }
    if parts.len() == 1 {
        return Err(Fault::new("the line has no words").fix("give the words exactly as they are spoken"));
    }
    Ok(parts)
}
