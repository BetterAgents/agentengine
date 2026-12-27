//! A local menu can be drawn and tested even in a build without a live transport.
use super::PeerId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LobbyStage {
    #[default]
    Menu,
    Joining,
    Solo,
    Hosting,
    Guest,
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
    /// The player specifically asked to navigate the room controls while the game continues.
    pub controls: bool,
    pub local: Option<PeerId>,
    pub players: Vec<PeerId>,
    pub can_invite: bool,
    pub notice: String,
    /// A guest sees the selected path and round trip to the host.
    pub latency_ms: Option<u64>,
    pub relayed: bool,
}

/// A local action from the menu. Only Host and Join can open a connection. Only Join reads
/// the clipboard. Copy writes a fresh single-use invitation directly to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LobbyAction {
    NextRoute,
    Solo,
    Host,
    Join,
    Copy,
    Revoke,
    Controls,
    Leave,
    Quit,
}
