//! The optional real transport. Only listen or join starts a network worker. The game polls
//! authenticated pipes at tick boundaries. Neither a clock nor an endpoint enters game state.
mod invite;
mod pipe;
pub use invite::Invitation;
pub use pipe::{Path, Pipe, RouteStats};

use crate::{Wire, stream::malformed};
use agentengine_core::{Fault, Result};
use invite::{Book, bad, local_address};
use iroh::{
    Endpoint, EndpointId, RelayConfig, RelayMap, RelayMode, RelayUrl,
    endpoint::{Builder, presets},
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::timeout;

const PROTOCOL: &[u8] = b"agentengine/play/1";
const HANDSHAKE: Duration = Duration::from_secs(10);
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
impl Identity {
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
    Bound(EndpointId, String),
    Connected(Box<Pipe>),
    Failed(Fault),
}
/// A network endpoint for a single room. Opening is asynchronous. Call poll on every tick.
pub struct Node {
    notices: mpsc::Receiver<Notice>,
    book: Option<Book>,
    bound: Option<(EndpointId, String)>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Node {
    pub fn listen(route: Route, identity: Identity) -> Result<Self> {
        Self::start(route, identity, None, |b| b)
    }
    pub fn join(route: Route, identity: Identity, invite: &Invitation) -> Result<Self> {
        Self::start(route, identity, Some(invite), |b| b)
    }
    fn start(
        route: Route,
        identity: Identity,
        invite: Option<&Invitation>,
        configure: impl FnOnce(Builder) -> Builder,
    ) -> Result<Self> {
        let target = invite.map(|i| i.connect(&route)).transpose()?;
        // Only the guest opens the control stream. Only the host may start a baseline stream.
        // Bound QUIC buffering as well as the channels feeding the game.
        let host = target.is_none();
        let budget = crate::stream::BACKLOG as u32;
        let transport = iroh::endpoint::QuicTransportConfig::builder()
            .max_concurrent_bidi_streams(u32::from(host).into())
            .max_concurrent_uni_streams(u32::from(!host).into())
            .stream_receive_window(budget.into())
            .receive_window((2 * budget).into())
            .send_window(2 * u64::from(budget))
            .datagram_receive_buffer_size(Some(64 * crate::DATAGRAM))
            .datagram_send_buffer_size(16 * crate::DATAGRAM)
            .build();
        let builder = configure(route.builder()?.transport_config(transport));
        let book = target.is_none().then(Book::new).transpose()?;
        let tickets = book.clone();
        let (send, notices) = mpsc::channel(16);
        let (stop, stopped) = oneshot::channel();
        let thread=std::thread::Builder::new().name("multiplayer".into()).spawn(move||{
            let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build();
            let Ok(runtime)=runtime else{let _=send.try_send(Notice::Failed(problem("cannot start the multiplayer runtime")));return;};
            let result=runtime.block_on(async{
                let bind=async{
                    let endpoint=builder.bind().await.map_err(|_|problem("cannot open the multiplayer endpoint"))?;
                    if matches!(route,Route::Internet{..}){endpoint.online().await;}
                    Ok::<_,Fault>(endpoint)
                };
                tokio::pin!(stopped);
                let endpoint=tokio::select!{
                    _=&mut stopped=>return Ok(()),
                    result=timeout(HANDSHAKE,bind)=>result.map_err(|_|problem("the configured relay did not become available"))??,
                };
                let run=async{
                    if let Some((address,proof))=target{
                        let dial=async{
                            let host=address.id;
                            let conn=endpoint.connect(address,PROTOCOL).await.map_err(|_|problem("the host is unreachable"))?;
                            if conn.remote_id()!=host{return Err(bad());}
                            let (mut write,mut read)=conn.open_bi().await.map_err(|_|pipe::gone())?;
                            let mut hello=proof.to_vec();
                            identity.write(&mut hello)?;
                            pipe::write(&mut write,&hello).await?;
                            let answer=pipe::read(&mut read,1).await?;
                            if answer[0]!=0{return Err(rejected(answer[0]));}
                            Ok(Pipe::open(conn,write,read,false))
                        };
                        let pipe=timeout(HANDSHAKE,dial).await.map_err(|_|problem("the host did not answer in time"))??;
                        send.try_send(Notice::Connected(Box::new(pipe))).map_err(|_|pipe::gone())?;
                        std::future::pending::<()>().await;
                    }else{
                        let hint=match &route{
                            Route::Lan(ip)=>{
                                let address=endpoint.addr().ip_addrs().copied().find(|a|a.ip()==*ip)
                                    .ok_or_else(||problem("the LAN interface has no reachable address"))?;
                                format!("lan:{address}")
                            }
                            Route::Internet{..}=>route.hint()?,
                        };
                        send.try_send(Notice::Bound(endpoint.id(),hint)).map_err(|_|pipe::gone())?;
                        let slots=Arc::new(Semaphore::new(16));
                        let members=Arc::new(Semaphore::new(crate::PLAYERS-1));
                        let book=tickets.ok_or_else(bad)?;
                        while let Some(incoming)=endpoint.accept().await{
                            let Ok(slot)=slots.clone().try_acquire_owned()else{incoming.refuse();continue};
                            let (book,deliver,members)=(book.clone(),send.clone(),members.clone());
                            tokio::spawn(async move{
                                let _slot=slot;
                                let handshake=async{
                                    let conn=incoming.await.map_err(|_|pipe::gone())?;
                                    let (mut write,mut read)=conn.accept_bi().await.map_err(|_|pipe::gone())?;
                                    let hello=pipe::read(&mut read,256).await?;
                                    let mut bytes=hello.as_slice();
                                    let proof=crate::take(&mut bytes,48)?;
                                    let other=Identity::read(&mut bytes)?;
                                    if !bytes.is_empty(){return Err(malformed());}
                                    let member=members.try_acquire_owned();
                                    let code=if !book.take(proof,Instant::now()){1}
                                        else if member.is_err(){9}else{identity.compare(&other)};
                                    pipe::write(&mut write,&[code]).await?;
                                    if code!=0{
                                        let _=write.finish();
                                        let _=write.stopped().await;
                                        return Ok(());
                                    }
                                    let mut pipe=Pipe::open(conn,write,read,true);
                                    pipe.member=member.ok();
                                    deliver.try_send(Notice::Connected(Box::new(pipe))).map_err(|_|pipe::gone())
                                };
                                let _=timeout(HANDSHAKE,handshake).await;
                            });
                        }
                    }
                    Ok(())
                };
                let result=tokio::select!{_=&mut stopped=>Ok(()),result=run=>result};
                let _=timeout(Duration::from_secs(2),endpoint.close()).await;
                result
            });
            if let Err(fault)=result{let _=send.try_send(Notice::Failed(fault));}
        }).map_err(|_|problem("cannot start the multiplayer thread"))?;
        Ok(Self { notices, book, bound: None, stop: Some(stop), thread: Some(thread) })
    }
    pub fn ready(&self) -> bool {
        self.bound.is_some()
    }
    pub fn invite(&self, ttl: Duration) -> Result<Invitation> {
        let (host, hint) = self
            .bound
            .as_ref()
            .ok_or_else(|| Fault::new("the host is still opening").fix("poll the endpoint until it is ready"))?;
        self.book.as_ref().ok_or_else(bad)?.issue(*host, hint, ttl)
    }
    pub fn revoke(&self) {
        if let Some(book) = &self.book {
            book.revoke();
        }
    }
    pub fn poll(&mut self) -> Result<Option<Pipe>> {
        loop {
            match self.notices.try_recv() {
                Ok(Notice::Bound(host, hint)) => self.bound = Some((host, hint)),
                Ok(Notice::Connected(pipe)) => return Ok(Some(*pipe)),
                Ok(Notice::Failed(fault)) => return Err(fault),
                Err(mpsc::error::TryRecvError::Empty) => return Ok(None),
                Err(mpsc::error::TryRecvError::Disconnected) => return Err(pipe::gone()),
            }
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
