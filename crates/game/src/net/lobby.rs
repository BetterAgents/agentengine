//! A local menu can be drawn and tested even in a build without a live transport.
use super::PeerId;
use crate::Saved;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LobbyStage {
    #[default]
    Menu,
    Joining,
    Solo,
    Hosting,
    Guest,
}

/// A saved game that the player can go on with, together with others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedRoom {
    /// A page has no picture for one of a room.
    pub saved: Saved,
    /// It is one of the game alone. In the room it goes on as a copy, and the one of the game alone stays as it is.
    pub solo: bool,
}

/// Presentation only. No credentials, network handles or gameplay commands.
#[derive(Clone, Debug, Default)]
pub struct Lobby {
    pub stage: LobbyStage,
    /// The local address or connection policy chosen at this machine.
    pub route: String,
    /// The menu can look for another route, including a network that just appeared.
    pub other_routes: bool,
    /// An internet connection with direct paths can disclose the local address to the other peer.
    pub shares_address: bool,
    /// The player asked for the room controls. A room goes on meanwhile, and a game alone waits.
    pub controls: bool,
    pub local: Option<PeerId>,
    pub players: Vec<PeerId>,
    pub can_invite: bool,
    pub notice: String,
    /// What [`LobbyAction::Continue`] takes, the newest first. Only the menu has them.
    pub saves: Vec<SavedRoom>,
    /// A guest sees the selected path and round trip to the host.
    pub latency_ms: Option<u64>,
    pub relayed: bool,
}

/// A local action from the menu. Only Host, Continue and Join can open a connection. Only Join reads
/// the clipboard. Copy writes a fresh single-use invitation directly to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LobbyAction {
    NextRoute,
    Solo,
    Host,
    /// Host the saved game at this place in [`Lobby::saves`].
    Continue(usize),
    Join,
    Copy,
    Revoke,
    Controls,
    Leave,
    Quit,
}
