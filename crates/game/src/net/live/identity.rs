//! Match portable content, never executable bytes, local bindings or player progress.
use super::{
    Multiplayer, Plan,
    same_mods::{self, Shared},
};
use crate::{
    Settings,
    base::Base,
    library::{Library, Origin},
};
use agentengine_assets::{Assets, Kind, Root, cook};
use agentengine_core::{Fault, Reload, Result, Tick};
use agentengine_net::peer::Identity;
use std::collections::{BTreeMap, btree_map::Entry};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Digest(blake3::Hasher);
impl Digest {
    fn add(&mut self, value: &[u8]) {
        self.0.update(&(value.len() as u64).to_le_bytes());
        self.0.update(value);
    }
    fn finish(self) -> [u8; 32] {
        self.0.finalize().into()
    }
}

pub(super) struct Setup {
    pub plain: Base,
    /// The same with the mods of whoever opens the room, if any are on, or why they cannot be used here.
    pub modded: Option<Result<Base>>,
    /// Of the plain game. The mods are compared by themselves.
    pub content: [u8; 32],
}

/// Prepare the content before starting the game. A later file edit can only enter a new room.
pub(super) fn open<G: Multiplayer>(folder: &Path) -> Result<Setup> {
    let last = Base::latest_modded::<G>();
    // The tables of the game that opens the room can be those of its mods.
    #[cfg(feature = "mods")]
    let _plain = agentengine_core::table::Scope::enter(None);
    let setup = prepare::<G>(folder, last.as_ref());
    if !matches!(&setup, Ok(Setup { modded: Some(Ok(_)), .. })) {
        // After a failure the next room still has the mods.
        last.iter().for_each(Base::keep);
    }
    setup
}

fn prepare<G: Multiplayer>(folder: &Path, _last: Option<&Base>) -> Result<Setup> {
    let assets = assets(folder)?;
    let read = || configure(folder, assets.as_ref(), Settings::of::<G>);
    let (_settings, content) = read()?;
    let library = || Library::from_origin(folder.to_owned(), Origin::Cooked(assets.clone()));
    let plain = checked(Base::from_library::<G>(folder, library())?)?;
    #[cfg(feature = "mods")]
    let modded = _last.and_then(|last| last.layers.as_ref()).map(|on| {
        let base = crate::session::Session::<G>::layered(folder, library(), on.again()?, &_settings.tables)?;
        // The mods were put over tables that were read once more.
        if !cfg!(feature = "packaged") && read()?.1 != content {
            return Err(Fault::new("a table changed while the room was opened").fix("open the room again"));
        }
        checked(base)
    });
    #[cfg(not(feature = "mods"))]
    let modded = None;
    Ok(Setup { plain, modded, content })
}

fn checked(base: Base) -> Result<Base> {
    match base.check().into_iter().find(|f| !agentengine_scene::is_warning(f)) {
        Some(fault) => Err(fault),
        None => Ok(base),
    }
}

/// A table of a mod can change how the game looks, but neither what it permits nor how the players talk.
pub(super) fn settings<G: Multiplayer>(_base: &Base) -> Settings {
    #[cfg(feature = "mods")]
    let _plain = agentengine_core::table::Scope::enter(None);
    let plain = Settings::of::<G>();
    #[cfg(feature = "mods")]
    if _base.layers.is_some() {
        let _tables = _base.tables();
        let Settings { mods, tables, voice, .. } = plain;
        return Settings { mods, tables, voice, ..Settings::of::<G>() };
    }
    plain
}

/// Its mods with files, or with code that the player has allowed, in the order in which they apply.
pub(super) fn mods(_base: &Base) -> Vec<Shared> {
    #[cfg(feature = "mods")]
    let all = _base.layers.iter().flat_map(|layers| layers.shared()).filter(|(_, files, code)| *files || *code);
    #[cfg(feature = "mods")]
    let all = all.map(|(id, files, code)| Shared {
        digest: blake3::Hash::from_hex(&id.digest).expect("a digest made here").into(),
        name: id.name.clone(),
        version: id.version.clone(),
        files,
        code,
    });
    #[cfg(not(feature = "mods"))]
    let all = std::iter::empty();
    all.collect()
}

