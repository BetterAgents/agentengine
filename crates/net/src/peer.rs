//! The optional real transport. Only listen or join starts a network worker. The game polls
//! authenticated pipes at tick boundaries. Neither a clock nor an endpoint enters game state.
mod invite;
mod patience;
mod pipe;
#[cfg(feature = "voice")]
mod voice;
mod worker;
pub use invite::Invitation;
pub use patience::Patience;
pub use pipe::{Path, Pipe, RouteStats};
#[cfg(feature = "voice")]
pub use voice::{Switch, VoiceEnd, VoiceGrant, VoiceRoster};

use crate::{
    Wire,
    stream::malformed,
    window::{LEAST, MOST},
};
use agentengine_core::{Fault, Result};
use invite::{Book, bad, local_address};
use iroh::{
    Endpoint, EndpointId, RelayConfig, RelayMap, RelayMode, RelayUrl, SecretKey,
    endpoint::{Builder, QuicTransportConfig, presets},
};
use patience::within;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

const PROTOCOL: &[u8] = b"agentengine/play/1";
const HANDSHAKE: Duration = Duration::from_secs(10);
const VOICE_CHAT: &[u8] = &[crate::VOICE, 1];
const GAME_SEND: usize = 16 * crate::DATAGRAM;

// A plain room keeps the original hello and reply, including in a build with voice.
#[derive(Clone)]
enum Chat {
    Off,
    #[cfg(feature = "voice")]
    Host(Switch),
    #[cfg(feature = "voice")]
    Guest([u8; 32]),
}
impl Chat {
    fn capability(&self) -> &'static [u8] {
        if matches!(self, Self::Off) { &[] } else { VOICE_CHAT }
    }

    fn send_capacity(&self) -> usize {
        if matches!(self, Self::Off) { GAME_SEND } else { GAME_SEND + 8 * crate::DATAGRAM }
    }
}

/// Only the guest opens the control stream. Only the host may start a baseline stream.
/// Bound QUIC buffering as well as the channels feeding the game. QUIC takes a window of a stream before the other side
/// has read it. That stands before every later event, and `RouteStats::queued` does not count it. The host takes the
/// least. The guest starts with it, over both streams together, and its pipe changes it to what the link carries.
fn transport(host: bool, chat: &Chat) -> QuicTransportConfig {
    let budget = 2 * crate::stream::BACKLOG as u32;
    let (stream, both) = if host { (LEAST, budget) } else { (MOST, LEAST) };
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(u32::from(host).into())
        .max_concurrent_uni_streams(u32::from(!host).into())
        .stream_receive_window(stream.into())
        .receive_window(both.into())
        .send_window(budget.into())
        .datagram_receive_buffer_size(Some(64 * crate::DATAGRAM))
        .datagram_send_buffer_size(chat.send_capacity())
        .build()
}

/// One initial admission snapshot and at most two replacements for a slow join.
pub const BASELINES: u32 = 3;
fn problem(what: &str) -> Fault {
    Fault::new(what).fix("check the route, obtain a fresh invitation and rejoin the room")
}

