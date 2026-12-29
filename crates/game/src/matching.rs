//! Search tables that a graph names and the paths that figures want to follow.
use crate::library::Library;
use crate::{Step, animation};
use agentengine_assets::Motion;
use agentengine_core::Fault;
use agentengine_world::World;
use std::collections::BTreeSet;

#[cfg(not(feature = "packaged"))]
mod cook;
#[cfg(not(feature = "packaged"))]
pub use cook::cook_motions;
#[cfg(not(feature = "packaged"))]
pub(crate) use cook::publish;

/// Once per graph, before checking it against any model. All its figures share the clips and the search index.
pub(crate) fn load(files: &Library, library: &mut animation::Library, graph: &str) {
    let Some(table) = library.graph(graph) else { return };
    let names: BTreeSet<_> = table
        .states
        .values()
        .map(|state| &state.r#match)
        .filter(|name| !name.is_empty() && library.motions(name).is_none())
        .cloned()
        .collect();
    for name in names {
        if library.motion_sets().count() >= 8 {
            files.fault(
                Fault::new(format!("graph `{graph}` needs a ninth motion set, `{name}`"))
                    .fix("combine the clips in fewer tables or use a clip for this state"),
            );
            break;
        }
        let found = files.find::<Motion>(&format!("motions/{name}.motion")).map_err(|fault| {
            let mut fix = fault.fix.clone();
            if !fix.is_empty() {
                fix.push_str(". ");
            }
            fix.push_str(&format!("cook the set with `agentengine motions {name}`"));
            fault.fix(fix)
        });
        match found.and_then(|(path, bytes)| animation::Motions::read(&path, &bytes.0)) {
            Ok(set) => {
                library.add_motions(&name, set);
            }
            Err(fault) => files.fault(fault),
        }
    }
}

impl<C> Step<'_, C> {
    /// Supply the wishes for this tick after the parameters of the characters are known.
    pub(crate) fn match_motions(&mut self, _world: &mut World) {}
}
