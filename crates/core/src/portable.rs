//! Names of files that every system can have, so that what somebody packs here also opens elsewhere, and that a reader
//! can see.
use crate::{Fault, Result};

/// What is wrong with the name of a file or folder, if anything.
pub fn unfit(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    let device = lower.split('.').next().unwrap_or("");
    let port = device.strip_prefix("com").or(device.strip_prefix("lpt"));
    Some(match name {
        "" => "is empty",
        _ if name.starts_with('.') => "begins with a dot",
        _ if name.ends_with([' ', '.']) => "ends with a space or a dot",
        _ if name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) => r#"has one of / \ : * ? " < > |"#,
        _ if matches!(device, "con" | "prn" | "aux" | "nul")
            || matches!(port.map(str::as_bytes), Some([b'1'..=b'9'])) =>
        {
            "is a name that Windows keeps for devices"
        }
        _ => return None,
    })
}

/// Whether a mod can have this name, which is also that of its folder. The game and the tools ask here.
pub fn mod_name(name: &str) -> Result<()> {
    let is_plain = name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'));
    let begins = name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric);
    if name.len() <= 64 && begins && is_plain && unfit(name).is_none() {
        return Ok(());
    }
    let short = &name[..name.floor_char_boundary(80)];
    let why = unfit(name).map(|why| format!(": it {why}")).unwrap_or_default();
    Err(Fault::new(format!("invalid mod name `{}`{why}", short.escape_debug()))
        .fix("use 1 to 64 ASCII letters, digits, '-' and '_', starting with a letter or digit"))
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

#[test]
fn a_name_fits_every_system() {
    for name in ["lamps", "2-quiet", "console", "com0", "com10", "a_b", &"a".repeat(64)] {
        assert_eq!(mod_name(name), Ok(()));
    }
    for name in
        ["", "-a", "_a", ".a", "a b", "a/b", "../a", "a.b", "ä", "con", "AUX", "nul", "com1", "Lpt9", &"a".repeat(65)]
    {
        assert!(mod_name(name).is_err_and(|fault| fault.cause.starts_with("invalid mod name")), "{name}");
    }
    assert!(unfit("con.toml").is_some() && unfit("a b.toml").is_none() && unfit("..").is_some());
}