#[derive(Clone, Debug)]
pub enum Route {
    /// A particular private interface. No public discovery, port mapping or relay.
    Lan(IpAddr),
    /// An operator-configured HTTPS relay. Direct paths reveal the peers' addresses to each other.
    Internet { relay: String, relay_only: bool },
}
impl Route {
    pub fn local() -> Self {
        Self::Lan(Ipv4Addr::LOCALHOST.into())
    }
    /// Private addresses on active interfaces for an explicit LAN choice. No peer discovery.
    pub fn lan_addresses() -> Vec<IpAddr> {
        let mut addresses = Vec::new();
        for interface in netdev::get_interfaces().into_iter().filter(|i| i.is_up()) {
            addresses.extend(interface.ipv4_addrs().into_iter().filter(|a| a.is_private()).map(IpAddr::V4));
            addresses.extend(interface.ipv6_addrs().into_iter().filter(|a| a.is_unique_local()).map(IpAddr::V6));
        }
        addresses.sort_unstable();
        addresses.dedup();
        addresses
    }
    fn url(&self) -> Result<RelayUrl> {
        let Self::Internet { relay, .. } = self else { return Err(bad()) };
        let invalid = || {
            Fault::new("invalid game relay address")
                .fix("use the configured HTTPS relay URL without credentials, query or fragment")
        };
        let url: RelayUrl = relay.parse().map_err(|_| invalid())?;
        if url.scheme() != "https"
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        Ok(url)
    }
    fn hint(&self) -> Result<String> {
        let Self::Internet { relay_only, .. } = self else { return Err(bad()) };
        let url = self.url()?;
        Ok(format!(
            "{}:{}",
            if *relay_only { "relay" } else { "internet" },
            blake3::hash(url.as_str().as_bytes()).to_hex()
        ))
    }
    fn builder(&self) -> Result<Builder> {
        let start = Endpoint::builder(presets::Minimal).alpns(vec![PROTOCOL.to_vec()]);
        match self {
            Self::Lan(ip) => {
                if !local_address(*ip) {
                    return Err(Fault::new("LAN play needs a particular local address")
                        .fix("choose the private IP of your network interface, or use Route::local() on one machine"));
                }
                Ok(start
                    .clear_ip_transports()
                    .bind_addr(SocketAddr::new(*ip, 0))
                    .map_err(|_| problem("cannot bind the LAN address"))?
                    .relay_mode(RelayMode::Disabled))
            }
            Self::Internet { relay_only, .. } => {
                let start = if *relay_only { start.clear_ip_transports() } else { start };
                let map: RelayMap = RelayConfig::new(self.url()?, None).into();
                Ok(start.relay_mode(RelayMode::Custom(map)))
            }
        }
    }
}

crate::message! {
    /// Fingerprint the simulation inputs that must match. The scene and game names are digests too.
    #[derive(Clone,Copy,Debug,PartialEq,Eq)]
    pub struct Identity{
        game:[u8;32],protocol:u32,rate:u32,scene:[u8;32],schema:[u8;32],content:[u8;32],rules:[u8;32]
    }
}
/// The private, random seed of one player. Their key in each game comes from it.
pub type Seed = [u8; 32];

impl Identity {
    /// Never the same for two games, so nobody can follow a player from one to the other.
    fn key(&self, seed: Option<Seed>) -> Result<SecretKey> {
        let bytes = match seed {
            Some(seed) => *blake3::keyed_hash(&seed, &self.game).as_bytes(),
            None => invite::random()?,
        };
        Ok(SecretKey::from_bytes(&bytes))
    }
    /// What [`Pipe::remote_key`] tells a host about the player with this seed.
    pub fn public_key(&self, seed: Seed) -> Result<[u8; 32]> {
        Ok(*self.key(Some(seed))?.public().as_bytes())
    }
    fn compare(&self, other: &Self) -> u8 {
        if self.game != other.game {
            2
        } else if self.protocol != other.protocol {
            3
        } else if self.rate != other.rate {
            4
        } else if self.scene != other.scene {
            5
        } else if self.schema != other.schema {
            6
        } else if self.content != other.content {
            7
        } else if self.rules != other.rules {
            8
        } else {
            0
        }
    }
}
fn rejected(code: u8) -> Fault {
    match code {
        1 => problem("the invitation expired, was revoked or was already used"),
        9 => Fault::new("the multiplayer room is full").fix("wait for a place and request another invitation"),
        10 => Fault::new("voice chat differs between the host and guest")
            .fix("use the same voice setting and a compatible build on both sides"),
        2..=8 => {
            let which =
                ["game", "protocol version", "tick rate", "scene", "message schema", "content", "prediction rules"]
                    [usize::from(code - 2)];
            Fault::new(format!("the host has different {which}"))
                .fix("use matching game builds, assets, tuning and starting scene")
        }
        _ => malformed(),
    }
}