/// Tell it once, in the log and to whoever plays.
pub(super) fn tell<G: Multiplayer>(session: &mut crate::session::Session<G>, fault: Option<Fault>) {
    if let Some(fault) = fault {
        session.fault(&fault);
        #[cfg(feature = "mods")]
        {
            session.without_mods = Some(fault);
        }
    }
}

/// What a guest can show. Only the first state says whether the host plays with mods.
pub(super) struct Own {
    pub plain: Base,
    pub modded: Option<Result<Base>>,
    /// Where the mods of this player lie.
    pub folder: PathBuf,
}
impl Own {
    /// The base for a host with these mods, and a word if the own ones or their code stay outside.
    pub fn pick(&self, host: &[Shared]) -> Result<(&Base, Option<Fault>)> {
        let runs = |name: &str| host.iter().any(|there| there.code && there.name == name);
        if !host.iter().any(|one| one.files) {
            let has_others = match &self.modded {
                None => false,
                Some(Err(_)) => true,
                Some(Ok(base)) => mods(base).iter().any(|one| one.files || !runs(&one.name)),
            };
            let outside = has_others.then(|| {
                let without = if host.is_empty() { "mods" } else { "files of mods" };
                Fault::new(format!("warning: the host plays without {without}, so those that are on here stay outside"))
                    .fix("leave the room to play with them")
            });
            return Ok((&self.plain, outside));
        }
        let modded = self.modded.as_ref().map(Result::as_ref).transpose().map_err(Clone::clone)?;
        let own = modded.map_or_else(Vec::new, mods);
        same_mods::compare(host, &own, &self.folder)?;
        // Whoever has allowed the same code as the host sees what it does.
        let rests: Vec<_> = own.iter().filter(|one| one.code && !runs(&one.name)).map(|one| &*one.name).collect();
        let resting = (!rests.is_empty()).then(|| {
            let cause = format!("warning: only the host runs code of mods, so that of `{}` rests", rests.join("`, `"));
            Fault::new(cause).fix("leave the room to play with it")
        });
        Ok((modded.unwrap_or(&self.plain), resting))
    }
}

fn assets(folder: &Path) -> Result<Option<Assets>> {
    if cfg!(feature = "packaged") {
        return crate::library::pack();
    }
    let sources = folder.join("assets");
    if !sources.is_dir() {
        return Ok(None);
    }
    let out = folder.join(crate::library::PEER_ASSETS);
    std::fs::create_dir_all(&out)?;
    let report = cook(&[Root::new("", sources)], &out)?;
    if let Some(fault) = report.faults.into_iter().next() {
        return Err(fault);
    }
    Assets::open(out).map(Some)
}

fn asset_digest(assets: Option<&Assets>) -> Result<Digest> {
    let mut sum = Digest::default();
    if let Some(all) = assets {
        for kind in
            [Kind::Text, Kind::Model, Kind::Numbers, Kind::Texture, Kind::Font, Kind::Sound, Kind::Motion, Kind::Echo]
        {
            for path in all.list(kind, "") {
                let blob = all.blob(&path).ok_or_else(|| {
                    Fault::new(format!("asset {path} changed during admission"))
                        .fix("finish editing the assets before opening a room")
                })?;
                sum.add(path.as_bytes());
                sum.add(blob.as_bytes());
            }
        }
    }
    Ok(sum)
}

/// A setting can select another table. Keep a single copy of each source through
/// the first load, the final check against the other tables and the comparison.
fn configure(
    folder: &Path,
    assets: Option<&Assets>,
    mut make: impl FnMut() -> Settings,
) -> Result<(Settings, [u8; 32])> {
    let mut sum = asset_digest(assets)?;
    let mut texts = BTreeMap::new();
    let mut settings = make();
    if !cfg!(feature = "packaged") {
        // A table can refer to an entry that a later table adds, or select the next table.
        // Retry only while another table succeeded. Check every reference again at the end.
        let mut loaded: Vec<&dyn Reload> = Vec::new();
        loop {
            let before = loaded.len();
            for &table in &settings.tables {
                if !loaded.iter().any(|&other| std::ptr::eq(other, table))
                    && table.replace(source(folder, table, &mut texts)?).is_ok()
                {
                    loaded.push(table);
                }
            }
            if loaded.len() == before {
                break;
            }
            settings = make();
        }
    }
    for &table in &settings.tables {
        let text = source(folder, table, &mut texts)?;
        if !cfg!(feature = "packaged") {
            table.reload(text)?;
        }
        sum.add(table.path().as_bytes());
        sum.add(text.replace("\r\n", "\n").as_bytes());
    }
    Ok((settings, sum.finish()))
}

