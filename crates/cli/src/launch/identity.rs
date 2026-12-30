//! macOS keeps the compiled shaders of a program under its identifier. All programs without one share a single store,
//! where others push them out, and the next first picture waits until all of them are compiled again.
use crate::process::ask;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The program for players has the same identifier without it, so its shaders lie elsewhere.
const ENDING: &str = ".development";
/// Some hundred edits of a shader. One more first picture that compiles all of them costs seconds, once.
const LARGEST: u64 = 256 * MB;
const MB: u64 = 1_000_000;
/// Where Metal writes in the folder of an identifier. All else there is not ours.
const STORE: &str = "com.apple.metal";

/// Who a kept program is for macOS.
#[derive(Debug, PartialEq)]
pub struct Identity {
    pub id: String,
    name: String,
}

impl Identity {
    /// Of a program of the package in this folder. Those of one identifier share their shaders.
    pub fn of(root: &Path, program: &str) -> Self {
        let text = fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
        let cargo: toml::Table = text.parse().unwrap_or_default();
        let package = cargo.get("package");
        let find = |path: &[&str]| path.iter().try_fold(package?, |table, key| table.get(key))?.as_str();
        // It is the name of a folder too, here and in the caches of the user. Most disks of a Mac take `Ship` for
        // `ship`, and nothing else here does.
        let plain = |text: &str| {
            let whole = text.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '-' });
            whole.collect::<String>().to_lowercase().trim_matches('.').chars().take(150).collect::<String>()
        };
        let own = find(&["metadata", "bundle", "identifier"]).map(plain).filter(|id| !id.is_empty());
        let name = own.as_ref().and_then(|_| find(&["name"])).unwrap_or(program).to_owned();
        let id = own.unwrap_or_else(|| format!("local.{}", plain(program)));
        Self { id: id + ENDING, name }
    }

    /// The folder for the program of one build. macOS finds the list from there, and needs no seal and no other ending.
    /// The list comes first and then stays, so that a program there never runs without it or with another one.
    /// Metal compiles its libraries once more for a path of another length, so all builds of a game have one length.
    pub fn place(&self, bin: &Path, build: &str) -> io::Result<PathBuf> {
        let mut place = bin.to_owned();
        for part in [&self.id, build, "Contents", "MacOS"] {
            place.push(part);
            match fs::create_dir(&place) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                _ if is_real(&place) => {}
                _ => {
                    let cause = format!("{} is a link or a file", place.display());
                    return Err(io::Error::new(io::ErrorKind::NotADirectory, cause));
                }
            }
        }
        let file = place.with_file_name("Info.plist");
        if !file.exists() {
            let next = bin.join(".next-list");
            // It could be a link, and what that leads to is not ours.
            if let Err(e) = fs::remove_file(&next)
                && e.kind() != io::ErrorKind::NotFound
            {
                return Err(e);
            }
            fs::write(&next, self.list())?;
            fs::rename(next, file)?;
        }
        Ok(place)
    }

    fn list(&self) -> String {
        let plain = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let texts = [
            ("CFBundleIdentifier", self.id.as_str()),
            ("CFBundleName", &self.name),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleInfoDictionaryVersion", "6.0"),
            // A program that opens the microphone without a reason is ended.
            ("NSMicrophoneUsageDescription", "Talk to the other players in your room."),
        ];
        let texts = texts.map(|(key, text)| format!("\t<key>{key}</key>\n\t<string>{}</string>\n", plain(text)));
        // Without the last one a window could be drawn with half of the pixels and enlarged.
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n{}\
             \t<key>NSHighResolutionCapable</key>\n\t<true/>\n</dict>\n</plist>\n",
            texts.concat()
        )
    }
}

/// Whether the manifest of a game, or that of its workspace, turns on the feature `voice`. Such a game starts without an
/// identity until somebody has tried the microphone with one. macOS then asks for the game and not for the terminal, and
/// it ends a program whose list does not say why it wants to listen.
pub fn has_voice(root: &Path) -> bool {
    /// Only lists of features count. A path or a member can have the same name.
    fn turns_on(table: &toml::Table, inside: bool) -> bool {
        table.iter().any(|(key, value)| match value {
            toml::Value::Array(all) if inside || key == "features" => {
                all.iter().filter_map(toml::Value::as_str).any(|name| name == "voice" || name.ends_with("/voice"))
            }
            toml::Value::Table(table) => turns_on(table, key == "features"),
            _ => false,
        })
    }
    for folder in root.ancestors() {
        let text = fs::read_to_string(folder.join("Cargo.toml")).unwrap_or_default();
        let cargo: toml::Table = text.parse().unwrap_or_default();
        if turns_on(&cargo, false) {
            return true;
        }
        if cargo.contains_key("workspace") {
            break;
        }
    }
    false
}

