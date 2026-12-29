//! What a mod asks for, what the player chose and what is actually mounted are three different things.
use super::{bad, named, package};
use agentengine_core::{Fault, Result};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(super) const MAX_MODS: usize = 256;
const PREFERENCES: usize = 1 << 20;
/// So many `*` in one key of a right.
const STARS: usize = 4;

/// A mod's mod.toml. A declaration alone never activates files or code.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Portable installation name, also the name of the folder or the stem of the pack.
    pub name: String,
    /// Semantic version of the mod.
    pub version: String,
    /// Exact `Game::NAME`.
    pub game: String,
    /// Compatible game versions, for example `"1.4"` or `"=1.4.3"`.
    #[serde(default)]
    pub needs: Option<String>,
    /// Other enabled mods that have to come first.
    #[serde(default)]
    pub after: Vec<String>,
    /// The author's description.
    #[serde(default)]
    pub about: String,
    /// As written by the author. This is no proof of identity.
    #[serde(default)]
    pub author: String,
    /// What its code can be told, with the values that count when nobody says anything else.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// The code, and what it wants to do.
    #[serde(default)]
    pub code: Option<Code>,
}

/// The part `[code]` of a mod.toml. It asks, and the game and the player decide.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    /// A .wasm file beside mod.toml.
    pub file: String,
    /// Paths of the state that it sees, such as `world/*/health`.
    #[serde(default)]
    pub reads: Vec<String>,
    /// Commands of the game that it sends, by their names.
    #[serde(default)]
    pub sends: Vec<String>,
    /// `spawn:PREFAB`, `write:PATH`, `remove:ENTITY`, `play` and `tell`.
    #[serde(default)]
    pub does: Vec<String>,
    /// Questions of the game that it answers.
    #[serde(default)]
    pub answers: Vec<String>,
    /// It is called every so many ticks.
    #[serde(default = "one")]
    pub every: u32,
}

fn one() -> u32 {
    1
}

/// One enabled mod.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// The installed name.
    pub name: String,
    /// Allow its file layer.
    #[serde(default)]
    pub files: bool,
    /// Allow its code. Without it nothing of that runs, also if the mod has files too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<Consent>,
    /// Other values for its settings.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
}

/// The player's yes to the code of a mod.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Consent {
    /// To this code with these rights, and to nothing else that comes under the same name.
    Exact {
        /// Of the name, the code and the rights.
        digest: String,
        /// What was allowed, to show later what is new.
        rights: Code,
    },
    /// To whatever lies in this folder, for whoever writes the mod. Only a development build reads folders.
    Folder(PathBuf),
    /// For one run, by [`Choice::with_code`]. It cannot be saved.
    #[serde(skip)]
    #[doc(hidden)]
    Once(Once),
}

/// Nobody else can make one.
#[derive(Clone, Debug, PartialEq)]
pub struct Once(());

impl Consent {
    /// To what the player has seen. Whoever writes a mod builds it again and again, so a folder counts as a whole.
    pub(super) fn to(digest: &str, rights: Code, path: &Path) -> Result<Self> {
        #[cfg(not(feature = "packaged"))]
        if path.is_dir() {
            return Ok(Self::Folder(std::fs::canonicalize(path)?));
        }
        let _ = path;
        Ok(Self::Exact { digest: digest.into(), rights })
    }
    /// Whether the player has allowed this code, which lies there.
    pub(super) fn is_for(&self, digest: &str, path: &Path) -> bool {
        match self {
            Self::Exact { digest: own, .. } => own == digest,
            // Only a development build reads folders.
            Self::Folder(folder) => {
                !cfg!(feature = "packaged")
                    && path.is_dir()
                    && std::fs::canonicalize(path).is_ok_and(|own| own == *folder)
            }
            Self::Once(_) => !cfg!(feature = "packaged"),
        }
    }
}

impl Choice {
    /// Enable its files.
    pub fn files(name: impl Into<String>) -> Self {
        Self { name: name.into(), files: true, ..Self::default() }
    }
    /// Enable its files and its code for one run, such as a test or one with `--with-mods`. No player is asked.
    #[cfg(not(feature = "packaged"))]
    pub fn with_code(name: impl Into<String>) -> Self {
        Self { code: Some(Consent::Once(Once(()))), ..Self::files(name) }
    }
}

/// Local preferences, in the player's order. A missing file means nothing is enabled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Ties in `after` are resolved in this order, from lowest priority to highest.
    pub active: Vec<Choice>,
}

