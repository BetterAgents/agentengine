//! Search tables that a graph names and the paths that figures want to follow.
use crate::library::Library;
use crate::{Step, animation};
use agentengine_assets::Motion;
use agentengine_core::Fault;
use agentengine_world::{Entity, World};
use std::collections::{BTreeMap, BTreeSet};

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

/// Whether a graph has a state that goes by recordings.
pub(crate) fn matches(figures: &animation::Library, animator: &animation::Animator) -> bool {
    figures.graph(&animator.graph).is_some_and(|graph| graph.states.values().any(|state| !state.r#match.is_empty()))
}

/// What the figures on characters want, and which character it is. Without physics there are none, and the parameters say it.
pub(crate) fn wishes(world: &World, figures: &animation::Library) -> BTreeMap<Entity, (animation::Wish, Entity)> {
    #[cfg(feature = "physics")]
    return crate::bodies::wishes(world, figures);
    #[cfg(not(feature = "physics"))]
    {
        _ = (world, figures);
        BTreeMap::new()
    }
}

/// Whether a wall stops the character of a figure.
pub(crate) fn touches(world: &World, entity: Entity) -> bool {
    #[cfg(feature = "physics")]
    return crate::bodies::walks(world, entity).is_some_and(|character| character.wall.is_some());
    #[cfg(not(feature = "physics"))]
    {
        _ = (world, entity);
        false
    }
}

impl<C> Step<'_, C> {
    /// The wishes for this tick, after the characters have moved and turned.
    pub(crate) fn match_motions(&mut self, world: &World) -> BTreeMap<Entity, (animation::Wish, Entity)> {
        let figures = self.base.library.figures();
        let wishes = wishes(world, &figures);
        if let Some(asked) = &mut self.order.why {
            asked.look(world, &figures, &wishes, self.tick.0);
        }
        wishes
    }
}

#[cfg(all(test, feature = "physics", not(feature = "packaged")))]
mod tests;
