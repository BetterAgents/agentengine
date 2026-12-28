//! A player beside its files. The menu points at this folder through two links, so neither the
//! developer's home nor the player's has to appear in the desktop entry.
use super::{Plan, icon};
use agentengine_core::{Fault, Result};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;

// The build system may have a newer libc than the program needs. Ask the linked file instead.
// An export also works with a toolchain that does not include GNU binutils.
pub(super) fn glibc(player: &Path) -> Option<String> {
    let info = Command::new("readelf")
        .env("LC_ALL", "C")
        .args(["--wide", "--version-info"])
        .arg(std::path::absolute(player).ok()?)
        .output()
        .ok()?;
    if !info.status.success() {
        return None;
    }
    highest(std::str::from_utf8(&info.stdout).ok()?).map(str::to_owned)
}

fn highest(info: &str) -> Option<&str> {
    let (_, needs) = info.split_once("Version needs section")?;
    needs
        .lines()
        .filter_map(|line| {
            let version = line.split_once("Name: GLIBC_")?.1.split_whitespace().next()?;
            let parts = version.split('.').map(str::parse::<u32>).collect::<std::result::Result<Vec<_>, _>>().ok()?;
            (parts.len() > 1).then_some((parts, version))
        })
        .max()
        .map(|(_, version)| version)
}

// A desktop can pass the name of the file as %k. Others leave it out, including `gio launch`.
// Then follow the link in the applications menu. The shell receives both names as arguments.
const RUN: &str = r#"case $XDG_DATA_HOME in /*) d=$XDG_DATA_HOME;; *) d=$HOME/.local/share;; esac; case $2 in /*) f=$2;; *) f=$d/applications/$1;; esac; entry=$(readlink -e -- "$f") && exec "${entry%/*}/$(printf '%b' "$0")""#;

/// Exec itself is ASCII. Give printf the other bytes in octal, including any literal
/// backslash so that a name like a\n is taken as written.
fn player_name(name: &str) -> String {
    let mut encoded = String::new();
    for byte in name.bytes() {
        if byte.is_ascii() && byte != b'\\' {
            encoded.push(char::from(byte));
        } else {
            encoded += &format!("\\0{byte:03o}");
        }
    }
    encoded
}

/// First quote a whole argument of Exec, then escape the backslashes of the desktop string.
/// A literal percent must survive expansion of field codes too.
fn argument(word: &str) -> String {
    let mut quoted = String::from("\"");
    for c in word.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\").replace('%', "%%")
}

fn entry(plan: &Plan, program: &str) -> String {
    let title = plan.title.replace(char::is_control, " ").replace('\\', "\\\\");
    let title = if title.trim().is_empty() { plan.id.as_str() } else { title.trim() };
    format!(
        "[Desktop Entry]\nType=Application\nName={title}\nIcon={}\nExec=/bin/sh -c {} {} {}.desktop %k\n\
         Terminal=false\nCategories=Game;\n",
        plan.id,
        argument(RUN),
        argument(&player_name(program)),
        plan.id
    )
}

// Replace just these two files and leave any other contents of the folder alone. In particular,
// never open the destination for writing through a link left by an earlier installation.
fn put(file: &Path, bytes: &[u8]) -> Result<()> {
    let temp = file.with_file_name(format!(".desktop-{}.tmp", std::process::id()));
    let fault = |e: std::io::Error| {
        Fault::from(e).at(file.display().to_string(), 0).fix("check permissions or export to a new folder")
    };
    let mut copy = fs::File::create_new(&temp).map_err(fault)?;
    copy.write_all(bytes).and_then(|_| fs::rename(&temp, file)).map_err(|e| {
        let _ = fs::remove_file(&temp);
        fault(e)
    })
}

pub(super) fn identifier(id: &str) -> Result<()> {
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with(|c: char| c.is_ascii_digit())
            && part.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    };
    if !id.contains('.') || !id.split('.').all(valid) || id.len() + ".desktop".len() > 255 {
        return Err(Fault::new(format!("{id:?} cannot name a Linux desktop entry"))
            .at("Cargo.toml", 0)
            .fix("set identifier under [package.metadata.bundle] to a name such as org.example.Game"));
    }
    Ok(())
}