/// The identity saved for a file layer. The digest covers its files and their interpretation.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// The mod name.
    pub name: String,
    /// The exact mod version.
    pub version: String,
    /// A lower-case BLAKE3 digest.
    pub digest: String,
}

pub(super) fn check_name(name: &str) -> Result<()> {
    if name.len() > 64
        || !name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        || agentengine_assets::Assets::check_mod_path(&format!("{name}.mod")).is_err()
    {
        return Err(Fault::new(format!("invalid mod name `{name}`"))
            .fix("use 1 to 64 ASCII letters, digits, '-' and '_', starting with a letter or digit"));
    }
    Ok(())
}

fn version(text: &str) -> Result<Version> {
    if text.len() > 128 {
        return Err(bad("a mod version exceeds 128 bytes"));
    }
    Version::parse(text).map_err(|_| bad(format!("invalid version `{text}`, expected major.minor.patch")))
}

fn check_settings(values: &Map<String, Value>) -> Result<()> {
    fn valid(value: &Value, depth: usize) -> bool {
        depth <= 16
            && match value {
                Value::Object(map) => map.iter().all(|(k, v)| !k.is_empty() && k.len() <= 128 && valid(v, depth + 1)),
                Value::Array(items) => items.iter().all(|v| valid(v, depth + 1)),
                Value::Null => false,
                _ => true,
            }
    }
    if values.iter().any(|(k, v)| k.is_empty() || k.len() > 128 || !valid(v, 0)) {
        return Err(bad("mod settings need names of at most 128 bytes and finite values at most 16 levels deep"));
    }
    Ok(())
}

impl Code {
    fn check(&self) -> Result<()> {
        if !self.file.ends_with(".wasm")
            || self.file.len() > 256
            || self.file.contains(['/', '\\'])
            || self.file.starts_with('.')
            || agentengine_assets::Assets::check_mod_path(&format!("{}.bin", self.file)).is_err()
        {
            return Err(bad("give the name of a .wasm file beside mod.toml in `code.file`"));
        }
        if self.every == 0 {
            return Err(bad("`code.every` must be at least one tick"));
        }
        for list in [&self.reads, &self.sends, &self.does, &self.answers] {
            let mut known = BTreeSet::new();
            // The player reads them in a question. So they are no sentences and look like nothing else.
            let fits = |c: char| c.is_ascii_alphanumeric() || "-_.*#:/".contains(c);
            if let Some(right) =
                list.iter().find(|right| !right.contains(agentengine_assets::hidden) && !right.chars().all(fits))
            {
                let short = &right[..right.floor_char_boundary(64)];
                return Err(Fault::new(format!(
                    "`{short}` in `[code]` has other characters than letters, digits and `-_.*#:/`"
                ))
                .fix("write `*` for each part of a name with others, such as `old*lamp` for `old lamp`"));
            }
            // Each takes its time wherever the right is compared with a name.
            if let Some(right) = list.iter().find(|right| right.split('/').any(|key| key.matches('*').count() > STARS))
            {
                let short = &right[..right.floor_char_boundary(64)];
                return Err(Fault::new(format!("`{short}` in `[code]` has more than {STARS} `*` between two `/`"))
                    .fix("write one `*` for several parts of a name"));
            }
            let wrong = |right: &String| right.is_empty() || right.len() > 512 || !right.chars().all(fits);
            if list.len() > 256 || list.iter().any(|right| wrong(right) || !known.insert(right)) {
                return Err(bad("a list in `[code]` has at most 256 different texts of 1 to 512 visible bytes"));
            }
        }
        Ok(())
    }
}