enum Notice {
    Connected(Box<Pipe>),
    Failed(Fault),
}
/// A network endpoint for a single room. Opening is asynchronous. Call poll on every tick.
pub struct Node {
    notices: mpsc::Receiver<Notice>,
    book: Option<Book>,
    address: watch::Receiver<Option<(EndpointId, String)>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(feature = "voice")]
    switch: Option<Switch>,
}
impl Node {
    pub fn listen(route: Route, identity: Identity) -> Result<Self> {
        Self::start(route, identity, None, |b| b)
    }
    pub fn join(route: Route, identity: Identity, invite: &Invitation) -> Result<Self> {
        Self::start(route, identity, Some(invite), |b| b)
    }
    /// Join as the same player each time. The host recognizes them by [`Pipe::remote_key`], which they have to prove. No
    /// other guest learns it.
    pub fn join_as(route: Route, identity: Identity, invite: &Invitation, seed: Seed) -> Result<Self> {
        let secret = identity.key(Some(seed))?;
        Self::start(route, identity, Some(invite), |b| b.secret_key(secret))
    }
    fn start(
        route: Route,
        identity: Identity,
        invite: Option<&Invitation>,
        configure: impl FnOnce(Builder) -> Builder,
    ) -> Result<Self> {
        Self::open(route, identity, invite, Chat::Off, configure)
    }
    fn open(
        route: Route,
        identity: Identity,
        invite: Option<&Invitation>,
        chat: Chat,
        configure: impl FnOnce(Builder) -> Builder,
    ) -> Result<Self> {
        let target = invite.map(|i| i.connect(&route)).transpose()?;
        let builder = configure(route.builder()?.transport_config(transport(target.is_none(), &chat)));
        let (role, book) = if let Some((address, proof)) = target {
            (worker::Role::Guest(address, proof), None)
        } else {
            let book = Book::new()?;
            (worker::Role::Host(book.clone()), Some(book))
        };
        let (send, notices) = mpsc::channel(16);
        let (publish, address) = watch::channel(None);
        let (stop, stopped) = oneshot::channel();
        #[cfg(feature = "voice")]
        let switch = if let Chat::Host(switch) = &chat { Some(switch.clone()) } else { None };
        let worker = worker::Worker { route, identity, send, publish, chat };
        let thread = worker.spawn(builder, role, stopped)?;
        Ok(Self {
            notices,
            book,
            address,
            stop: Some(stop),
            thread: Some(thread),
            #[cfg(feature = "voice")]
            switch,
        })
    }
    /// The host has an address for new guests. An internet host also needs its relay,
    /// even when all existing guests have direct paths.
    pub fn ready(&self) -> bool {
        self.address.borrow().is_some() && !self.notices.is_closed()
    }
    pub fn invite(&self, ttl: Duration) -> Result<Invitation> {
        let (host, hint) = self.address.borrow().clone().filter(|_| !self.notices.is_closed()).ok_or_else(|| {
            Fault::new("the host is waiting for its network route")
                .fix("wait for the local address or configured relay to become available and try again")
        })?;
        self.book.as_ref().ok_or_else(bad)?.issue(host, &hint, ttl)
    }
    pub fn revoke(&self) {
        if let Some(book) = &self.book {
            book.revoke();
        }
    }
    pub fn poll(&mut self) -> Result<Option<Pipe>> {
        match self.notices.try_recv() {
            Ok(Notice::Connected(pipe)) => Ok(Some(*pipe)),
            Ok(Notice::Failed(fault)) => Err(fault),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => Err(pipe::gone()),
        }
    }
    /// Wait for this endpoint's shutdown only when leaving the room, outside the game tick.
    pub fn shutdown(mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Drop for Node {
    fn drop(&mut self) {
        self.stop.take();
    }
}
#[cfg(test)]
mod tests;
