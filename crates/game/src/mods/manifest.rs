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
    /// Defaults for the player's choices.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// Requests for code, independent of the files.
    #[serde(default)]
    pub code: Option<Code>,
}

/// Requests declared in `[code]`. The files loader never executes a guest.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Code {
    /// A relative .wasm file, kept outside the assets.
    pub file: String,
    /// State paths.
    #[serde(default)]
    pub reads: Vec<String>,
    /// Commands.
    #[serde(default)]
    pub sends: Vec<String>,
    /// Actions such as `spawn:lamp`, `write:score`, `play` and `tell`.
    #[serde(default)]
    pub does: Vec<String>,
    /// Questions.
    #[serde(default)]
    pub answers: Vec<String>,
    /// Ticks between calls, at least one.
    #[serde(default = "one")]
    pub every: u32,
}

fn one() -> u32 {
    1
}

/// Explicit player choices for code. Settings and file permission never imply any of these.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Grants {
    /// State paths.
    pub reads: Vec<String>,
    /// Commands.
    pub sends: Vec<String>,
    /// Actions.
    pub does: Vec<String>,
    /// Questions.
    pub answers: Vec<String>,
}

/// One enabled mod. Files and code require separate consent.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    /// The installed name.
    pub name: String,
    /// Allow its file layer.
    #[serde(default)]
    pub files: bool,
    /// Absent means no code, even in a pack containing both.
    #[serde(default)]
    pub code: Option<Grants>,
    /// Overrides of settings declared in the manifest.
    #[serde(default)]
    pub settings: Map<String, Value>,
}

impl Choice {
    /// Enable files alone.
    pub fn files(name: impl Into<String>) -> Self {
        Self { name: name.into(), files: true, ..Self::default() }
    }
}

/// Local preferences, in the player's order. A missing file means nothing is enabled.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Ties in `after` are resolved in this order, from lowest priority to highest.
    pub active: Vec<Choice>,
}

/// The identity saved for a file layer. The digest covers its files and their interpretation, independently of code.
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
    fn valid(v: &Value, depth: usize) -> bool {
        depth <= 16
            && match v {
                Value::Object(map) => map.iter().all(|(k, v)| !k.is_empty() && k.len() <= 128 && valid(v, depth + 1)),
                Value::Array(items) => items.iter().all(|v| valid(v, depth + 1)),
                Value::Null => false,
                _ => true,
            }
    }
    if values.iter().any(|(k, v)| k.is_empty() || k.len() > 128 || !valid(v, 0)) {
        return Err(bad("mod settings need named, finite values at most 16 levels deep"));
    }
    Ok(())
}

fn check_rights(lists: [&[String]; 4]) -> Result<()> {
    for list in lists {
        let mut known = BTreeSet::new();
        if list.len() > 256
            || list.iter().any(|s| s.is_empty() || s.len() > 512 || s.chars().any(char::is_control) || !known.insert(s))
        {
            return Err(bad("expected at most 256 different, nonempty rights per list"));
        }
    }
    Ok(())
}

impl Manifest {
    /// Parse and check the declaration without granting it any rights.
    pub fn parse(text: &str) -> Result<Self> {
        if text.len() > package::MANIFEST {
            return Err(bad("mod.toml exceeds 64 KiB").at("mod.toml", 0));
        }
        let manifest: Self = agentengine_core::table::parse("mod.toml", text).map_err(|mut errors| errors.remove(0))?;
        manifest.check().map_err(|f| f.at("mod.toml", 0))?;
        Ok(manifest)
    }
    fn check(&self) -> Result<()> {
        check_name(&self.name)?;
        version(&self.version)?;
        if self.game.is_empty() || self.game.len() > 256 || self.game.chars().any(char::is_control) {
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
        if let Some(code) = &self.code {
            if !code.file.ends_with(".wasm")
                || code.file.len() > 256
                || code.file.contains(['/', '\\'])
                || code.file.starts_with('.')
                || agentengine_assets::Assets::check_mod_path(&format!("{}.bin", code.file)).is_err()
            {
                return Err(bad("give the name of a .wasm file beside mod.toml"));
            }
            if code.every == 0 {
                return Err(bad("`code.every` must be at least one tick"));
            }
            check_rights([&code.reads, &code.sends, &code.does, &code.answers])?;
        }
        Ok(())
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

    pub(super) fn settings_for(&self, choice: &Choice) -> Result<Map<String, Value>> {
        let mut values = self.settings.clone();
        for (name, value) in &choice.settings {
            let Some(default) = values.get(name) else {
                let help = agentengine_core::closest(name, values.keys().map(String::as_str));
                return Err(Fault::new(format!("mod `{}` has no setting `{name}`", self.name)).fix(help));
            };
            if std::mem::discriminant(value) != std::mem::discriminant(default) {
                return Err(bad(format!("setting `{name}` of `{}` has another type", self.name)));
            }
            values.insert(name.clone(), value.clone());
        }
        Ok(values)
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
    /// The preferences beside one game's player profile. Different games never share grants.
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
            if !choice.files && choice.code.is_none() {
                return Err(bad(format!("remove disabled mod `{}` from the active list", choice.name)));
            }
            check_settings(&choice.settings)?;
            if let Some(g) = &choice.code {
                check_rights([&g.reads, &g.sends, &g.does, &g.answers])?;
            }
        }
        Ok(())
    }
}