/// Whether it is a folder and no link to one.
pub fn is_real(folder: &Path) -> bool {
    folder.symlink_metadata().is_ok_and(|data| data.is_dir())
}

/// The folder of a build goes with its program, and that of an identifier with its last build. If anything else is
/// there, it stays. `true` if no program is there now.
pub fn leave(place: &Path) -> bool {
    if fs::remove_dir(place).is_err_and(|e| e.kind() != io::ErrorKind::NotFound) {
        return false;
    }
    let _ = fs::remove_file(place.with_file_name("Info.plist"));
    let _ = place.ancestors().skip(1).take(3).try_for_each(fs::remove_dir);
    true
}

/// The identifiers of the programs that are kept for this game.
pub fn known(root: &Path) -> Vec<String> {
    let mut ids = folders(&root.join(".x/bin"));
    ids.retain(|id| is_ours(id));
    ids
}

/// The names of the folders there, without links.
pub fn folders(place: &Path) -> Vec<String> {
    let entries = fs::read_dir(place).into_iter().flatten().flatten();
    let real = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let mut names: Vec<String> = real.filter_map(|entry| entry.file_name().into_string().ok()).collect();
    names.sort();
    names
}

pub fn is_ours(id: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-';
    id.strip_suffix(ENDING).is_some_and(|own| !own.is_empty() && !own.starts_with('.')) && id.chars().all(plain)
}

fn caches() -> Option<PathBuf> {
    let place = PathBuf::from(ask("getconf", &["DARWIN_USER_CACHE_DIR"])?.trim());
    place.is_absolute().then_some(place)
}

/// The store of an identifier, if it is there and no link leads elsewhere.
fn store(caches: &Path, id: &str) -> Option<PathBuf> {
    let own = caches.join(id);
    let store = own.join(STORE);
    (is_ours(id) && is_real(&own) && is_real(&store)).then_some(store)
}

fn size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let one = |entry: fs::DirEntry| match entry.metadata() {
        Ok(data) if data.is_dir() => size(&entry.path()),
        Ok(data) => data.len(),
        Err(_) => 0,
    };
    entries.map(one).sum()
}

/// For `doctor`: where the compiled shaders of a game are, and how much.
pub fn told(root: &Path) -> Option<String> {
    let caches = caches()?;
    let stores: Vec<_> = known(root).iter().filter_map(|id| store(&caches, id)).collect();
    let lines = stores.iter().map(|store| format!("{:.1} MB in {}", size(store) as f64 / MB as f64, store.display()));
    let lines = lines.collect::<Vec<_>>().join("\n  ");
    let most = LARGEST / MB;
    let when = format!("`run` clears that of its own game above {most} MB, if none of it runs. `restart` never does");
    (!lines.is_empty()).then(|| format!("{lines}\n  {when}"))
}

/// Before a game starts where none ran: a store that has grown too large begins anew.
pub fn tidy(id: &str) {
    if let Some(caches) = caches() {
        clear(&caches, id, LARGEST, || {
            let own = std::process::id();
            ask("ps", &["-A", "-ww", "-o", "pid=,comm="]).is_some_and(|all| is_idle(&all, own, id))
        });
    }
}

fn clear(caches: &Path, id: &str, largest: u64, idle: impl FnOnce() -> bool) -> bool {
    let Some(store) = store(caches, id) else { return false };
    // Under another name first. A game that starts at this moment makes a new one, and never reads half of the old.
    let old = store.with_extension("metal-old");
    // Somebody was interrupted. This goes, and of a link only the link.
    let _ = fs::remove_dir_all(&old);
    size(&store) > largest && idle() && fs::rename(&store, &old).and_then(|()| fs::remove_dir_all(&old)).is_ok()
}