fn source<'a>(
    folder: &Path,
    table: &dyn Reload,
    texts: &'a mut BTreeMap<&'static str, Option<String>>,
) -> Result<&'a str> {
    let name = table.path();
    if !cfg!(feature = "packaged") {
        // Cache the absence of an override too. Two tables can have different built-in values.
        let saved = match texts.entry(name) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(entry) => entry.insert(match std::fs::read_to_string(folder.join(name)) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(Fault::from(e)
                        .at(name, 0)
                        .fix("check the table is readable UTF-8 and reopen the room"));
                }
            }),
        };
        if let Some(text) = saved {
            return Ok(text);
        }
    }
    table.source().ok_or_else(|| {
        Fault::new(format!("no shared contents for table {name}"))
            .fix("implement Reload::source with the text included in a player build")
    })
}

/// Increase it when the engine sends something else than before. A build with another number is told that it has another
/// protocol version.
const ENGINE: u32 = 4;

/// The number of the game and that of the engine.
fn protocol(game: u32) -> u32 {
    game.wrapping_add(ENGINE << 16)
}

pub(super) fn of<G: Multiplayer>(scene: Option<&str>, plan: &Plan<G>, content: [u8; 32]) -> Identity {
    let digest = |name: &str| blake3::hash(name.as_bytes()).into();
    let mut rules = Digest::default();
    rules.add(G::RULES.as_bytes());
    rules.add(&agentengine_net::predict::INTERVAL.to_le_bytes());
    for rule in &plan.rules {
        rules.add(rule.name.as_bytes());
        rules.add(&rule.cut.to_le_bytes());
    }
    let mut scene_id = Digest::default();
    if let Some(s) = scene {
        scene_id.add(s.as_bytes());
    }
    Identity {
        game: digest(G::NAME),
        rate: Tick::RATE,
        protocol: protocol(G::PROTOCOL),
        scene: scene_id.finish(),
        schema: digest(&plan.describe()),
        content,
        rules: rules.finish(),
    }
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests {
    use super::*;
    use crate::net::tests::Line;
    #[test]
    fn settings_and_shared_assets_count_bindings_do_not() -> Result {
        let root = tempfile::tempdir()?;
        let folder = root.path();
        let plan = Plan::<Line>::of()?;
        let current = |scene| -> Result<Identity> {
            let (_, content) = configure(folder, assets(folder)?.as_ref(), Settings::of::<Line>)?;
            Ok(of(scene, &plan, content))
        };
        let initial = current(None)?;
        std::fs::write(folder.join("input.toml"), "jump = [\"space\"]")?;
        assert_eq!(initial, current(None)?);
        assert_ne!(initial.scene, current(Some("start"))?.scene);
        std::fs::create_dir(folder.join("assets"))?;
        let path = folder.join("assets/ground.toml");
        std::fs::write(&path, "height = 1")?;
        let ground = current(None)?;
        assert_ne!(initial.content, ground.content);
        std::fs::write(&path, "height = 2.0")?;
        let high = current(None)?;
        assert_ne!(ground.content, high.content);
        Ok(())
    }
    #[test]
    fn admission_uses_the_table_it_accepted_and_rejects_an_invalid_edit() -> Result {
        static TABLE: agentengine_core::Table<Vec<u8>> = agentengine_core::Table::new("tune.json", "[1]");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("tune.json");
        let make = || {
            let mut settings = Settings::of::<Line>();
            settings.tables.push(&TABLE);
            settings.title = format!("level {}", TABLE.get()[0]);
            settings
        };
        let take = || {
            let (settings, content) = configure(dir.path(), None, make)?;
            assert_eq!(settings.title, format!("level {}", TABLE.get()[0]));
            Ok::<_, Fault>(content)
        };
        let original = take()?;
        std::fs::write(&path, "[2]")?;
        let edited = take()?;
        assert_ne!(original, edited);
        assert_eq!(TABLE.get(), &[2]);
        std::fs::write(&path, "[")?;
        assert!(take().is_err());
        assert_eq!(TABLE.get(), &[2]);
        std::fs::remove_file(&path)?;
        assert_eq!(take()?, original);
        assert_eq!(TABLE.get(), &[1]);
        Ok(())
    }
    #[test]
    fn a_shared_override_path_does_not_hide_different_compiled_values() -> Result {
        use agentengine_core::Table;
        static A: Table<u8> = Table::new("level.json", "1");
        static B: Table<u8> = Table::new("level.json", "2");
        let dir = tempfile::tempdir()?;
        let digest = |second: &'static dyn Reload| {
            let (_, content) = configure(dir.path(), None, || {
                let mut settings = Settings::of::<Line>();
                settings.tables.push(&A);
                settings.tables.push(second);
                settings
            })?;
            Ok::<_, Fault>(content)
        };
        assert_ne!(digest(&A)?, digest(&B)?);
        assert_eq!((*A.get(), *B.get()), (1, 2));
        std::fs::write(dir.path().join("level.json"), "3")?;
        assert_eq!(digest(&A)?, digest(&B)?);
        assert_eq!((*A.get(), *B.get()), (3, 3));
        Ok(())
    }
    #[test]
    fn a_reference_can_name_a_value_added_in_a_later_table() -> Result {
        use agentengine_core::Table;
        static SPEED: Table<u8> = Table::new("speed.json", "4");
        static NAMES: Table<Vec<String>> = Table::new("names.json", r#"["one"]"#);
        static PICK: Table<String> = Table::new("pick.json", r#""one""#).checked(|pick, problems| {
            problems.known("pick", pick, NAMES.get().contains(pick));
        });
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("speed.json"), "7")?;
        std::fs::write(dir.path().join("pick.json"), r#""two""#)?;
        std::fs::write(dir.path().join("names.json"), r#"["one","two"]"#)?;
        let make = || {
            let mut settings = Settings::of::<Line>();
            settings.tables.push(&PICK);
            settings.tables.push(&NAMES);
            if PICK.get() == "two" {
                settings.tables.push(&SPEED);
            }
            settings.title = format!("{} at {}", PICK.get(), SPEED.get());
            settings
        };
        let (selected, first) = configure(dir.path(), None, make)?;
        assert_eq!(PICK.get(), "two");
        assert_eq!(selected.title, "two at 7");
        assert_eq!(configure(dir.path(), None, make)?.1, first);
        std::fs::write(dir.path().join("names.json"), r#"["one"]"#)?;
        assert!(configure(dir.path(), None, make).is_err());
        Ok(())
    }
    #[test]
    fn an_edit_while_selecting_settings_waits_until_the_next_room() -> Result {
        static TABLE: agentengine_core::Table<Vec<u8>> = agentengine_core::Table::new("level.json", "[1]");
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("level.json");
        std::fs::write(&path, "[2]")?;
        let make = || {
            let mut settings = Settings::of::<Line>();
            settings.tables.push(&TABLE);
            settings
        };
        let (_, first) = configure(dir.path(), None, || {
            if TABLE.get() == &[2] {
                std::fs::write(&path, "[3]").unwrap();
            }
            make()
        })?;
        assert_eq!(TABLE.get(), &[2]);
        let (_, next) = configure(dir.path(), None, make)?;
        assert_eq!(TABLE.get(), &[3]);
        assert_ne!(first, next);
        std::fs::write(&path, [0xff])?;
        assert_eq!(configure(dir.path(), None, make).err().unwrap().file, "level.json");
        Ok(())
    }
    #[test]
    fn a_build_from_before_hears_that_the_protocol_version_differs() -> Result {
        use crate::net::tests::live::wait;
        use agentengine_net::peer::{Node, Route};
        let now = of(None, &Plan::<Line>::of()?, [0; 32]);
        let before = Identity { protocol: Line::PROTOCOL, ..now };
        let mut host = Node::listen(Route::local(), now)?;
        let pass = wait(|| {
            host.poll()?;
            Ok(if host.ready() { Some(host.invite(std::time::Duration::from_secs(600))?) } else { None })
        })?;
        let mut guest = Node::join(Route::local(), before, &pass)?;
        let fault = wait(|| Ok(guest.poll().err()))?;
        assert!(fault.cause.contains("different protocol version"), "{fault}");
        Ok(())
    }
}
