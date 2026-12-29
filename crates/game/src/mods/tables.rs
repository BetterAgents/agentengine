//! Resolve all registered inputs before checking rules. The resulting snapshot belongs
//! to the candidate. It never replaces a static table in another game.
use super::{Layers, bad};
use agentengine_core::table::Scope;
use agentengine_core::{Fault, Reload, Result};
use std::path::Path;

pub(super) fn relative(path: &str) -> &str {
    path.strip_prefix("assets/").unwrap_or(path)
}

impl Layers {
    pub(crate) fn prepare_tables(&mut self, root: &Path, tables: &[&'static dyn Reload]) -> Result<(), Vec<Fault>> {
        let mut parsed = Vec::new();
        for &table in tables {
            let path = table.path();
            let key = relative(path);
            let edited = self.documents.contains_key(key);
            let disk = root.join(path);
            let local =
                if cfg!(feature = "packaged") || !disk.try_exists().map_err(|e| vec![Fault::from(e).at(path, 0)])? {
                    None
                } else if edited {
                    Some(super::stock_text(&disk, self.remaining).map_err(|f| vec![f])?)
                } else {
                    Some(
                        std::fs::read_to_string(&disk)
                            .map_err(|e| vec![Fault::from(e).at(path, 0).fix("correct the table file")])?,
                    )
                };
            let stock = local.as_deref().or_else(|| table.source());
            let text = if edited {
                let mut left = self.remaining;
                let original = stock.map(|text| super::copy_text(path, text, left)).transpose().map_err(|f| vec![f])?;
                let agentengine_scene::Finished { text, hints, .. } =
                    self.document(key, original, &mut left).map_err(|f| vec![f])?;
                self.remaining = left;
                self.hints.extend(hints);
                text.ok_or_else(|| vec![bad("a registered table has no source").at(path, 0)])?
            } else {
                // A custom table with no source and no file has nothing to substitute.
                let Some(text) = stock else { continue };
                text.to_owned()
            };
            // Start::read must see the same accepted input as a registered
            // table, even when only the stock file was edited.
            if edited || path.starts_with("assets/") {
                self.texts.insert(key.into(), text.clone());
            }
            parsed.push((table, text));
        }
        let inputs: Vec<_> = parsed.iter().map(|(table, text)| (*table, text.as_str())).collect();
        self.tables = Scope::build(&inputs).map_err(|mut faults| {
            for fault in &mut faults {
                if let Some((name, source, _)) = self.documents.get(relative(&fault.file)).and_then(|list| list.last())
                {
                    fault.file = format!("mods/{name}/{source}");
                }
            }
            faults
        })?;
        Ok(())
    }
}