pub(super) fn desktop(plan: &Plan, player: &Path) -> Result<()> {
    let id = &plan.id;
    let launcher = player.with_file_name(format!("{id}.desktop"));
    let image = player.with_file_name(format!("{id}.png"));
    let name = player.file_name().and_then(|s| s.to_str()).filter(|s| !s.contains(char::is_control));
    let name = name.filter(|_| player != image && player != launcher).ok_or_else(|| {
        Fault::new("the program name cannot go in a desktop entry")
            .at(player.display().to_string(), 0)
            .fix("give the binary a name of letters, digits, - and _ in Cargo.toml")
    })?;
    let mut png = Vec::new();
    crate::picture::encode(&icon::sized(&plan.icon, 512, 1.), &mut png)?;
    put(&image, &png)?;
    put(&launcher, entry(plan, name).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::Pixels;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn the_highest_version_comes_from_required_symbols_in_numeric_order() {
        let symbols = "Version definition section\n  Name: GLIBC_9.99\nVersion needs section\n  Name: GLIBC_PRIVATE";
        assert_eq!(highest(symbols), None);
        let info = format!("{symbols}\n  Name: GLIBC_2.10.1  Flags: none\n  Name: GLIBC_2.10\n  Name: GLIBC_2.9");
        assert_eq!(highest(&info), Some("2.10.1"));
    }

    fn plan() -> Plan {
        Plan {
            id: "org.example.Test".into(),
            title: "Café \\ 100%\nExec=another".into(),
            version: "2.0.0".into(),
            icon: Pixels { width: 1, height: 1, rgba: vec![32, 64, 128, 255] },
        }
    }

    #[test]
    fn the_menu_finds_the_moved_player_with_or_without_a_file_name() -> Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path().canonicalize()?;
        let out = root.join("dist");
        fs::create_dir(&out)?;
        let name = r#"one $two `three` "4" %f \ é"#;
        let program = out.join(name);
        fs::write(&program, "#!/bin/sh\nprintf '%s' \"$0\"\n")?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let plan = plan();
        desktop(&plan, &program)?;
        let image = Pixels::read_png(out.join("org.example.Test.png"))?;
        assert_eq!((image.width, image.height), (512, 512));
        assert_eq!(&image.rgba[..4], plan.icon.rgba.as_slice());
        let moved = root.join("A player's %k & $HOME \"test\" `here` 日本語");
        fs::rename(&out, &moved)?;
        let launcher = moved.join("org.example.Test.desktop");
        let entry = fs::read_to_string(&launcher)?;
        assert!(entry.contains("Name=Café \\\\ 100% Exec=another\nIcon=org.example.Test\n"));
        assert_eq!(entry.lines().filter(|s| s.starts_with("Exec=")).count(), 1);
        assert!(entry.lines().find(|s| s.starts_with("Exec=")).unwrap().is_ascii());
        assert!(!entry.contains(root.to_str().unwrap()));
        fs::create_dir(root.join("applications"))?;
        let menu = root.join("applications/org.example.Test.desktop");
        symlink(&launcher, &menu)?;
        for via in [Some(launcher), Some(menu), Some("file:///menu".into()), None] {
            let mut shell = Command::new("/bin/sh");
            let result = shell
                .args(["-c", RUN])
                .arg(player_name(name))
                .arg("org.example.Test.desktop")
                .args(via)
                .env("XDG_DATA_HOME", &root)
                .current_dir("/")
                .output()?;
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
            assert_eq!(result.stdout, moved.join(name).as_os_str().as_encoded_bytes());
        }
        Ok(())
    }

    #[test]
    fn identifiers_and_links_cannot_redirect_the_export() -> Result<()> {
        let root = tempfile::tempdir()?;
        let player = root.path().join("game");
        for bad in ["../other", "org..Game", "org.1", "org.game\nExec=bad"] {
            assert!(identifier(bad).is_err());
        }
        identifier(&plan().id)?;
        let notes = root.path().join("notes");
        fs::write(&notes, "mine")?;
        symlink(&notes, root.path().join("org.example.Test.png"))?;
        desktop(&plan(), &player)?;
        desktop(&plan(), &player)?;
        assert_eq!(fs::read_to_string(notes)?, "mine");
        Ok(())
    }
}
