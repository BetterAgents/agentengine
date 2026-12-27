//! Short-lived, single-use invitations. Only a configured relay or an explicit LAN address is usable.
use super::{Route, problem};
use agentengine_core::{Fault, Result};
use iroh::{EndpointAddr, EndpointId};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) fn bad() -> Fault {
    Fault::new("invalid room invitation").fix("copy a fresh invitation from the host for the same network mode")
}
pub(super) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| problem("cannot create a private invitation"))?;
    Ok(bytes)
}
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}
fn decode<const N: usize>(text: &str) -> Result<[u8; N]> {
    if text.len() != 2 * N || !text.is_ascii() {
        return Err(bad());
    }
    let mut bytes = [0; N];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
    }
    Ok(bytes)
}

#[derive(Clone)]
pub struct Invitation(String);
impl std::fmt::Debug for Invitation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Invitation(<private>)")
    }
}
impl Invitation {
    /// For a private clipboard or an invitation field. Never pass this as a command-line argument.
    pub fn text(&self) -> &str {
        &self.0
    }
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.len() > 384 || !text.is_ascii() {
            return Err(bad());
        }
        let value = Self(text.to_owned());
        value.parts()?;
        Ok(value)
    }
    fn parts(&self) -> Result<Parts<'_>> {
        let mut values = self.0.split('|');
        if values.next() != Some("ae1") {
            return Err(bad());
        }
        let host = values.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
        let room = decode(values.next().ok_or_else(bad)?)?;
        let token = decode(values.next().ok_or_else(bad)?)?;
        let route = values.next().ok_or_else(bad)?;
        if values.next().is_some() || route.is_empty() {
            return Err(bad());
        }
        Ok(Parts { host, room, token, route })
    }
    pub(super) fn connect(&self, route: &Route) -> Result<(EndpointAddr, [u8; 48])> {
        let parts = self.parts()?;
        let addr = EndpointAddr::new(parts.host);
        let addr = match route {
            Route::Lan(local) => {
                let addr_hint: SocketAddr =
                    parts.route.strip_prefix("lan:").ok_or_else(bad)?.parse().map_err(|_| bad())?;
                if !local_address(addr_hint.ip())
                    || addr_hint.port() == 0
                    || local.is_loopback() != addr_hint.ip().is_loopback()
                {
                    return Err(bad());
                }
                addr.with_ip_addr(addr_hint)
            }
            Route::Internet { relay, .. } => {
                if parts.route != route.hint()? {
                    return Err(bad());
                }
                addr.with_relay_url(relay.parse().map_err(|_| bad())?)
            }
        };
        let mut proof = [0; 48];
        proof[..16].copy_from_slice(&parts.room);
        proof[16..].copy_from_slice(&parts.token);
        Ok((addr, proof))
    }
}
struct Parts<'a> {
    host: EndpointId,
    room: [u8; 16],
    token: [u8; 32],
    route: &'a str,
}

pub(super) fn local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unique_local() || v.is_unicast_link_local(),
    }
}

#[derive(Clone)]
pub(super) struct Book {
    room: [u8; 16],
    passes: Arc<Mutex<Vec<(blake3::Hash, Instant)>>>,
}
impl Book {
    pub fn new() -> Result<Self> {
        Ok(Self { room: random()?, passes: Arc::default() })
    }
    pub fn issue(&self, host: EndpointId, hint: &str, ttl: Duration) -> Result<Invitation> {
        if ttl.is_zero() || ttl > Duration::from_secs(600) {
            return Err(
                Fault::new("invalid invitation lifetime").fix("choose a positive lifetime of at most ten minutes")
            );
        }
        let token = random::<32>()?;
        let now = Instant::now();
        let mut passes = self.passes.lock().map_err(|_| bad())?;
        passes.retain(|(_, end)| *end > now);
        if passes.len() >= 16 {
            return Err(Fault::new("sixteen invitations are still valid")
                .fix("revoke unused invitations or wait for one to expire"));
        }
        passes.push((blake3::hash(&token), now + ttl));
        Ok(Invitation(format!("ae1|{host}|{}|{}|{hint}", hex(&self.room), hex(&token))))
    }
    pub fn revoke(&self) {
        if let Ok(mut passes) = self.passes.lock() {
            passes.clear();
        }
    }
    pub fn take(&self, proof: &[u8], now: Instant) -> bool {
        if proof.len() != 48 || proof[..16] != self.room {
            return false;
        }
        let key = blake3::hash(&proof[16..]);
        let Ok(mut passes) = self.passes.lock() else { return false };
        passes.retain(|(_, end)| *end > now);
        if let Some(index) = passes.iter().position(|(token, _)| *token == key) {
            passes.swap_remove(index);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_ticket_is_single_use_expires_and_never_selects_a_provider() -> Result {
        let book = Book::new()?;
        let host = iroh::SecretKey::from_bytes(&random()?).public();
        let issue = || book.issue(host, "lan:127.0.0.1:2000", Duration::from_secs(5));
        let value = issue()?;
        assert_eq!(format!("{value:?}"), "Invitation(<private>)");
        let copy = Invitation::parse(value.text())?;
        let route = Route::local();
        let (_, proof) = copy.connect(&route)?;
        assert!(!Book::new()?.take(&proof, Instant::now()));
        assert!(book.take(&proof, Instant::now()));
        assert!(!book.take(&proof, Instant::now()));
        let (_, proof) = issue()?.connect(&route)?;
        assert!(!book.take(&proof, Instant::now() + Duration::from_secs(10)));
        let provider = Route::Internet { relay: "https://relay.example".into(), relay_only: true };
        assert!(copy.connect(&provider).is_err());
        let ticket = book.issue(host, &provider.hint()?, Duration::from_secs(1))?;
        assert!(
            ticket.connect(&Route::Internet { relay: "https://another.example".into(), relay_only: true }).is_err()
        );
        assert!(ticket.connect(&Route::Internet { relay: "https://relay.example".into(), relay_only: false }).is_err());
        let (addr, _) = ticket.connect(&provider)?;
        assert_eq!(addr.ip_addrs().count(), 0);
        assert_eq!(addr.relay_urls().count(), 1);
        assert!(Invitation::parse("abc").is_err());
        Ok(())
    }
}
