use super::*;
use crate::{DATAGRAM, stream::FRAME};
use tokio::time::timeout;

fn identity() -> Identity {
    Identity { game: [1; 32], protocol: 1, rate: 60, scene: [2; 32], schema: [3; 32], content: [4; 32], rules: [5; 32] }
}

async fn until<T>(mut get: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    timeout(Duration::from_secs(12), async {
        let mut tick = tokio::time::interval(Duration::from_millis(3));
        loop {
            tick.tick().await;
            if let Some(value) = get()? {
                return Ok(value);
            }
        }
    })
    .await
    .map_err(|_| problem("the test endpoint timed out"))?
}
async fn invite(host: &mut Node) -> Result<Invitation> {
    until(|| {
        assert!(host.poll()?.is_none());
        Ok(host.ready().then_some(()))
    })
    .await?;
    host.invite(Duration::from_secs(30))
}

async fn exchange(host: &mut Pipe, guest: &mut Pipe) -> Result {
    assert!(guest.datagram(vec![0; DATAGRAM + 1]).is_err());
    assert!(guest.control(vec![0; FRAME + 1]).is_err());
    assert!(guest.control(vec![]).is_err());
    assert!(guest.baseline(vec![3]).is_err());
    host.baseline(vec![7; 2 * FRAME])?;
    host.baseline(vec![8])?;
    host.baseline(vec![9])?;
    assert!(host.baseline(vec![10]).is_err());
    host.control(vec![3; FRAME])?;
    host.control(vec![4])?;
    guest.datagram(vec![5; 32])?;
    assert_eq!(until(|| Ok(host.read_datagram())).await?, vec![5; 32]);
    host.datagram(vec![6; DATAGRAM])?;
    assert_eq!(until(|| Ok(guest.read_datagram())).await?, vec![6; DATAGRAM]);
    assert_eq!(until(|| Ok(guest.read_control())).await?, vec![3; FRAME]);
    assert_eq!(until(|| Ok(guest.read_control())).await?, vec![4]);
    assert_eq!(until(|| Ok(guest.read_baseline())).await?, vec![7; 2 * FRAME]);
    assert_eq!(until(|| Ok(guest.read_baseline())).await?, vec![8]);
    assert_eq!(until(|| Ok(guest.read_baseline())).await?, vec![9]);
    assert_eq!(guest.poll()?.received, (3 * FRAME + DATAGRAM + 3) as u64);
    assert_eq!(host.poll()?.received, 32);
    Ok(())
}

#[tokio::test]
async fn two_workers_use_the_loopback_interface_and_notice_leaving() -> Result {
    let mut host = Node::listen(Route::local(), identity())?;
    let pass = invite(&mut host).await?;
    let mut guest = Node::join(Route::local(), identity(), &pass)?;
    let mut first = until(|| host.poll()).await?;
    let mut second = until(|| guest.poll()).await?;
    exchange(&mut first, &mut second).await?;
    assert_eq!(first.poll()?.path, Path::Direct);
    assert_eq!(second.poll()?.path, Path::Direct);
    drop(second);
    until(|| Ok(first.poll().err())).await?;
    guest.shutdown();
    host.shutdown();
    Ok(())
}

#[tokio::test]
async fn mismatches_and_spent_invitations_do_not_create_members() -> Result {
    let mut host = Node::listen(Route::local(), identity())?;
    let pass = invite(&mut host).await?;
    let wrong = Identity { schema: [9; 32], ..identity() };
    let mut guest = Node::join(Route::local(), wrong, &pass)?;
    let error = until(|| Ok(guest.poll().err())).await?;
    assert!(error.cause.contains("schema"), "{error}");
    guest.shutdown();
    let mut guest = Node::join(Route::local(), identity(), &pass)?;
    let error = until(|| Ok(guest.poll().err())).await?;
    assert!(error.cause.contains("already used"), "{error}");
    guest.shutdown();
    let pass = invite(&mut host).await?;
    host.revoke();
    let mut guest = Node::join(Route::local(), identity(), &pass)?;
    let error = until(|| Ok(guest.poll().err())).await?;
    assert!(error.cause.contains("revoked"), "{error}");
    assert!(host.poll()?.is_none());
    guest.shutdown();
    host.shutdown();
    Ok(())
}

#[test]
fn only_explicit_private_interfaces_and_configured_https_relays() {
    for ip in ["0.0.0.0", "::", "192.0.2.3"] {
        assert!(Route::Lan(ip.parse().unwrap()).builder().is_err());
    }
    for url in
        ["http://relay.example", "https://name@relay.example", "https://relay.example?x=1", "https://relay.example/#x"]
    {
        assert!(Route::Internet { relay: url.into(), relay_only: true }.builder().is_err());
    }
}

