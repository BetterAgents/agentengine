//! Multiplayer games. The host runs [`Game::step`] once. A guest sends only its own input and
//! receives the view the host chose for it. [`NetPlay`] drives all of them from one test.
use crate::{Controls, Game, Start};
use agentengine_core::Result;
pub use agentengine_net::{Conditions, HOST, InputStats, PLAYERS, PeerId, Traffic, Wire, message, take};
#[cfg(any(feature = "physics", feature = "physics-flat"))]
mod character;
pub(crate) mod crew;
mod crowd;
mod cue;
mod doll;
mod figure;
mod ground;
pub use crew::Who;
pub(crate) use cue::Effect;
#[cfg(feature = "p2p")]
mod live;
#[cfg(feature = "p2p")]
pub use agentengine_net::peer::{Invitation, Path, Route, RouteStats};
#[cfg(all(feature = "p2p", feature = "voice"))]
pub use live::Chat;
#[cfg(feature = "p2p")]
pub use live::{Change, Connection, Joining, LiveStats, Room};
mod lobby;
#[cfg(feature = "p2p")]
pub(crate) use live::Page;
#[cfg(feature = "p2p")]
pub use live::lobby;
pub use lobby::{Lobby, LobbyAction, LobbyStage, SavedRoom};
mod messages;
mod motion;
pub(crate) mod present;
pub use agentengine_net::predict::{PredictionStats, Timing};
mod plan;
mod replicate;
pub(crate) use messages::Emitted;
pub use messages::{Audience, Receipt, Sender};
pub use plan::{NetId, Owner, Plan, Prefab};

#[cfg(not(feature = "packaged"))]
mod play;
#[cfg(all(feature = "voice", not(feature = "packaged")))]
pub use play::HeardVoice;
#[cfg(not(feature = "packaged"))]
pub use play::{NetPlay, Network, Stats};
#[cfg(all(feature = "remote", not(feature = "packaged")))]
mod trial;
#[cfg(feature = "voice")]
pub(crate) mod voice;

/// A multiplayer game's entry point. In development this also handles `agentengine net test`
/// in a separate, short-lived process. It never starts a server for a test.
pub fn run<G: Multiplayer>() {
    #[cfg(all(feature = "remote", not(feature = "packaged")))]
    if trial::program::<G>() {
        return;
    }
    crate::run::<G>();
}

/// How one listener hears another player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hears {
    /// Send no voice to this listener.
    No,
    /// Heard everywhere.
    Plain,
    /// At the entity's place.
    At(agentengine_world::Entity),
}

/// What crosses the connection. Keep player identity out of `Input`. The host supplies it.
/// Even the player at the host uses these methods instead of [`Game::controls`].
pub trait Multiplayer: Game {
    /// Increase for an incompatible change to a game protocol, including custom wire formats.
    const PROTOCOL: u32 = 1;
    /// Change this when the movement function or other simulation rules change.
    const RULES: &'static str = "1";

    /// When voice is enabled, who may hear a speaker and where they sound.
    /// Return `At` for (listener, listener) to place the ear explicitly.
    /// Otherwise it follows the map anchor or the player's single owned root.
    /// A missing place closes a positional route. Plain speech needs no place.
    fn hears(&self, _speaker: PeerId, _listener: PeerId) -> Hears {
        Hears::Plain
    }

    /// Handle local menu actions and shortcuts before input sampling. Use a registered request
    /// for a gameplay action. A local command is never a command for the host by itself.
    #[cfg(feature = "p2p")]
    fn local(&self, _controls: &Controls, actions: &[Self::Command], _room: &mut Connection<Self>) -> Result {
        if actions.is_empty() {
            return Ok(());
        }
        Err(agentengine_core::Fault::new("a local action has no sender in a network game")
            .fix("handle the action in Multiplayer::local and send a registered request"))
    }
    /// Register the roots and typed messages of this game once, before admitting players.
    fn network(_plan: &mut Plan<Self>) {}
    /// One sample per tick. Default is neutral input.
    type Input: Wire + Default + Clone + PartialEq;
    /// The part of the game to send to one player. Never a save or the whole world.
    type View: Wire;

    fn input(&self, peer: PeerId, controls: &Controls) -> Self::Input;
    /// Check axes, aim and other bounds before an input enters the queue.
    /// Check permissions and collisions in [`Game::step`], where they take effect.
    fn validate(_input: &Self::Input) -> Result {
        Ok(())
    }
    /// How to fill a missing input. Clear edges and relative deltas even when holding a direction.
    fn missing(_last: Option<&Self::Input>, _consecutive: u32) -> Self::Input {
        Self::Input::default()
    }
    fn command(peer: PeerId, input: Self::Input) -> Self::Command;
    /// Ordered before any movement on the first tick of membership.
    fn joined(_peer: PeerId) -> Option<Self::Command> {
        None
    }
    /// The same as [`joined`](Self::joined), for a game that gives a player back what was theirs. The host alone knows
    /// `who` it is. A room that goes on from a saved game begins with [`left`](Self::left) for everybody who was in it then,
    /// but not for a host who is still the same and has not left.
    fn joined_as(peer: PeerId, _who: Who) -> Option<Self::Command> {
        Self::joined(peer)
    }
    fn left(_peer: PeerId) -> Option<Self::Command> {
        None
    }

    /// Create a guest's local state. Override if the host creates private objects at startup.
    fn replica(start: &mut Start, _peer: PeerId) -> Result<Self> {
        Self::new(start)
    }
    /// Once per guest update after corrections, including the initial baseline. Select a local
    /// camera or update cosmetics here. Leave the registered fields to the host and motor.
    fn present(&mut self, _peer: PeerId) {}
    /// The player whose surroundings to load on this guest. The host keeps
    /// every anchor. By default each player has an Anchor with their Owner.
    /// Override for an absolute view with privately named local markers.
    fn map_anchor(&self, peer: PeerId) -> Option<agentengine_world::Entity> {
        let world = &self.map()?.world;
        world
            .all::<agentengine_scene::Anchor>()
            .find_map(|(id, _)| (world.get::<Owner>(id) == Some(&Owner(peer))).then_some(id))
    }
    fn view_for(&self, peer: PeerId) -> Self::View;
    /// Apply an absolute sample. A later sample must work even when an earlier one was lost.
    fn apply(&mut self, peer: PeerId, view: Self::View) -> Result;
}

#[cfg(any(not(feature = "packaged"), feature = "p2p"))]
mod room;

impl<C> crate::Step<'_, C> {
    /// Deliver a confirmed cue once, including through packet loss. A later join never repeats it.
    pub fn event<T: Wire>(&mut self, audience: Audience, value: T) {
        if self.told.emitted.len() >= messages::LIMIT {
            self.told.faults.push(agentengine_net::stream::full());
            return;
        }
        match Emitted::new(audience, value) {
            Ok(event) => self.told.emitted.push(event),
            Err(fault) => self.told.faults.push(fault),
        }
    }
}

#[cfg(all(test, not(feature = "packaged")))]
mod tests;