/// Whether nobody runs a program of this identifier, in whatever folder. Only a list with this process is trusted.
fn is_idle(all: &str, own: u32, id: &str) -> bool {
    let inside = format!("/.x/bin/{id}/");
    all.lines().any(|line| line.split_whitespace().next() == Some(&own.to_string())) && !all.contains(&inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(cargo: &str) -> Identity {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("Cargo.toml"), cargo).unwrap();
        Identity::of(root.path(), "ship")
    }

    #[test]
    fn an_identifier_is_that_of_the_game_with_an_ending_of_ours() {
        let of = |id: &str| {
            let one = identity(&format!("[package]\nname = \"sea\"\n[package.metadata.bundle]\nidentifier = {id:?}"));
            assert!(is_ours(&one.id) && one.id != id, "{one:?}");
            (one.id, one.name)
        };
        // All programs of the package share it, so the list names the package.
        assert_eq!(of("org.ex.sea"), ("org.ex.sea.development".into(), "sea".into()));
        assert_eq!(of("../../A b/é"), ("-..-a-b--.development".into(), "sea".into()));
        assert!(of("org.ex.Sea") == of("org.ex.sea") && !is_ours("org.ex.Sea.development"));
        assert_eq!(of("org.ex.development").0, "org.ex.development.development");
        assert!(of(&"x".repeat(900)).0.len() < 255);
        // Without one, with a useless one or without a file that can be read, each program has its own.
        for cargo in ["", "[package", "[package]\nname = \"sea\"", "[package.metadata.bundle]\nidentifier = \"..\""] {
            assert_eq!(identity(cargo), Identity { id: "local.ship.development".into(), name: "ship".into() });
        }
    }

    #[test]
    fn a_voice_is_found_wherever_a_manifest_turns_it_on() {
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("games/ship");
        fs::create_dir_all(&game).unwrap();
        let write = |folder: &Path, text: &str| fs::write(folder.join("Cargo.toml"), text).unwrap();
        for (own, workspace, voice) in [
            ("[dependencies]\nagentengine-game = { features = [\"physics\", \"voice\"] }", "", true),
            ("[dependencies.agentengine-game]\nfeatures = [\"voice\"]", "", true),
            ("[features]\ndefault = [\"talk\"]\ntalk = [\"agentengine-game/voice\"]", "", true),
            ("[target.'cfg(unix)'.dependencies]\nagentengine-game = { features = [\"voice\"] }", "", true),
            ("[dependencies]", "[workspace.dependencies]\nagentengine-game = { features = [\"voice\"] }", true),
            (
                "[dependencies]\nagentengine-game = { features = [\"physics\"] }",
                "[workspace]\nmembers = [\"voice\", \"crates/voice\"]\n[workspace.dependencies]\nvoice = { path = \"crates/voice\" }",
                false,
            ),
            // A workspace of its own does not look further up.
            ("[workspace]", "[workspace.dependencies]\nagentengine-game = { features = [\"voice\"] }", false),
            ("[package]\nname = \"voice\"", "", false),
            ("[broken", "", false),
        ] {
            write(&game, own);
            write(folder.path(), workspace);
            assert_eq!(has_voice(&game), voice, "{own}\n{workspace}");
        }
    }

    #[test]
    fn macos_reads_the_list_and_it_stays_with_its_build() {
        let bin = tempfile::tempdir().unwrap();
        let one = |name: &str| Identity { id: "local.ship.development".into(), name: name.into() };
        let place = one("Cats & <Dogs>").place(bin.path(), "1-18").unwrap();
        assert!(place.ends_with("local.ship.development/1-18/Contents/MacOS") && place.is_dir());
        let file = place.with_file_name("Info.plist");
        let read = |key: &str| {
            let words = ["-extract", key, "raw", "-o", "-", file.to_str().unwrap()];
            ask("plutil", &words).unwrap().trim().to_owned()
        };
        assert_eq!(read("CFBundleName"), "Cats & <Dogs>");
        assert_eq!(read("CFBundleIdentifier"), "local.ship.development");
        assert!(read("NSMicrophoneUsageDescription").starts_with("Talk"));
        // A game may run from there.
        assert_eq!(one("Ship").place(bin.path(), "1-18").unwrap(), place);
        assert_eq!(read("CFBundleName"), "Cats & <Dogs>");
        let next = one("Ship").place(bin.path(), "2-18").unwrap();
        assert!(fs::read_to_string(next.with_file_name("Info.plist")).unwrap().contains(">Ship<"));
    }

    #[test]
    fn nothing_is_written_through_a_link() {
        let folder = tempfile::tempdir().unwrap();
        let (bin, theirs) = (folder.path().join("bin"), folder.path().join("theirs"));
        fs::create_dir_all(theirs.join("1-18")).unwrap();
        fs::create_dir(&bin).unwrap();
        let note = theirs.join("note");
        fs::write(&note, "mine").unwrap();
        let link = |from: &Path, to: &Path| std::os::unix::fs::symlink(from, to).unwrap();
        let one = Identity { id: "local.ship.development".into(), name: "ship".into() };
        let own = bin.join(&one.id);
        let refused = || one.place(&bin, "1-18").is_err_and(|e| e.kind() == io::ErrorKind::NotADirectory);
        link(&theirs, &own);
        assert!(refused() && known(folder.path()).is_empty());
        fs::remove_file(&own).unwrap();
        fs::create_dir(&own).unwrap();
        link(&theirs, &own.join("1-18"));
        assert!(refused());
        fs::remove_file(own.join("1-18")).unwrap();
        link(&note, &bin.join(".next-list"));
        let place = one.place(&bin, "1-18").unwrap();
        assert!(place.with_file_name("Info.plist").symlink_metadata().unwrap().is_file());
        assert_eq!(fs::read_to_string(note).unwrap(), "mine");
        assert_eq!(fs::read_dir(theirs.join("1-18")).unwrap().count(), 0);
    }

    #[test]
    fn only_a_large_store_of_ours_that_nobody_uses_is_cleared() {
        let caches = tempfile::tempdir().unwrap();
        let make = |id: &str| {
            let deep = caches.path().join(id).join(STORE).join("32024");
            fs::create_dir_all(&deep).unwrap();
            fs::write(deep.join("functions.data"), [7; 100]).unwrap();
            fs::write(caches.path().join(id).join("other"), "").unwrap();
            caches.path().join(id).join(STORE)
        };
        let ours = make("local.ship.development");
        let half = ours.with_file_name("com.apple.metal-old");
        fs::create_dir(&half).unwrap();
        fs::write(half.join("functions.data"), "").unwrap();
        let clear = |id: &str, largest, idle| clear(caches.path(), id, largest, || idle);
        assert!(!clear("local.ship.development", 100, true) && !clear("local.ship.development", 99, false));
        assert!(ours.join("32024/functions.data").is_file() && !half.exists());
        assert!(clear("local.ship.development", 99, true));
        assert!(!ours.exists() && ours.with_file_name("other").is_file());
        assert_eq!(fs::read_dir(ours.parent().unwrap()).unwrap().count(), 1);

        // That of the players, the shared one, and what a link leads to.
        let players = make("local.ship");
        let shared = make("elsewhere");
        for id in ["local.ship", "elsewhere", "", ".development", "../elsewhere", "a/../local.ship.development"] {
            assert!(!clear(id, 0, true), "{id}");
        }
        let link = |from: &Path, name: &str| std::os::unix::fs::symlink(from, caches.path().join(name)).unwrap();
        link(&caches.path().join("elsewhere"), "local.a.development");
        fs::create_dir(caches.path().join("local.b.development")).unwrap();
        link(&shared, "local.b.development/com.apple.metal");
        assert!(!clear("local.a.development", 0, true) && !clear("local.b.development", 0, true));
        assert!(players.is_dir() && shared.join("32024/functions.data").is_file());
    }

    #[test]
    fn a_game_of_the_same_identifier_in_any_folder_keeps_the_store() {
        let id = "local.ship.development";
        let game = "  7 /a b/other/.x/bin/local.ship.development/1-18/Contents/MacOS/ship\n";
        assert!(!is_idle(&format!("  1 /sbin/launchd\n 42 agentengine\n{game}"), 42, id));
        assert!(is_idle(&format!("  1 /sbin/launchd\n 42 agentengine\n{}", game.replace("ship.", "boat.")), 42, id));
        // An answer that is cut proves nothing.
        assert!(!is_idle("", 42, id) && !is_idle("  1 /sbin/launchd\n", 42, id));
        let own = std::process::id();
        assert!(is_idle(&ask("ps", &["-A", "-ww", "-o", "pid=,comm="]).unwrap(), own, "local.nobody.development"));
    }
}