impl Manifest {
    /// Parse and check the declaration.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > package::MANIFEST {
            return Err(bad("mod.toml exceeds 64 KiB").at("mod.toml", 0));
        }
        let mut manifest: Self =
            agentengine_core::table::parse("mod.toml", text).map_err(|mut errors| errors.swap_remove(0))?;
        manifest.check().map_err(|f| f.at("mod.toml", 0))?;
        for text in [&mut manifest.about, &mut manifest.author] {
            *text = agentengine_assets::shown(text);
        }
        Ok(manifest)
    }
    fn check(&self) -> Result<()> {
        check_name(&self.name)?;
        version(&self.version)?;
        if self.game.is_empty() || self.game.len() > 256 || self.game.contains(agentengine_assets::hidden) {
            return Err(bad("expected the exact game name in `game`"));
        }
        if let Some(needs) = &self.needs {
            VersionReq::parse(needs).map_err(|_| bad(format!("invalid game version requirement `{needs}`")))?;
        }
        let mut names = BTreeSet::new();
        for name in &self.after {
            check_name(name)?;
            if name == &self.name || !names.insert(name.to_ascii_lowercase()) {
                return Err(bad(format!("duplicate or circular `after` entry `{name}` in `{}`", self.name)));
            }
        }
        if self.after.len() >= MAX_MODS {
            return Err(bad("too many dependencies in `after`"));
        }
        check_settings(&self.settings)?;
        self.code.as_ref().map_or(Ok(()), Code::check)
    }

    pub(super) fn settings_for(&self, choice: &Choice) -> Result<Map<String, Value>> {
        let mut values = self.settings.clone();
        for (name, value) in &choice.settings {
            let Some(default) = values.get(name) else {
                let help = agentengine_core::closest(name, values.keys().map(String::as_str));
                return Err(Fault::new(format!("there is no setting `{name}`")).fix(help));
            };
            if std::mem::discriminant(value) != std::mem::discriminant(default) {
                return Err(bad(format!("the setting `{name}` has another type")));
            }
            values.insert(name.clone(), value.clone());
        }
        Ok(values)
    }

    /// Check compatibility against the version supplied by the game itself.
    pub fn accepts(&self, game: &str, game_version: &str) -> Result<()> {
        if self.game != game {
            return Err(Fault::new(format!("mod `{}` is for `{}`, not `{game}`", self.name, self.game))
                .fix("install the mod for this game or disable it"));
        }
        if let Some(needs) = &self.needs {
            if game_version.is_empty() {
                return Err(Fault::new(format!(
                    "mod `{}` needs `{game}` {needs}, but the game declares no version",
                    self.name
                ))
                .fix("set settings.mods.version in the game or disable this mod"));
            }
            let requirement =
                VersionReq::parse(needs).map_err(|_| bad(format!("invalid `needs` requirement `{needs}`")))?;
            if !requirement.matches(&version(game_version)?) {
                return Err(Fault::new(format!("mod `{}` needs `{game}` {needs}, found {game_version}", self.name))
                    .fix("install a compatible version or disable this mod"));
            }
        }
        Ok(())
    }
}

impl Identity {
    pub(super) fn check(&self) -> Result<()> {
        check_name(&self.name)?;
        version(&self.version)?;
        if self.digest.len() != 64 || !self.digest.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) {
            return Err(bad(format!("invalid file digest for `{}`", self.name)));
        }
        Ok(())
    }
}

impl Selection {
    /// The preferences beside one game's player profile. Different games never share them.
    pub fn path(player: &Path, game: &str) -> PathBuf {
        let id = blake3::hash(game.as_bytes()).to_hex();
        player.join(format!("player.mods.{}.json", &id[..32]))
    }

    /// Read preferences without looking at any installed mod.
    pub fn load(player: &Path, game: &str) -> Result<Self> {
        let file = Self::path(player, game);
        if !file.try_exists()? {
            return Ok(Self::default());
        }
        let bytes = package::read_file(&file, PREFERENCES)?;
        let selection: Self = serde_json::from_slice(&bytes).map_err(|e| {
            bad(format!("invalid mod preferences: {e}")).at(file.display().to_string(), e.line() as u32)
        })?;
        selection.check().map_err(|f| named(f, &file))?;
        Ok(selection)
    }

    /// Atomically replace local preferences. They take effect on the next start.
    pub fn save(&self, player: &Path, game: &str) -> Result<()> {
        self.check()?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| bad(e.to_string()))?;
        if bytes.len() > PREFERENCES {
            return Err(bad("mod preferences exceed 1 MiB"));
        }
        std::fs::create_dir_all(player)?;
        package::publish(&Self::path(player, game), &bytes)
    }

    pub(super) fn check(&self) -> Result<()> {
        if self.active.len() > MAX_MODS {
            return Err(bad("enable at most 256 mods"));
        }
        let mut names = BTreeSet::new();
        for choice in &self.active {
            check_name(&choice.name)?;
            if !names.insert(choice.name.to_ascii_lowercase()) {
                return Err(bad(format!("mod `{}` is enabled twice", choice.name)));
            }
            check_settings(&choice.settings)?;
            if !choice.files && choice.code.is_none() {
                return Err(bad(format!("remove disabled mod `{}` from the active list", choice.name)));
            }
        }
        Ok(())
    }
}
