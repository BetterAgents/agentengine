//! Match portable content, never executable bytes, local bindings or player progress.
use super::{Multiplayer, Plan};
use crate::Settings;
use agentengine_assets::{Assets, Kind, Root, cook};
use agentengine_core::{Fault, Result, Tick};
use agentengine_net::peer::Identity;
use std::path::Path;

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

fn assets(folder: &Path) -> Result<Option<Assets>> {
    if cfg!(feature = "packaged") {
        return crate::library::pack();
    }
    let sources = folder.join("assets");
    if !sources.is_dir() {
        return Ok(None);
    }
    let out = folder.join(".x/assets");
    std::fs::create_dir_all(&out)?;
    let report = cook(&[Root::new("", sources)], &out)?;
    if let Some(fault) = report.faults.into_iter().next() {
        return Err(fault);
    }
    Assets::open(out).map(Some)
}

fn content(folder: &Path, settings: &Settings) -> Result<[u8; 32]> {
    let mut sum = Digest::default();
    if let Some(all) = assets(folder)? {
        for kind in [Kind::Text, Kind::Model, Kind::Numbers, Kind::Texture, Kind::Font, Kind::Sound] {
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
    for table in &settings.tables {
        let path = folder.join(table.path());
        let text = if !cfg!(feature = "packaged") && path.is_file() {
            std::fs::read_to_string(path)?
        } else {
            table
                .source()
                .ok_or_else(|| {
                    Fault::new(format!("no shared contents for table {}", table.path()))
                        .fix("implement Reload::source with the text included in a player build")
                })?
                .to_owned()
        };
        sum.add(table.path().as_bytes());
        sum.add(text.replace("\r\n", "\n").as_bytes());
    }
    Ok(sum.finish())
}

pub(super) fn of<G: Multiplayer>(
    folder: &Path,
    scene: Option<&str>,
    plan: &Plan<G>,
    settings: &Settings,
) -> Result<Identity> {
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
    Ok(Identity {
        game: digest(G::NAME),
        rate: Tick::RATE,
        protocol: G::PROTOCOL,
        scene: scene_id.finish(),
        schema: digest(&plan.describe()),
        content: content(folder, settings)?,
        rules: rules.finish(),
    })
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
        let mut settings = Settings::of::<Line>();
        let initial = of(folder, None, &plan, &settings)?;
        std::fs::write(folder.join("input.toml"), "jump = [\"space\"]")?;
        assert_eq!(initial, of(folder, None, &plan, &settings)?);
        assert_ne!(initial.scene, of(folder, Some("start"), &plan, &settings)?.scene);
        std::fs::create_dir(folder.join("assets"))?;
        let path = folder.join("assets/ground.toml");
        std::fs::write(&path, "height = 1")?;
        let ground = of(folder, None, &plan, &settings)?;
        assert_ne!(initial.content, ground.content);
        std::fs::write(&path, "height = 2.0")?;
        let high = of(folder, None, &plan, &settings)?;
        assert_ne!(ground.content, high.content);
        static TABLE: agentengine_core::Table<Vec<u8>> = agentengine_core::Table::new("tune.json", "[1]");
        settings.tables.push(&TABLE);
        let tuned = of(folder, None, &plan, &settings)?;
        assert_ne!(high.content, tuned.content);
        std::fs::write(folder.join("tune.json"), "[2]")?;
        assert_ne!(tuned.content, of(folder, None, &plan, &settings)?.content);
        Ok(())
    }
}
