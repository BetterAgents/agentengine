use super::*;
use crate::{DATAGRAM, stream::FRAME};

#[cfg(feature = "voice")]
mod relay;
mod slow;
#[cfg(feature = "voice")]
mod thin;

fn identity() -> Identity {
    Identity { game: [1; 32], protocol: 1, rate: 60, scene: [2; 32], schema: [3; 32], content: [4; 32], rules: [5; 32] }
}

#[test]
fn a_player_has_the_same_key_only_in_one_game() -> Result {
    let seed = Some(invite::random()?);
    let public = |game, seed| Identity { game: [game; 32], ..identity() }.key(seed).map(|secret| secret.public());
    assert_eq!(public(1, seed)?, public(1, seed)?);
    assert_ne!(public(1, seed)?, public(2, seed)?);
    assert_ne!(public(1, None)?, public(1, None)?);
    Ok(())
}

/// Each limit of these tests leaves out the time in which this computer stood still.
async fn soon<T>(work: impl Future<Output = T>) -> Result<T> {
    within(HANDSHAKE, work).await.ok_or_else(|| problem("the test endpoint timed out"))
}
/// Longer than a node waits for anybody, so that it says itself what was missing.
async fn until<T>(mut get: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    within(Duration::from_secs(40), async {
        let mut tick = tokio::time::interval(Duration::from_millis(3));
        loop {
            tick.tick().await;
            if let Some(value) = get()? {
                return Ok(value);
            }
        }
    })
    .await
    .ok_or_else(|| problem("the test endpoint timed out"))?
}
async fn invite(host: &mut Node) -> Result<Invitation> {
    until(|| {
        assert!(host.poll()?.is_none());
        Ok(host.ready().then_some(()))
    })
    .await?;
    host.invite(Duration::from_secs(600))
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

/// The game of the guest stands still for longer than its queue lasts.
#[tokio::test]
async fn a_guest_with_a_full_queue_holds_the_host_back_and_still_gets_datagrams() -> Result {
    let mut host = Node::listen(Route::local(), identity())?;
    let pass = invite(&mut host).await?;
    let mut guest = Node::join(Route::local(), identity(), &pass)?;
    let mut server = until(|| host.poll()).await?;
    let mut client = until(|| guest.poll()).await?;
    // Too many bytes, and then too many frames.
    for (count, size) in [(6, FRAME), (300, 1)] {
        for n in 0..count {
            until(|| {
                let (bytes, frames) = server.queue();
                Ok((bytes + size <= FRAME && frames < 16).then_some(()))
            })
            .await?;
            server.control(vec![n as u8; size])?;
        }
        server.datagram(vec![9; 32])?;
        assert_eq!(until(|| Ok(client.read_datagram())).await?, [9; 32]);
        client.poll()?;
        for n in 0..count {
            assert_eq!(until(|| Ok(client.read_control())).await?, vec![n as u8; size]);
        }
    }
    // The host does not wait for a guest.
    for _ in 0..crate::stream::BACKLOG / FRAME + 1 {
        until(|| Ok((client.queue().0 == 0).then_some(()))).await?;
        client.control(vec![1; FRAME])?;
    }
    until(|| Ok(server.poll().err())).await?;
    guest.shutdown();
    host.shutdown();
    Ok(())
}

#[tokio::test]
async fn plain_rooms_keep_speech_out_of_the_game_even_in_a_voice_build() -> Result {
    let mut host = Node::listen(Route::local(), identity())?;
    let pass = invite(&mut host).await?;
    let mut guest = Node::join(Route::local(), identity(), &pass)?;
    let mut server = until(|| host.poll()).await?;
    let mut client = until(|| guest.poll()).await?;
    let speech = vec![1, crate::VOICE, 1, 8, 0, 0, 1];
    assert!(client.datagram(speech.clone()).is_err());
    #[cfg(feature = "voice")]
    {
        assert!(host.switch().is_none());
        assert!(!client.voice().send(&speech));
        assert!(client.voice().take_queued(1).is_empty());
        assert!(server.confirm_voice(1, 255, 0).is_err());
        assert!(server.voice_grant().is_err());
        assert!(client.apply_voice_grant(&VoiceGrant::default()).is_err());
        assert!(Switch::default().bind(&server, 2).is_err());
    }
    client.raw_datagram(speech)?;
    client.raw_datagram(vec![0, crate::VOICE])?;
    client.datagram(vec![1, 1, 3])?;
    client.control(vec![4])?;
    assert_eq!(until(|| Ok(server.read_datagram())).await?, [1, 1, 3]);
    assert_eq!(until(|| Ok(server.read_control())).await?, [4]);
    assert!(server.read_datagram().is_none());
    assert_eq!(server.poll()?.received, 4);
    drop((client, server));
    guest.shutdown();
    host.shutdown();
    Ok(())
}

#[tokio::test(flavor = "current_thread")]
async fn a_full_send_queue_loses_its_front_and_the_pipe_tells_what_waits()
-> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // One runtime for both ends: QUIC sends nothing between two awaits.
    let buffer = iroh::endpoint::QuicTransportConfig::builder().datagram_send_buffer_size(GAME_SEND).build();
    let guest = Route::local().builder()?.bind().await?;
    let host = Route::local().builder()?.transport_config(buffer).bind().await?;
    let (outgoing, incoming) = soon(async {
        tokio::join!(host.connect(guest.addr(), PROTOCOL), async { guest.accept().await.unwrap().await })
    })
    .await?;
    let (conn, receiver) = (outgoing?, incoming?);
    let (tx, rx) = conn.open_bi().await?;
    let mut pipe = Pipe::open(conn, tx, rx, true, Chat::Off);
    assert_eq!(pipe.waiting(), 0);
    // Two samples of a view, a checkpoint and eight packets of roots.
    let packet = |n: u8| vec![n; if n % 10 < 2 { 50 } else { DATAGRAM }];
    for n in 10..20 {
        pipe.datagram(packet(n))?;
    }
    assert_eq!(pipe.waiting(), 8100);
    for n in 20..30 {
        pipe.datagram(packet(n))?;
    }
    // The view and the checkpoint of the first one go before any of its roots.
    let left: Vec<u8> = (13..30).collect();
    assert_eq!(pipe.waiting(), left.iter().map(|&n| packet(n).len()).sum::<usize>());
    for n in left {
        assert_eq!(soon(receiver.read_datagram()).await??.as_ref(), packet(n));
    }
    assert_eq!(pipe.waiting(), 0);
    drop(pipe);
    guest.close().await;
    host.close().await;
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
            let mut input = vec![t; 32];
            input[..2].copy_from_slice(&[1, 1]);
            client.datagram(input)?;
            if t % 3 == 0 {
                let mut snapshot = vec![t; DATAGRAM];
                snapshot[..2].copy_from_slice(&[1, crate::SNAPSHOT]);
                server.datagram(snapshot)?;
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

#[cfg(feature = "voice")]
mod chat {
    use super::super::voice::Rate;
    use super::*;
    use crate::{HOST, History, PLAYERS, PeerId, SNAPSHOT, VOICE, encode};
    use agentengine_core::Tick;

    fn packet(slot: u8, number: u16) -> Vec<u8> {
        let [lo, hi] = number.to_le_bytes();
        vec![1, VOICE, slot, 0x89, lo, hi, 1]
    }

    struct Guest {
        node: Node,
        server: Pipe,
        client: Pipe,
    }
    impl Guest {
        async fn connect(host: &mut Node, seed: Option<[u8; 32]>) -> Result<Self> {
            let pass = invite(host).await?;
            let mut node = Node::join_voice(Route::local(), identity(), &pass, seed)?;
            let server = until(|| host.poll()).await?;
            let client = until(|| node.poll()).await?;
            Ok(Self { node, server, client })
        }
        async fn ready(&mut self, switch: &Switch, id: PeerId) -> Result<u8> {
            self.client.control(vec![30])?;
            assert_eq!(until(|| Ok(self.server.read_control())).await?, [30]);
            switch.bind(&self.server, id)
        }
        async fn acknowledge(&mut self, current: &VoiceRoster, id: PeerId, listen: u8, block: u8) -> Result {
            let mut announcement = vec![32];
            current.write(&mut announcement)?;
            self.server.control(announcement)?;
            let data = until(|| Ok(self.client.read_control())).await?;
            let mut bytes = data.as_slice();
            assert_eq!(u8::read(&mut bytes)?, 32);
            let roster = VoiceRoster::read(&mut bytes)?;
            assert!(bytes.is_empty() && roster == *current);
            let slot = self.client.set_voice(&roster, id, listen & !block)?;
            assert_eq!(Some(slot), current.slot(id));
            let mut ack = vec![VOICE];
            roster.revision.write(&mut ack)?;
            ack.extend([listen, block]);
            self.client.control(ack)?;
            let data = until(|| Ok(self.server.read_control())).await?;
            let mut bytes = data.as_slice();
            assert_eq!(u8::read(&mut bytes)?, VOICE);
            let revision = u64::read(&mut bytes)?;
            let (listen, block) = (u8::read(&mut bytes)?, u8::read(&mut bytes)?);
            assert!(bytes.is_empty());
            assert!(self.server.confirm_voice(revision, listen, block)?);
            Ok(())
        }
        async fn grant(&mut self, grant: VoiceGrant, transaction: u64, pending: u64) -> Result<bool> {
            let mut data = Vec::new();
            transaction.write(&mut data)?;
            grant.write(&mut data)?;
            self.server.control(data)?;
            let data = until(|| Ok(self.client.read_control())).await?;
            let mut bytes = data.as_slice();
            let reply = u64::read(&mut bytes)?;
            let received = VoiceGrant::read(&mut bytes)?;
            assert!(bytes.is_empty() && received == grant);
            Ok(reply == pending && self.client.apply_voice_grant(&received)?)
        }
        fn leave(self) {
            drop((self.server, self.client));
            self.node.shutdown();
        }
    }

    async fn counts(pipe: &mut Pipe, ready: impl Fn(&RouteStats) -> bool) -> Result<RouteStats> {
        until(|| Ok(Some(pipe.poll()?).filter(&ready))).await
    }

    async fn enqueued(pipe: &Pipe, total: u64) -> Result {
        let inbox = pipe.voice.as_ref().unwrap();
        until(|| Ok((inbox.enqueued() == total).then_some(()))).await
    }

    async fn delivered(pipe: &Pipe, total: u64, end: &VoiceEnd) -> Result<Vec<u8>> {
        // Polling an empty inbox can take the very lock ingress needs. Wait for
        // this one send to reach its queue, then let the worker release the lock.
        enqueued(pipe, total).await?;
        until(|| Ok(end.next())).await
    }

    #[tokio::test]
    async fn capability_has_to_match_in_both_directions() -> Result {
        for voice_host in [false, true] {
            let mut host = if voice_host {
                Node::listen_voice(Route::local(), identity(), None, true)?
            } else {
                Node::listen(Route::local(), identity())?
            };
            let pass = invite(&mut host).await?;
            let mut other = if voice_host {
                Node::join(Route::local(), identity(), &pass)?
            } else {
                Node::join_voice(Route::local(), identity(), &pass, None)?
            };
            let fault = until(|| Ok(other.poll().err())).await?;
            assert!(fault.cause.contains("voice") && !fault.fix.is_empty());
            assert!(host.poll()?.is_none());
            other.shutdown();
            host.shutdown();
        }
        Ok(())
    }

    #[tokio::test]
    async fn host_and_two_guests_need_a_binding_a_current_ack_and_an_explicit_grant() -> Result {
        let mut host = Node::listen_voice(Route::local(), identity(), None, true)?;
        let switch = host.switch().unwrap();
        let local = switch.voice();
        let seed = super::super::invite::random()?;
        let mut a = Guest::connect(&mut host, Some(seed)).await?;
        let mut b = Guest::connect(&mut host, None).await?;
        let talk = a.client.voice();
        let listen = b.client.voice();
        assert!(!talk.send(&packet(1, 0)));
        assert!(!a.server.voice().send(&packet(1, 0)));
        assert!(a.server.confirm_voice(1, 255, 0).is_err());
        a.client.raw_datagram(packet(2, 0))?;
        counts(&mut a.server, |s| s.voice_dropped == 1).await?;
        assert!(switch.bind(&a.client, 2).is_err());
        assert!(Switch::default().bind(&a.server, 2).is_err());
        assert_eq!(a.ready(&switch, 2).await?, 1);
        assert!(switch.bind(&a.server, 3).is_err());
        assert_eq!(b.ready(&switch, 257).await?, 2);
        let roster = switch.roster();
        assert_eq!(roster.slot(HOST), Some(0));
        assert!(roster.matches(&[HOST, 2, 257]));
        assert!(roster.keys[0] == a.client.remote_key());
        assert!(roster.keys[1] == a.server.remote_key());
        assert!(roster.keys[2] == b.server.remote_key());
        assert!(a.client.set_voice(&roster, 257, 255).is_err());
        assert!(a.server.confirm_voice(roster.revision + 1, 255, 0).is_err());
        assert!(!a.server.confirm_voice(roster.revision - 1, 255, 0)?);
        b.acknowledge(&roster, 257, 255, 0).await?;
        switch.allow(2, 2);
        a.client.raw_datagram(packet(2, 0))?;
        counts(&mut a.server, |s| s.voice_dropped == 2).await?;
        switch.allow(2, 0);
        a.acknowledge(&roster, 2, 255, 0).await?;
        // Even an all-ones preference grants nothing without host policy.
        assert!(talk.send(&packet(2, 1)));
        counts(&mut b.server, |s| s.voice_filtered == 1).await?;
        assert_eq!(b.server.poll()?.voice_sent, 0);
        assert!(local.next().is_none() && listen.next().is_none());
        switch.allow(8, 255);
        switch.allow(0, 0b110);
        switch.allow(1, 0b101);
        switch.allow(2, 0b011);
        // No game poll drives this path. Both recipients get the authenticated slot.
        assert!(talk.send(&packet(2, 2)));
        assert_eq!(delivered(&b.client, 1, &listen).await?, packet(1, 2));
        assert_eq!(delivered(&a.server, 1, &local).await?, packet(1, 2));
        assert!(local.send(&packet(7, 3)));
        assert_eq!(delivered(&a.client, 1, &talk).await?, packet(0, 3));
        assert_eq!(delivered(&b.client, 2, &listen).await?, packet(0, 3));
        assert!(listen.send(&packet(0, 4)));
        assert_eq!(delivered(&a.client, 2, &talk).await?, packet(2, 4));
        assert_eq!(delivered(&b.server, 1, &local).await?, packet(2, 4));
        assert!(local.next().is_none() && talk.next().is_none() && listen.next().is_none());
        assert!((0.0..=1.0).contains(&local.loss()) && (0.0..=1.0).contains(&listen.loss()));

        // Same-revision mutes flush both the host and the listening guest immediately.
        assert!(talk.send(&packet(1, 5)));
        enqueued(&b.client, 3).await?;
        assert_eq!((local.queued(1), listen.queued(1)), (1, 1));
        switch.allow(0, 0b100);
        b.client.set_voice(&roster, 257, 1)?;
        b.server.confirm_voice(roster.revision, 1, 0)?;
        assert_eq!((local.queued(1), listen.queued(1)), (0, 0));
        assert!(talk.send(&packet(1, 6)));
        counts(&mut b.server, |s| s.voice_filtered == 2).await?;
        assert_eq!(b.server.poll()?.voice_sent, 3);
        b.server.confirm_voice(roster.revision, 255, 0b010)?;
        assert!(listen.send(&packet(2, 7)));
        assert_eq!(delivered(&b.server, 2, &local).await?, packet(2, 7));
        counts(&mut a.server, |s| s.voice_filtered == 1).await?;
        assert!(talk.next().is_none());
        assert!(listen.send(&packet(2, 8)));
        counts(&mut a.server, |s| s.voice_filtered == 2).await?;
        assert_eq!(local.queued(2), 1);
        b.server.confirm_voice(roster.revision, 255, 0b011)?;
        assert_eq!(local.queued(2), 0);

        // Retiring the old pipe invalidates both directions, even with handles outstanding.
        let retired = a.server.voice.as_ref().unwrap().clone();
        a.leave();
        assert!(!talk.send(&packet(1, 8)));
        let mut c = Guest::connect(&mut host, Some(seed)).await?;
        assert_eq!(c.ready(&switch, 258).await?, 1);
        let next = switch.roster();
        assert!(next.keys[1] == roster.keys[1]);
        assert_eq!(next.reused, 2);
        assert!(!b.server.confirm_voice(roster.revision, 255, 0)?);
        c.acknowledge(&next, 258, 255, 0).await?;
        let replacement = c.client.voice();
        assert!(replacement.send(&packet(0, 9)));
        counts(&mut b.server, |s| s.voice_filtered == 3).await?;
        b.acknowledge(&next, 257, 255, 0).await?;
        assert!(replacement.send(&packet(0, 10)));
        counts(&mut b.server, |s| s.voice_filtered == 4).await?;
        // An old, valid six-byte packet reaches the guest after the new roster.
        b.server.raw_datagram(packet(1, 11))?;
        counts(&mut b.client, |s| s.voice_dropped == 1).await?;
        assert!(listen.next().is_none());
        switch.allow(0, 2);
        switch.allow(2, 2);
        // Neither the retired pipe nor an old occupant's relay can advance
        // the replacement's cutoff, even with a matching low byte and key.
        for end in [&local, &listen] {
            assert!(end.set_muted(1, 258, true).is_empty());
        }
        retired.receive(&packet(1, 99), &mut Rate::default());
        let mut old = packet(0x81, 99);
        old.splice(6..6, 2_u32.to_le_bytes());
        b.server.raw_datagram(old)?;
        counts(&mut b.client, |s| s.voice_dropped == 2).await?;
        for end in [&local, &listen] {
            assert!(end.set_muted(1, 258, false).is_empty());
        }
        assert_eq!(b.server.poll()?.voice_sent, 3);
        assert!(replacement.send(&packet(0, 12)));
        assert_eq!(delivered(&c.server, 1, &local).await?, packet(1, 12));
        assert_eq!(delivered(&b.client, 4, &listen).await?, packet(1, 12));
        assert_eq!(b.client.poll()?.voice_received, 6);
        assert_eq!(b.server.poll()?.voice_sent, 4);
        b.leave();
        c.leave();
        host.shutdown();
        Ok(())
    }

    async fn two_guests() -> Result<(Node, Switch, Guest, Guest)> {
        let mut host = Node::listen_voice(Route::local(), identity(), None, true)?;
        let switch = host.switch().unwrap();
        let mut a = Guest::connect(&mut host, None).await?;
        let mut b = Guest::connect(&mut host, None).await?;
        a.ready(&switch, 2).await?;
        b.ready(&switch, 3).await?;
        let roster = switch.roster();
        a.acknowledge(&roster, 2, 255, 0).await?;
        b.acknowledge(&roster, 3, 255, 0).await?;
        Ok((host, switch, a, b))
    }

    // Keep the endpoints and both pipe workers on one runtime so the test can
    // leave a real forwarded packet in QUIC while it applies a control change.
    async fn pipe_pair(
        host: &Endpoint,
        guest: &Endpoint,
        switch: &Switch,
        id: PeerId,
    ) -> std::result::Result<(Pipe, Pipe), Box<dyn std::error::Error + Send + Sync>> {
        let (outgoing, incoming) = soon(async {
            tokio::join!(guest.connect(host.addr(), PROTOCOL), async { host.accept().await.unwrap().await })
        })
        .await?;
        let (outgoing, incoming) = (outgoing?, incoming?);
        let (mut tx, rx) = outgoing.open_bi().await?;
        pipe::write(&mut tx, &[30]).await?;
        let (send, mut recv) = soon(incoming.accept_bi()).await??;
        assert_eq!(pipe::read(&mut recv, 1).await?, [30]);
        let client = Pipe::open(outgoing, tx, rx, false, Chat::Guest(*guest.id().as_bytes()));
        let server = Pipe::open(incoming, send, recv, true, Chat::Host(switch.clone()));
        switch.bind(&server, id)?;
        Ok((server, client))
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_delayed_relay_cannot_cross_a_confirmed_mute()
    -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let host = Route::local().builder()?.bind().await?;
        let a = Route::local().builder()?.bind().await?;
        let b = Route::local().builder()?.bind().await?;
        let switch = Switch::default();
        let (source, talk) = pipe_pair(&host, &a, &switch, 2).await?;
        let (mut server, mut client) = pipe_pair(&host, &b, &switch, 3).await?;
        let roster = switch.roster();
        source.confirm_voice(roster.revision, 0, 0)?;
        client.set_voice(&roster, 3, 2)?;
        server.confirm_voice(roster.revision, 2, 0)?;
        switch.allow(2, 2);
        assert!(client.apply_voice_grant(&server.voice_grant()?)?);
        let ear = client.voice();
        let channel = source.voice.as_ref().unwrap();
        let mut rate = Rate::default();
        channel.receive(&packet(1, 10), &mut rate);
        enqueued(&client, 1).await?;
        assert_eq!(ear.set_muted(1, 2, true), [packet(1, 10)]);

        // No await until regrant. 11 is accepted for relay before the host
        // learns of the mute, but the guest cannot have observed it yet.
        channel.receive(&packet(1, 11), &mut rate);
        assert_eq!(server.poll()?.voice_sent, 2);
        client.set_voice(&roster, 3, 0)?;
        server.confirm_voice(roster.revision, 0, 0)?;
        assert!(client.apply_voice_grant(&server.voice_grant()?)?);
        channel.receive(&packet(1, 12), &mut rate);
        assert_eq!(server.poll()?.voice_filtered, 1);
        assert_eq!(server.voice_grant()?.through, [None; 8]);
        client.set_voice(&roster, 3, 2)?;
        server.confirm_voice(roster.revision, 2, 0)?;
        let grant = server.voice_grant()?;
        assert_eq!(grant.through[1], Some(12));
        let mut wire = Vec::new();
        grant.write(&mut wire)?;
        let mut bytes = wire.as_slice();
        assert!(client.apply_voice_grant(&VoiceGrant::read(&mut bytes)?)?);
        assert!(bytes.is_empty());
        assert!(ear.set_muted(1, 2, false).is_empty());
        assert_eq!(client.poll()?.voice_received, 1);
        server.raw_datagram(packet(1, 11))?;
        counts(&mut client, |stats| stats.voice_dropped == 2).await?;
        assert!(ear.next().is_none());
        channel.receive(&packet(1, 13), &mut rate);
        assert_eq!(delivered(&client, 2, &ear).await?, packet(1, 13));
        drop((source, talk, server, client));
        a.close().await;
        b.close().await;
        host.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_pending_regrant_keeps_one_route_closed_and_preserves_other_speakers_gaps() -> Result {
        let (mut host, switch, a, mut b) = two_guests().await?;
        let roster = switch.roster();
        let (local, ear) = (switch.voice(), b.client.voice());
        switch.allow(0, 2);
        switch.allow(2, 3);
        let first = b.server.voice_grant()?;
        assert_eq!((first.listener, first.allowed), (3, 3));
        assert!(b.grant(first, 1, 1).await?);
        assert!(a.client.apply_voice_grant(&first).is_err());
        assert!(b.server.apply_voice_grant(&first).is_err());
        assert!(b.client.voice_grant().is_err());
        for (n, count) in [(40, 1), (42, 2)] {
            assert!(local.send(&packet(0, n)));
            assert_eq!(delivered(&b.client, count, &ear).await?, packet(0, n));
        }

        let ingress = a.server.voice.as_ref().unwrap();
        let mut rate = Rate::default();
        ingress.receive(&packet(1, 10), &mut rate);
        enqueued(&b.client, 3).await?;
        assert_eq!(ear.set_muted(1, 2, true), [packet(1, 10)]);
        assert_eq!(local.next(), Some(packet(1, 10)));
        b.acknowledge(&roster, 3, 1, 0).await?;
        let closed = b.server.voice_grant()?;
        assert_eq!(closed.allowed, 1);
        assert!(b.grant(closed, 2, 2).await?);
        ingress.during_edit(|| ingress.receive(&packet(1, 13), &mut rate));
        assert_eq!(b.server.voice_grant()?.through, [None; PLAYERS]);
        b.acknowledge(&roster, 3, 3, 0).await?;
        let reopened = b.server.voice_grant()?;
        assert_eq!(reopened.through[1], Some(13));
        assert_eq!(reopened.through[0], None);
        assert_eq!(a.server.voice_grant()?.through, [None; PLAYERS]);

        // A response to the previous preference change is on the same roster.
        // Neither that reply nor a failed install can open the waiting route.
        assert!(!b.grant(first, 1, 3).await?);
        let mut invalid = reopened;
        invalid.remaining_ms[1] = u32::MAX;
        assert!(b.client.apply_voice_grant(&invalid).is_err());
        invalid.remaining_ms[1] = 0;
        assert!(b.client.apply_voice_grant(&invalid).is_err());
        invalid = reopened;
        invalid.remaining_ms[2] = 1;
        assert!(b.client.apply_voice_grant(&invalid).is_err());
        invalid.through[2] = Some(400);
        assert!(b.client.apply_voice_grant(&invalid).is_err());
        assert!(ear.set_muted(1, 2, false).is_empty());
        b.server.raw_datagram(packet(1, 11))?;
        counts(&mut b.client, |s| s.voice_dropped == 1).await?;
        assert!(ear.set_muted(1, 2, true).is_empty());
        assert!(b.grant(reopened, 3, 3).await?);
        assert!(ear.set_muted(1, 2, false).is_empty());

        // 12 was never seen at either end. The host kept listening to this
        // speaker and the guest kept listening to the host throughout.
        ingress.receive(&packet(1, 12), &mut rate);
        assert_eq!(local.next(), Some(packet(1, 12)));
        assert_eq!(b.server.poll()?.voice_filtered, 1);
        b.server.raw_datagram(packet(1, 12))?;
        counts(&mut b.client, |s| s.voice_dropped == 2).await?;
        assert!(local.send(&packet(0, 41)));
        assert_eq!(delivered(&b.client, 4, &ear).await?, packet(0, 41));
        ingress.receive(&packet(1, 14), &mut rate);
        assert_eq!(delivered(&b.client, 5, &ear).await?, packet(1, 14));

        a.leave();
        let mut c = Guest::connect(&mut host, None).await?;
        assert_eq!(c.ready(&switch, 258).await?, 1);
        let next = switch.roster();
        b.acknowledge(&next, 3, 3, 0).await?;
        c.acknowledge(&next, 258, 0, 0).await?;
        switch.allow(2, 3);
        assert!(!b.client.apply_voice_grant(&reopened)?);
        let replacement = b.server.voice_grant()?;
        assert_eq!(replacement.through[1], None);
        assert!(b.grant(replacement, 4, 4).await?);
        assert!(c.client.voice().send(&packet(1, 1)));
        assert_eq!(delivered(&b.client, 6, &ear).await?, packet(1, 1));
        b.leave();
        c.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn regrant_skips_withheld_speech_only_for_the_revoked_listener() -> Result {
        let (host, switch, mut a, mut b) = two_guests().await?;
        let roster = switch.roster();
        let (local, ear, talk) = (switch.voice(), b.client.voice(), a.client.voice());
        switch.allow(0, 2);
        switch.allow(2, 2);
        assert!(talk.send(&packet(1, 10)));
        enqueued(&b.client, 1).await?;
        assert_eq!(ear.set_muted(1, 2, true), [packet(1, 10)]);
        assert_eq!(delivered(&a.server, 1, &local).await?, packet(1, 10));
        b.acknowledge(&roster, 3, 0, 0).await?;
        assert!(talk.send(&packet(1, 11)));
        counts(&mut b.server, |s| s.voice_filtered == 1).await?;
        assert_eq!(delivered(&a.server, 2, &local).await?, packet(1, 11));
        assert!(talk.send(&packet(1, 13)));
        counts(&mut b.server, |s| s.voice_filtered == 2).await?;
        assert_eq!(delivered(&a.server, 3, &local).await?, packet(1, 13));
        b.acknowledge(&roster, 3, 255, 0).await?;
        assert!(ear.set_muted(1, 2, false).is_empty());
        assert!(talk.send(&packet(1, 11)));
        counts(&mut a.server, |s| s.voice_dropped == 1).await?;
        // A previously unseen reorder is valid at the host. It exceeds the
        // guest's own cutoff of 10, but the revoked route was closed through 13.
        assert!(talk.send(&packet(1, 12)));
        counts(&mut b.server, |s| s.voice_filtered == 3).await?;
        assert_eq!(delivered(&a.server, 4, &local).await?, packet(1, 12));
        assert_eq!(b.server.poll()?.voice_sent, 1);
        assert!(talk.send(&packet(1, 14)));
        assert_eq!(delivered(&b.client, 2, &ear).await?, packet(1, 14));
        assert_eq!(b.client.poll()?.voice_received, 2);
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn held_game_locks_cannot_reopen_a_gap_inside_a_muted_interval() -> Result {
        let (host, switch, a, b) = two_guests().await?;
        switch.allow(0, 2);
        switch.allow(2, 1);
        let local = switch.voice();
        let ear = b.client.voice();
        for (pipe, end, relay) in [(&a.server, &local, false), (&b.client, &ear, true)] {
            let channel = pipe.voice.as_ref().unwrap();
            let mut rate = Rate::default();
            channel.receive(&packet(1, 10), &mut rate);
            assert_eq!(end.set_muted(1, 2, true), [packet(1, 10)]);
            channel.during_edit(|| {
                channel.receive(&packet(1, 13), &mut rate);
                let mut bad = packet(1, 400);
                bad[3] |= 0x10;
                channel.receive(&bad, &mut rate);
                if relay {
                    // A wrong generation must not reset the worker's window.
                    let mut wrong = packet(0x81, 400);
                    wrong.splice(6..6, 258_u32.to_le_bytes());
                    channel.receive(&wrong, &mut rate);
                }
            });
            assert!(end.set_muted(1, 2, false).is_empty());
            channel.receive(&packet(1, 12), &mut rate);
            channel.receive(&packet(1, 13), &mut rate);
            assert_eq!(end.queued(1), 0);
            channel.receive(&packet(1, 14), &mut rate);
            assert_eq!(end.next(), Some(packet(1, 14)));
            // The same contention with the gate open must not suppress a reorder.
            channel.during_edit(|| channel.receive(&packet(1, 16), &mut rate));
            channel.receive(&packet(1, 15), &mut rate);
            assert_eq!(end.next(), Some(packet(1, 15)));
        }

        // A playing host originates speech without an incoming network task.
        assert!(ear.set_muted(0, HOST, true).is_empty());
        b.server.confirm_voice(switch.roster().revision, 0, 0)?;
        a.server.voice.as_ref().unwrap().during_edit(|| {
            assert!(!local.send(&packet(0, 65535)));
            assert!(!local.send(&packet(0, 0)));
            assert!(!local.send(&packet(0, 65534)));
        });
        b.server.confirm_voice(switch.roster().revision, 255, 0)?;
        assert!(ear.set_muted(0, HOST, false).is_empty());
        assert!(!local.send(&packet(0, 0)));
        assert!(local.send(&packet(0, 1)));
        assert_eq!(delivered(&b.client, 4, &ear).await?, packet(0, 1));
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn an_unrelated_join_cannot_reopen_speech_withheld_before_reconfirmation() -> Result {
        let (mut host, switch, mut a, mut b) = two_guests().await?;
        let (local, ear, talk) = (switch.voice(), b.client.voice(), a.client.voice());
        switch.allow(0, 2);
        switch.allow(2, 3);
        assert!(talk.send(&packet(1, 10)));
        enqueued(&b.client, 1).await?;
        for end in [&local, &ear] {
            assert_eq!(end.set_muted(1, 2, true), [packet(1, 10)]);
        }
        assert!(ear.set_muted(0, HOST, true).is_empty());
        let mut c = Guest::connect(&mut host, None).await?;
        c.ready(&switch, 4).await?;
        assert!(talk.send(&packet(1, 11)));
        counts(&mut a.server, |s| s.voice_dropped == 1).await?;
        assert!(!local.send(&packet(0, 21)));
        let roster = switch.roster();
        a.acknowledge(&roster, 2, 255, 0).await?;
        b.acknowledge(&roster, 3, 255, 0).await?;
        for end in [&local, &ear] {
            assert!(end.set_muted(1, 2, false).is_empty());
        }
        assert!(ear.set_muted(0, HOST, false).is_empty());
        assert!(talk.send(&packet(1, 11)));
        counts(&mut a.server, |s| s.voice_dropped == 2).await?;
        assert!(!local.send(&packet(0, 21)));
        assert_eq!((local.queued(1), ear.queued(1), ear.queued(0)), (0, 0, 0));
        assert!(talk.send(&packet(1, 12)));
        assert_eq!(delivered(&b.client, 2, &ear).await?, packet(1, 12));
        assert_eq!(delivered(&a.server, 2, &local).await?, packet(1, 12));
        assert!(local.send(&packet(0, 22)));
        assert_eq!(delivered(&b.client, 3, &ear).await?, packet(0, 22));
        a.leave();
        b.leave();
        c.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn evicting_the_highest_number_does_not_lower_either_mute_cutoff() -> Result {
        let (host, switch, a, b) = two_guests().await?;
        switch.allow(0, 2);
        for (pipe, end) in [(&a.server, switch.voice()), (&b.client, b.client.voice())] {
            let channel = pipe.voice.as_ref().unwrap();
            let mut rate = Rate::default();
            channel.receive(&packet(1, 33), &mut rate);
            for n in 1..=32 {
                channel.receive(&packet(1, n), &mut rate);
            }
            let mut stats = RouteStats::default();
            channel.stats(&mut stats);
            assert_eq!(stats.voice_evicted, 1);
            let queued = end.set_muted(1, 2, true);
            assert!(queued.into_iter().eq((1..=32).map(|n| packet(1, n))));
            assert!(end.set_muted(1, 2, false).is_empty());
            // Even without the worker's duplicate history, the cutoff must stand.
            let mut fresh = Rate::default();
            channel.receive(&packet(1, 33), &mut fresh);
            assert!(end.next().is_none());
            channel.receive(&packet(1, 34), &mut fresh);
            assert_eq!(end.next(), Some(packet(1, 34)));
        }
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn local_mute_captures_the_last_arrival_and_cannot_reopen_a_blocked_route() -> Result {
        let (host, switch, mut a, mut b) = two_guests().await?;
        let roster = switch.roster();
        switch.allow(0, 2);
        switch.allow(1, 0b101);
        switch.allow(2, 2);
        let local = switch.voice();
        let talk = a.client.voice();
        let ear = b.client.voice();

        // Packet 10 arrives after the previous drain and before revocation.
        assert!(talk.send(&packet(1, 9)));
        enqueued(&b.client, 1).await?;
        for end in [&local, &ear] {
            assert_eq!(end.take_queued(1), [packet(1, 9)]);
        }
        assert!(talk.send(&packet(1, 10)));
        enqueued(&b.client, 2).await?;
        for end in [&local, &ear] {
            assert_eq!(end.set_muted(1, 2, true), [packet(1, 10)]);
        }
        // Packet 11 is already in flight while both local masks are closed.
        // Only its sequence can survive. The guest's wire ack is still pending.
        switch.allow(0, 0);
        b.client.set_voice(&roster, 3, 0)?;
        assert!(talk.send(&packet(1, 11)));
        counts(&mut b.client, |s| s.voice_dropped == 1).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        a.server.confirm_voice(roster.revision, 255, 0b101)?;
        a.server.confirm_voice(roster.revision, 255, 0)?;
        switch.allow(0, 2);
        b.client.set_voice(&roster, 3, 255)?;
        // A reordered arrival cannot move the cutoff back.
        assert!(talk.send(&packet(1, 10)));
        counts(&mut a.server, |s| s.voice_dropped == 1).await?;
        // Independently replay a copy already on the second leg.
        b.server.raw_datagram(packet(1, 10))?;
        counts(&mut b.client, |s| s.voice_dropped == 2).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        // Local mutes only affect reception.
        assert!(local.send(&packet(0, 21)));
        assert_eq!(delivered(&a.client, 1, &talk).await?, packet(0, 21));
        assert!(ear.send(&packet(2, 22)));
        assert_eq!(delivered(&a.client, 2, &talk).await?, packet(2, 22));

        // Unmuting cannot override the speaker's block in either direction.
        a.server.confirm_voice(roster.revision, 255, 0b101)?;
        for end in [&local, &ear] {
            assert!(end.set_muted(1, 2, false).is_empty());
        }
        assert!(!local.send(&packet(0, 23)));
        assert!(ear.send(&packet(2, 24)));
        counts(&mut a.server, |s| s.voice_filtered == 2).await?;
        assert_eq!(local.queued(2), 0);
        assert_eq!((talk.queued(0), talk.queued(2)), (0, 0));
        let filtered = b.server.poll()?.voice_filtered;
        assert!(talk.send(&packet(1, 13)));
        counts(&mut b.server, |s| s.voice_filtered == filtered + 1).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));

        // The host's game ceiling and the guest's listen mask still apply.
        a.server.confirm_voice(roster.revision, 255, 0)?;
        switch.allow(0, 0);
        b.client.set_voice(&roster, 3, 0)?;
        for end in [&local, &ear] {
            assert!(end.set_muted(1, 2, false).is_empty());
        }
        assert!(talk.send(&packet(1, 14)));
        counts(&mut b.client, |s| s.voice_dropped == 3).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        switch.allow(0, 2);
        b.client.set_voice(&roster, 3, 255)?;
        // Finish the listener flush, including a quick second mute/unmute.
        for end in [&local, &ear] {
            assert!(end.set_muted(1, 2, true).is_empty());
            assert!(end.set_muted(1, 2, false).is_empty());
            end.clear(1);
        }
        assert!(talk.send(&packet(1, 11)));
        counts(&mut a.server, |s| s.voice_dropped == 2).await?;
        b.server.raw_datagram(packet(1, 11))?;
        counts(&mut b.client, |s| s.voice_dropped == 4).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        assert!(talk.send(&packet(1, 15)));
        assert_eq!(delivered(&a.server, 3, &local).await?, packet(1, 15));
        assert_eq!(delivered(&b.client, 3, &ear).await?, packet(1, 15));
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn muted_ingress_wraps_and_ignores_invalid_headers_on_both_endpoints() -> Result {
        let (host, switch, mut a, mut b) = two_guests().await?;
        switch.allow(0, 2);
        switch.allow(2, 2);
        let local = switch.voice();
        let ear = b.client.voice();
        for end in [&local, &ear] {
            assert!(end.set_muted(1, 2, true).is_empty());
        }
        for (n, dropped) in [(65535, 1), (0, 2), (65534, 3)] {
            assert!(a.client.voice().send(&packet(1, n)));
            counts(&mut b.client, |s| s.voice_dropped == dropped).await?;
        }
        let mut bad = packet(1, 99);
        bad[3] |= 0x10;
        a.client.raw_datagram(bad.clone())?;
        counts(&mut a.server, |s| s.voice_dropped == 1).await?;
        b.server.raw_datagram(bad)?;
        counts(&mut b.client, |s| s.voice_dropped == 4).await?;
        for end in [&local, &ear] {
            assert_eq!(end.queued(1), 0);
            assert!(end.set_muted(1, 2, false).is_empty());
        }
        for (n, dropped) in [(65535, 5), (0, 6)] {
            assert!(a.client.voice().send(&packet(1, n)));
            counts(&mut a.server, |s| s.voice_dropped == dropped - 3).await?;
            b.server.raw_datagram(packet(1, n))?;
            counts(&mut b.client, |s| s.voice_dropped == dropped).await?;
            assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        }
        assert!(a.client.voice().send(&packet(1, 1)));
        assert_eq!(delivered(&a.server, 1, &local).await?, packet(1, 1));
        assert_eq!(delivered(&b.client, 1, &ear).await?, packet(1, 1));
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn detach_only_the_current_speaker_and_keep_the_other_queues_intact() -> Result {
        let (mut host, switch, a, mut b) = two_guests().await?;
        switch.allow(0, 0b110);
        switch.allow(2, 0b011);
        let local = switch.voice();
        let ear = b.client.voice();
        assert!(ear.send(&packet(0, 7)));
        enqueued(&b.server, 1).await?;
        assert_eq!(local.queued(2), 1);
        assert!(local.send(&packet(2, 8)));
        enqueued(&b.client, 1).await?;
        // Packet numbers may arrive out of order.
        for (n, total) in [(9, 2), (1, 3)] {
            assert!(a.client.voice().send(&packet(7, n)));
            enqueued(&b.client, total).await?;
        }
        for (end, other) in [(&local, 2), (&ear, 0)] {
            assert!(end.take_queued(255).is_empty());
            assert!(end.take_queued(7).is_empty());
            let packets = end.take_queued(1);
            assert!(end.take_queued(1).is_empty());
            assert_eq!(packets, [packet(1, 9), packet(1, 1)]);
            assert_eq!(end.queued(other), 1);
            end.clear(other as u8);
            assert!(end.take_queued(other as u8).is_empty());
        }

        // Both endpoints have a pending packet as the slot changes occupants.
        assert!(a.client.voice().send(&packet(1, 3)));
        enqueued(&b.client, 4).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (1, 1));
        a.leave();
        let mut c = Guest::connect(&mut host, None).await?;
        assert_eq!(c.ready(&switch, 258).await?, 1);
        let next = switch.roster();
        b.acknowledge(&next, 3, 255, 0).await?;
        c.acknowledge(&next, 258, 255, 0).await?;
        switch.allow(0, 2);
        switch.allow(2, 2);
        assert!(c.client.voice().send(&packet(0, 4)));
        enqueued(&b.client, 5).await?;
        for end in [&local, &ear] {
            // A late command for player 2 cannot drain or mute player 258.
            assert!(end.set_muted(1, 2, true).is_empty());
            assert_eq!(end.set_muted(1, 258, true), [packet(1, 4)]);
            assert!(end.set_muted(1, 2, false).is_empty());
        }
        assert!(c.client.voice().send(&packet(1, 5)));
        counts(&mut b.client, |s| s.voice_dropped == 1).await?;
        assert_eq!((local.queued(1), ear.queued(1)), (0, 0));
        b.leave();
        c.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn a_closed_source_cannot_relay_backlogged_frames_before_the_game_drops_its_pipe() -> Result {
        let (host, switch, a, mut b) = two_guests().await?;
        switch.allow(0, 2);
        switch.allow(2, 2);
        assert!(a.client.voice().send(&packet(1, 1)));
        enqueued(&b.client, 1).await?;
        assert_eq!((switch.voice().queued(1), b.client.voice().queued(1)), (1, 1));
        drop(a.client);
        until(|| Ok(a.server.closed().then_some(()))).await?;
        assert_eq!(switch.roster().slot(2), Some(1));
        assert!(switch.voice().take_queued(1).is_empty());
        // The network worker may finish a buffered read before observing closure.
        let source = a.server.voice.as_ref().unwrap();
        source.receive(&packet(1, 2), &mut Rate::default());
        let mut stats = RouteStats::default();
        source.stats(&mut stats);
        assert_eq!((stats.voice_received, stats.voice_dropped), (2, 1));
        assert_eq!(switch.voice().queued(1), 0);
        assert_eq!(b.server.poll()?.voice_sent, 1);
        drop(a.server);
        a.node.shutdown();
        drop(b.server);
        until(|| Ok(b.client.closed().then_some(()))).await?;
        assert!(b.client.voice().take_queued(1).is_empty());
        assert_eq!(b.client.voice().queued(1), 0);
        drop(b.client);
        b.node.shutdown();
        host.shutdown();
        Ok(())
    }

    #[tokio::test(flavor = "current_thread")]
    async fn speech_preserves_an_earlier_snapshot_and_the_next_full_game_batch()
    -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let plain = Chat::Off.send_capacity();
        let capacity = Chat::Guest([1; 32]).send_capacity();
        assert_eq!(plain, 16_000);
        assert_eq!(capacity, Chat::Host(Switch::default()).send_capacity());
        assert!(capacity > plain);
        for size in [plain, capacity] {
            fill_send_buffer(size).await?;
        }
        Ok(())
    }

    async fn fill_send_buffer(capacity: usize) -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Use one runtime for both endpoints. Between awaits the QUIC driver
        // cannot drain the queue, so we can check its exact contents by byte count.
        let buffer = iroh::endpoint::QuicTransportConfig::builder().datagram_send_buffer_size(capacity).build();
        let host = Route::local().builder()?.bind().await?;
        let guest = Route::local().builder()?.transport_config(buffer).bind().await?;
        let (outgoing, incoming) = soon(async {
            tokio::join!(guest.connect(host.addr(), PROTOCOL), async { host.accept().await.unwrap().await })
        })
        .await?;
        let conn = outgoing?;
        let receiver = incoming?;
        let (tx, rx) = conn.open_bi().await?;
        let guest_key = *guest.id().as_bytes();
        let mut pipe = Pipe::open(conn.clone(), tx, rx, false, Chat::Guest(guest_key));
        let mut roster = VoiceRoster { revision: 1, ..VoiceRoster::default() };
        roster.peers[..2].copy_from_slice(&[HOST, 2]);
        roster.keys[..2].copy_from_slice(&[*host.id().as_bytes(), guest_key]);
        pipe.set_voice(&roster, 2, 1)?;
        let speech = pipe.voice();
        let input = History::new(2).packet(Tick(7), 14_u8)?;
        let snapshot = encode(SNAPSHOT, Tick(8), &[7_u8; DATAGRAM - 10])?;
        let frame = packet(1, 1);
        let empty = conn.datagram_send_buffer_space();
        let descriptor = capacity - empty;

        // Force enough game evictions that stale descriptors alone would fill
        // the buffer, then let QUIC send the surviving snapshots.
        let burst = capacity / descriptor + 64;
        for _ in 0..burst {
            pipe.datagram(snapshot.clone())?;
        }
        let survivors = (empty - conn.datagram_send_buffer_space()) / snapshot.len();
        assert!(survivors > 0 && (burst - survivors) * descriptor > capacity);
        assert_eq!(conn.stats().frame_tx.datagram, 0);
        assert!(!speech.send(&frame));
        soon(async {
            for _ in 0..survivors {
                assert_eq!(receiver.read_datagram().await.unwrap().as_ref(), snapshot);
            }
        })
        .await?;
        assert_eq!(conn.datagram_send_buffer_space(), empty);
        assert_eq!(conn.stats().frame_tx.datagram, survivors as u64);

        // The game writer alone sees the empty queue. Speech must recover,
        // but never at the expense of the earlier packet or the next burst.
        let earlier = encode(SNAPSHOT, Tick(7), &[6_u8; DATAGRAM - 10])?;
        let mut full = frame.clone();
        full.resize(256, 1);
        for (first, voice) in [(input, frame), (earlier, full)] {
            let sent = conn.stats().frame_tx.datagram;
            pipe.datagram(first.clone())?;
            let accepted = (0..512).filter(|_| speech.send(&voice)).count();
            let reserved = if capacity == 16_000 { 11 * (DATAGRAM + descriptor) } else { 16_000 };
            let expected = (capacity - first.len() - descriptor - reserved) / (voice.len() + descriptor);
            assert_eq!(accepted, expected);
            assert!(accepted > 0 && accepted < 512);
            let count = reserved / (DATAGRAM + descriptor);
            assert!(count >= 11);
            for _ in 0..count {
                pipe.datagram(snapshot.clone())?;
            }
            // In a negotiated room spend the last byte of the original game budget.
            let remainder = reserved % (DATAGRAM + descriptor);
            let tail = &snapshot[..remainder.saturating_sub(descriptor)];
            if !tail.is_empty() {
                pipe.datagram(tail.to_vec())?;
            }
            assert_eq!(conn.stats().frame_tx.datagram, sent);
            let queued = empty - conn.datagram_send_buffer_space();
            assert_eq!(queued, first.len() + accepted * voice.len() + count * DATAGRAM + tail.len());
            assert_eq!(pipe.waiting(), queued);

            // Resume the driver and check what really crossed the connection.
            let (mut starts, mut snapshots, mut tails) = (0, 0, 0);
            soon(async {
                for _ in 0..1 + accepted + count + usize::from(!tail.is_empty()) {
                    let packet = receiver.read_datagram().await.unwrap();
                    if packet.as_ref() == first {
                        starts += 1;
                    } else if packet.as_ref() == snapshot {
                        snapshots += 1;
                    } else if packet.as_ref() == tail {
                        tails += 1;
                    } else {
                        assert_eq!(packet.as_ref(), voice);
                    }
                }
            })
            .await?;
            assert_eq!((starts, snapshots, tails), (1, count, usize::from(!tail.is_empty())));
        }
        drop(pipe);
        guest.close().await;
        host.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn a_small_quic_send_buffer_refuses_speech_and_still_accepts_a_full_game_datagram() -> Result {
        let mut host = Node::listen_voice(Route::local(), identity(), None, true)?;
        let switch = host.switch().unwrap();
        let invitation = invite(&mut host).await?;
        let secret = iroh::SecretKey::from_bytes(&super::super::invite::random()?);
        let chat = Chat::Guest(*secret.public().as_bytes());
        let buffer = iroh::endpoint::QuicTransportConfig::builder().datagram_send_buffer_size(4 * DATAGRAM).build();
        let mut node = Node::open(Route::local(), identity(), Some(&invitation), chat, |builder| {
            builder.secret_key(secret).transport_config(buffer)
        })?;
        let server = until(|| host.poll()).await?;
        let client = until(|| node.poll()).await?;
        let mut guest = Guest { node, server, client };
        guest.ready(&switch, 2).await?;
        guest.acknowledge(&switch.roster(), 2, 1, 0).await?;
        switch.allow(0, 2);
        assert!(!guest.client.voice().send(&packet(1, 1)));
        assert_eq!(guest.client.poll()?.voice_dropped, 1);
        assert_eq!(guest.client.poll()?.voice_sent, 0);
        guest.client.datagram(vec![1; DATAGRAM])?;
        assert_eq!(until(|| Ok(guest.server.read_datagram())).await?, vec![1; DATAGRAM]);
        assert_eq!(guest.server.poll()?.voice_received, 0);
        guest.leave();
        host.shutdown();
        Ok(())
    }

    #[tokio::test]
    async fn a_flood_uses_only_voice_queues_while_a_dedicated_host_forwards() -> Result {
        let mut host = Node::listen_voice(Route::local(), identity(), None, false)?;
        let switch = host.switch().unwrap();
        let mut a = Guest::connect(&mut host, None).await?;
        let mut b = Guest::connect(&mut host, None).await?;
        a.ready(&switch, 2).await?;
        b.ready(&switch, 3).await?;
        let roster = switch.roster();
        assert!(roster.matches(&[2, 3]));
        a.acknowledge(&roster, 2, 255, 0).await?;
        b.acknowledge(&roster, 3, 255, 0).await?;
        switch.allow(0, 255);
        switch.allow(2, 255);
        assert!(!switch.voice().send(&packet(0, 0)));
        let talk = a.client.voice();
        let ear = b.client.voice();
        let input = History::new(2).packet(Tick(7), 14_u8)?;
        let snapshot = encode(SNAPSHOT, Tick(7), &[7_u8; DATAGRAM - 10])?;
        let update = encode(SNAPSHOT, Tick(8), &1_u8)?;
        for flood in [false, true] {
            let before = (a.server.poll()?.received, b.client.poll()?.received);
            // 20 game packets + 48 voice packets would overflow a shared queue.
            for _ in 0..20 {
                a.client.datagram(input.clone())?;
            }
            b.server.datagram(snapshot.clone())?;
            for _ in 0..19 {
                b.server.datagram(update.clone())?;
            }
            a.client.control(vec![5; FRAME])?;
            b.server.baseline(vec![6; FRAME])?;
            if flood {
                // The game has not drained any of its queues. Hold the send gate
                // once to exercise contention without relying on a congested path.
                {
                    let _gate = a.client.voice.as_ref().unwrap().game_send();
                    assert!(!talk.send(&packet(1, 0)));
                }
                for n in 0..48 {
                    assert!(talk.send(&packet(1, n)));
                }
                counts(&mut b.client, |s| s.voice_evicted >= 16).await?;
            }
            let mut full_views = 0;
            for _ in 0..20 {
                assert_eq!(until(|| Ok(a.server.read_datagram())).await?, input);
                let view = until(|| Ok(b.client.read_datagram())).await?;
                assert!(view == update || view == snapshot);
                full_views += usize::from(view == snapshot);
            }
            assert_eq!(full_views, 1);
            assert_eq!(until(|| Ok(a.server.read_control())).await?, vec![5; FRAME]);
            assert_eq!(until(|| Ok(b.client.read_baseline())).await?, vec![6; FRAME]);
            assert!(a.server.read_datagram().is_none() && b.client.read_datagram().is_none());
            assert_eq!(a.server.poll()?.dropped, 0);
            assert_eq!(b.client.poll()?.dropped, 0);
            assert_eq!(a.server.poll()?.received - before.0, (20 * input.len() + FRAME) as u64);
            assert_eq!(b.client.poll()?.received - before.1, (snapshot.len() + 19 * update.len() + FRAME) as u64);
        }
        assert_eq!(a.client.poll()?.voice_dropped, 1);
        assert_eq!(a.server.poll()?.voice_received, 48);
        assert_eq!(b.server.poll()?.voice_sent, 48);
        assert_eq!(b.client.poll()?.voice_dropped, 16);
        assert!(switch.voice().next().is_none());
        assert_eq!(ear.take_queued(1).len(), 32);
        assert!(ear.next().is_none());

        // Even a peer bypassing the local encoder cannot place bad frames in
        // either inbox or overwrite its own authenticated slot.
        let mut oversized = packet(1, 0);
        oversized.resize(257, 1);
        for bad in [
            vec![1, VOICE],
            vec![2, VOICE, 1, 0, 0, 0, 1],
            vec![1, VOICE, 1, 16, 0, 0, 1],
            vec![1, VOICE, 1, 128, 0, 0],
            oversized,
        ] {
            assert!(!talk.send(&bad));
            a.client.raw_datagram(bad)?;
        }
        assert!(!talk.send(&packet(8, 0)));
        counts(&mut a.server, |s| s.voice_dropped == 5).await?;
        assert_eq!(b.server.poll()?.voice_sent, 48);
        assert!(ear.next().is_none());
        a.client.raw_datagram(packet(255, 88))?;
        assert_eq!(delivered(&b.client, 49, &ear).await?, packet(1, 88));
        a.leave();
        b.leave();
        host.shutdown();
        Ok(())
    }
}
