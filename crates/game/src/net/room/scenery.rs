//! A replica has its own copy of the static files. Packet loss can skip
//! authoritative ticks, but must never skip scheduled work in this copy.
use super::{Fault, Multiplayer, PeerId, Result, Session, Tick};
use crate::net::Owner;
use agentengine_scene::Anchor;
use agentengine_world::Entity;

pub(super) fn anchor<G: Multiplayer>(game: &G, id: PeerId) -> Result<Entity> {
    let missing = || {
        Fault::new(format!("player {id} has no map anchor")).fix(
            "give the player Anchor and net::Owner on joining, or implement Multiplayer::map_anchor for a local marker",
        )
    };
    let world = &game.map().ok_or_else(missing)?.world;
    let entity = game.map_anchor(id).ok_or_else(missing)?;
    if world.get::<Anchor>(entity).is_none() || world.get::<Owner>(entity).is_some_and(|owner| owner.0 != id) {
        return Err(Fault::new(format!("{} cannot anchor player {id}", world.label(entity)))
            .fix("return this player's own entity with Anchor from Multiplayer::map_anchor"));
    }
    Ok(entity)
}

#[derive(Default)]
pub(super) struct Scenery {
    files: Option<u64>,
    baseline: Option<Tick>,
    ready: bool,
}

fn mismatch() -> Fault {
    Fault::new("the replica and the room use different maps")
        .fix("open the same static files in Multiplayer::replica and Game::new and keep them for this room")
}

impl Scenery {
    pub(super) fn check<G: Multiplayer>(&mut self, session: &Session<G>, files: Option<u64>) -> Result {
        if files != session.state.game.map().map(|map| map.files_hash()) {
            return Err(mismatch());
        }
        self.files = files;
        Ok(())
    }

    pub(super) fn present<G: Multiplayer>(&mut self, session: &mut Session<G>, id: PeerId) -> Result {
        let game = &mut session.state.game;
        if self.files != game.map().map(|map| map.files_hash()) {
            return Err(mismatch());
        }
        if self.files.is_none() {
            return Ok(());
        }
        // Membership is decided *after* the baseline. An absolute view may already
        // position a local marker. A replicated body arrives with the first join.
        let first = *self.baseline.get_or_insert(session.tick);
        if !self.ready && first == session.tick && game.map_anchor(id).is_none() {
            return Ok(());
        }
        let local = anchor(game, id)?;
        let map = game.map_mut().ok_or_else(|| {
            Fault::new("the guest cannot advance its map").fix("implement Game::map_mut on the replica")
        })?;
        let mut changed = false;
        map.step_for(map.tick().next(), local, |_| changed = true)?;
        if !self.ready {
            // Complete just the initial bookings before exposing this player's view.
            // Neither the age of the room nor the preparation lead adds idle steps.
            let due: Vec<_> = map.pending().map(|batch| batch.tick).collect();
            for at in due {
                if at > map.tick() {
                    map.step_for(at, local, |_| changed = true)?;
                }
            }
            self.ready = true;
        }
        if changed {
            crate::ground::settle(&mut map.world, &session.state.base);
        }
        Ok(())
    }
}