#[cfg(feature = "relay-tests")]
#[tokio::test]
async fn the_same_protocol_survives_a_relay_and_a_direct_upgrade()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use iroh_relay::{
        server::{CertConfig, RelayConfig as LocalRelay, RelayUrls, Server, ServerConfig, TlsConfig, testing},
        tls::CaTlsConfig,
    };
    let (certs, server_config) = testing::self_signed_tls_certs_and_config();
    let socket = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let url: RelayUrl = format!("https://{}", socket.local_addr()?).parse()?;
    // Keep the listener and certificate so the same service can return on the same port.
    let settings = || -> std::result::Result<_, Box<dyn std::error::Error + Send + Sync>> {
        let mut relay = LocalRelay::new((Ipv4Addr::LOCALHOST, 0));
        let tls = CertConfig::Manual { server_config: server_config.clone() };
        relay.tls = Some(TlsConfig::from_https_listener(socket.try_clone()?, tls)?);
        relay.relay_urls = Some(RelayUrls::new([url.clone()])?);
        let mut config = ServerConfig::default();
        config.relay = Some(relay);
        Ok(config)
    };
    for relay_only in [true, false] {
        let service = Server::spawn(settings()?).await?;
        let route = Route::Internet { relay: url.to_string(), relay_only };
        let configure = |builder: Builder| {
            let builder = builder.ca_tls_config(CaTlsConfig::custom_roots(certs.clone()));
            if relay_only { builder } else { builder.clear_ip_transports().bind_addr("127.0.0.1:0").unwrap() }
        };
        let mut host = Node::start(route.clone(), identity(), None, configure)?;
        let pass = invite(&mut host).await?;
        assert!(!pass.text().contains("127.0.0.1"));
        let mut guest = Node::start(route.clone(), identity(), Some(&pass), configure)?;
        let mut first = until(|| host.poll()).await?;
        let mut second = until(|| guest.poll()).await?;
        exchange(&mut first, &mut second).await?;
        if relay_only {
            assert_eq!(first.poll()?.path, Path::Relay);
            assert_eq!(second.poll()?.path, Path::Relay);
            assert!(!first.has_direct_path());
            assert!(!second.has_direct_path());
            let mut peers = vec![(guest, first, second)];
            for _ in 2..crate::PLAYERS {
                let pass = invite(&mut host).await?;
                let mut node = Node::start(route.clone(), identity(), Some(&pass), configure)?;
                let server = until(|| host.poll()).await?;
                let client = until(|| node.poll()).await?;
                peers.push((node, server, client));
            }
            let pass = invite(&mut host).await?;
            let mut extra = Node::start(route.clone(), identity(), Some(&pass), configure)?;
            let fault = until(|| Ok(extra.poll().err())).await?;
            assert!(fault.cause.contains("full"), "{fault}");
            relay_traffic(&mut peers).await?;
            drop(peers);
            extra.shutdown();
            host.shutdown();
            service.shutdown().await?;
            continue;
        }
        until(|| Ok((second.poll()?.path == Path::Direct).then_some(()))).await?;
        second.datagram(vec![13])?;
        assert_eq!(until(|| Ok(first.read_datagram())).await?, vec![13]);

        // Established direct paths do not need the relay, but new invitations do.
        service.shutdown().await?;
        until(|| {
            assert!(host.poll()?.is_none());
            Ok((!host.ready()).then_some(()))
        })
        .await?;
        assert!(host.invite(Duration::from_secs(10)).is_err());
        second.control(vec![14])?;
        assert_eq!(until(|| Ok(first.read_control())).await?, vec![14]);

        let service = Server::spawn(settings()?).await?;
        let pass = invite(&mut host).await?;
        // Both guests allow direct paths, but the newcomer has no UDP transport.
        // A relayed arrival must not move the existing guest off its direct path.
        let mut other = Node::start(route, identity(), Some(&pass), |b| configure(b).clear_ip_transports())?;
        let mut third = until(|| host.poll()).await?;
        let mut fourth = until(|| other.poll()).await?;
        exchange(&mut third, &mut fourth).await?;
        assert_eq!(third.poll()?.path, Path::Relay);
        assert_eq!(fourth.poll()?.path, Path::Relay);
        first.control(vec![15])?;
        assert_eq!(until(|| Ok(second.read_control())).await?, vec![15]);
        assert_eq!(second.poll()?.path, Path::Direct);
        drop((first, second, third, fourth));
        other.shutdown();
        guest.shutdown();
        host.shutdown();
        service.shutdown().await?;
    }
    Ok(())
}

#[cfg(feature = "relay-tests")]
async fn relay_traffic(peers: &mut [(Node, Pipe, Pipe)]) -> Result {
    let counters = |peers: &mut [(Node, Pipe, Pipe)]| -> Result<[u64; 4]> {
        let mut total = [0; 4];
        for (_, server, client) in peers {
            let a = server.poll()?;
            let b = client.poll()?;
            assert_eq!((a.path, b.path), (Path::Relay, Path::Relay));
            assert!(!server.has_direct_path() && !client.has_direct_path());
            total[0] += a.sent;
            total[1] += b.sent;
            total[2] += a.transport_sent;
            total[3] += b.transport_sent;
        }
        Ok(total)
    };
    let before = counters(peers)?;
    let mut clock = tokio::time::interval(Duration::from_secs_f64(1. / 60.));
    for t in 0..60 {
        clock.tick().await;
        for (_, server, client) in &mut *peers {
            client.datagram(vec![t; 32])?;
            if t % 3 == 0 {
                server.datagram(vec![t; DATAGRAM])?;
            }
        }
    }
    for (_, server, client) in &mut *peers {
        assert_eq!(until(|| Ok(server.read_datagram())).await?.len(), 32);
        assert_eq!(until(|| Ok(client.read_datagram())).await?.len(), DATAGRAM);
    }
    let after = counters(peers)?;
    let diff: [u64; 4] = std::array::from_fn(|i| after[i] - before[i]);
    assert_eq!(&diff[..2], &[140000, 13440]);
    println!("Seven relayed connections, 60 ticks, application and transport bytes by sender {diff:?}");
    Ok(())
}
