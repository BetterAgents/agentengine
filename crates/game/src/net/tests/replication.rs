use super::super::room::{Authority, Client};
use super::*;
use crate::session::Session;

#[derive(Clone, Default, Reflect, Component)]
struct Token;
#[derive(Clone, Reflect, Component)]
struct Other(Option<Entity>);
#[derive(Clone, Reflect, Component)]
struct Mask(PeerId);
message! { #[derive(Clone,Reflect,Component)] struct ValueAtSpawn { n:u32 } }
message! { #[derive(Clone,Reflect,Component)] struct Count { n:u32 } }
message! { #[derive(Clone,Reflect,Component)] struct Private { code:u64 } }
message! { struct Use { target:NetId } }
message! { struct FlashOnce { n:u32 } }
const SECRET: u64 = 0x1234_5678_aabb_ccdd;

#[derive(Clone, Reflect)]
struct Board {
    world: World,
    flashes: Vec<u32>,
    leaves: Vec<PeerId>,
}

#[derive(Clone, Reflect)]
enum Action {
    Join(PeerId),
    Leave(PeerId),
    Keys(PeerId, u8),
    Add(Entity),
}

impl Board {
    fn token(&self, peer: PeerId) -> Option<Entity> {
        self.world.all::<Owner>().find_map(|(e, owner)| (owner.0 == peer).then_some(e))
    }
    fn add(&mut self, step: &mut Step<Action>, peer: PeerId) -> Entity {
        let root = step.spawn(&mut self.world, "token", "", ()).unwrap();
        self.world
            .with(root, Token)
            .with(root, Owner(peer))
            .with(root, Count { n: 0 })
            .with(root, ValueAtSpawn { n: 0 })
            .with(root, Private { code: SECRET + u64::from(peer) });
        root
    }
}

impl Game for Board {
    const NAME: &str = "board";
    type Command = Action;
    fn new(start: &mut Start) -> Result<Self> {
        Ok(Self { world: start.world(), flashes: vec![], leaves: vec![] })
    }
    fn types(types: &mut Types) {
        types
            .add::<Token>()
            .add::<Other>()
            .add::<Mask>()
            .add::<Owner>()
            .add::<Count>()
            .add::<ValueAtSpawn>()
            .add::<Private>();
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Action>) {
        for command in step.commands {
            match *command {
                Action::Join(id) => {
                    let e = self.add(step, id);
                    if id == 2 {
                        let host = self.token(HOST).unwrap();
                        self.world.insert(host, Other(Some(e)));
                        self.world.insert(e, Other(Some(host)));
                    }
                }
                Action::Leave(id) => {
                    self.leaves.push(id);
                    if let Some(e) = self.token(id) {
                        self.world.despawn(e);
                    }
                }
                Action::Keys(peer, key) => {
                    let Some(e) = self.token(peer) else { continue };
                    match key {
                        1 => {
                            self.world.insert(e, Mask(2));
                        }
                        2 => {
                            self.world.remove::<Mask>(e);
                        }
                        3 => {
                            self.world.despawn(e);
                            self.add(step, peer);
                        }
                        4 => {
                            self.world.insert(e, Owner(3));
                        }
                        5 => {
                            self.world.get_mut::<Transform>(e).unwrap().position.x += 1.;
                        }
                        _ => {}
                    }
                }
                Action::Add(e) => {
                    let Some(count) = self.world.get_mut::<Count>(e) else { continue };
                    count.n += 1;
                    self.world.insert(e, ValueAtSpawn { n: 42 });
                    step.event(Audience::Seeing(e), FlashOnce { n: step.tick.0 as u32 });
                }
            }
        }
    }
}

impl Multiplayer for Board {
    type Input = u8;
    type View = ();
    fn network(plan: &mut Plan<Self>) {
        plan.prefab::<Token>("token")
            .visible(|w, e, p| w.get::<Mask>(e).is_none_or(|m| m.0 != p))
            .on_spawn::<ValueAtSpawn>()
            .on_change::<Count>()
            .owner_only::<Private>()
            .reference::<Other>(|r| r.0, Other)
            .sample::<Transform>();
        plan.request::<Use>(|_, sender, r| Ok(Action::Add(sender.owned(r.target)?)));
        plan.event::<FlashOnce>(|b, f| b.flashes.push(f.n));
    }
    fn input(&self, _: PeerId, c: &Controls) -> u8 {
        ["h", "s", "r", "t", "right"].iter().position(|key| c.held(key)).map_or(0, |i| 1 + i as u8)
    }
    fn joined(id: PeerId) -> Option<Action> {
        Some(Action::Join(id))
    }
    fn left(id: PeerId) -> Option<Action> {
        Some(Action::Leave(id))
    }
    fn command(peer: PeerId, key: u8) -> Action {
        Action::Keys(peer, key)
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        let mut b = Self::new(start)?;
        b.world.spawn("only here");
        Ok(b)
    }
    fn view_for(&self, _: PeerId) {}
    fn apply(&mut self, _: PeerId, _: ()) -> Result {
        Ok(())
    }
}

fn game() -> Result<(tempfile::TempDir, Play<Board>)> {
    let folder = tempfile::tempdir()?;
    let prefabs = folder.path().join("assets/prefabs");
    std::fs::create_dir_all(&prefabs)?;
    std::fs::write(prefabs.join("token.toml"), "transform = {}\ntransform2.position = [2, 3]\n")?;
    let game = Play::<Board>::in_folder(folder.path(), 8, None)?;
    Ok((folder, game))
}

#[cfg(feature = "p2p")]
#[test]
fn private_components_and_requests_use_the_same_live_protocol() -> Result {
    let (folder, _) = game()?;
    let mut host = Room::<Board>::host_in(folder.path(), 8, None, Route::local(), true)?;
    let mut guest = super::live::pair(&mut host, folder.path())?;
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        Ok(guest.game().token(2))
    })?;
    let first = guest.game().token(1).unwrap();
    let second = guest.game().token(2).unwrap();
    assert!(guest.game().world.get::<Private>(first).is_none());
    assert!(guest.connection.is_mine(&guest.game().world, second));
    assert_eq!(guest.game().world.get::<Private>(second).unwrap().code, SECRET + 2);
    let target = guest.connection.id(second).unwrap();
    let other = guest.connection.id(first).unwrap();
    assert_eq!(host.connection.entity(target), host.game().token(2));
    let yes = guest.connection.request(Use { target })?;
    let no = guest.connection.request(Use { target: other })?;
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        // The refusal can come in a later packet than what the other request has done.
        let answered = [yes, no].iter().all(|id| guest.connection.receipt(*id) != Some(Receipt::Pending));
        Ok((answered && !guest.game().flashes.is_empty()).then_some(()))
    })?;
    assert_eq!(guest.connection.receipt(yes), Some(Receipt::Admitted));
    assert_eq!(guest.connection.receipt(no), Some(Receipt::Refused));
    assert_eq!(guest.game().flashes.len(), 1);
    assert_eq!(guest.game().world.get::<Count>(second).unwrap().n, 1);
    guest.close();
    super::live::wait(|| {
        host.step()?;
        Ok(host.game().token(2).is_none().then_some(()))
    })?;
    assert_eq!(host.game().leaves, [2]);
    Ok(())
}

#[test]
fn join_gets_current_fields_and_local_handles_but_no_old_events() -> Result {
    let (_folder, host) = game()?;
    let mut room = NetPlay::from_play(host, 2, Network::default())?;
    room.step(1)?;
    let host = room.peer(1)?.game();
    let first = host.token(1).unwrap();
    let a = room.id(first).unwrap();
    let b = room.id(host.token(2).unwrap()).unwrap();
    let local_a = room.entity(2, a).unwrap();
    let local_b = room.entity(2, b).unwrap();
    let guest = &room.peer(2)?.game().world;
    assert_ne!(first, local_a);
    assert_eq!(guest.get::<Other>(local_a).unwrap().0, Some(local_b));
    assert_eq!(guest.get::<Other>(local_b).unwrap().0, Some(local_a));
    assert_eq!(guest.get::<Transform2>(local_a).unwrap().position, vec2(2., 3.));
    assert!(guest.get::<Private>(local_a).is_none());
    assert_eq!(guest.get::<Private>(local_b).unwrap().code, SECRET + 2);
    let yes = room.request(2, Use { target: b })?;
    let no = room.request(2, Use { target: a })?;
    assert_eq!(room.receipt(2, yes), Some(Receipt::Pending));
    room.step(1)?;
    assert_eq!(room.receipt(2, yes), Some(Receipt::Admitted));
    assert_eq!(room.receipt(2, no), Some(Receipt::Refused));
    let guest = room.peer(2)?.game();
    assert_eq!(guest.flashes, [2]);
    assert_eq!(guest.world.get::<Count>(local_b).unwrap().n, 1);
    assert_eq!(guest.world.get::<ValueAtSpawn>(local_b).unwrap().n, 0);
    let late = room.join(Network::default())?;
    let local = room.entity(late, b).unwrap();
    let third = room.peer(late)?.game();
    assert!(third.flashes.is_empty());
    assert_eq!(third.world.get::<Count>(local).unwrap().n, 1);
    assert_eq!(third.world.get::<ValueAtSpawn>(local).unwrap().n, 42);
    assert!(third.world.get::<Private>(local).is_none());
    assert!(room.describe().contains("owner only"));
    room.step(1)?.check()
}

/// What code makes of a rotation is not always one. The guests get the nearest, also those who come later.
#[test]
fn a_rotation_of_another_length_throws_nobody_out() -> Result {
    let (_folder, play) = game()?;
    let mut room = NetPlay::from_play(play, 3, Network::rtt(60))?;
    room.step(12)?;
    let one = room.peer(HOST)?.game().token(HOST).unwrap();
    let half = 0.5_f32.sqrt();
    let cases =
        [([0., 3., 0., 3.], [0., half, 0., half]), ([0.; 4], [0., 0., 0., 1.]), ([0., 0., 1e30, 0.], [0., 0., 1., 0.])];
    for (turn, wanted) in cases {
        let world = &mut room.player(HOST)?.game_mut().world;
        world.get_mut::<Transform>(one).unwrap().rotation = Quat::from(turn);
        room.step(12)?.join(Network::rtt(60))?;
        room.step(12)?;
        for guest in room.peers().filter(|&peer| peer != HOST) {
            let own = room.entity(guest, room.id(one).unwrap()).unwrap();
            let shown = room.peer(guest)?.game().world.get::<Transform>(own).unwrap().rotation;
            assert!(shown.is_equal_approx(Quat::from(wanted)), "player {guest} has {shown:?} for {turn:?}");
        }
    }
    room.check()
}

#[test]
fn hide_show_reuse_and_rejoin_discard_stale_movement_and_pending_actions() -> Result {
    let (_folder, host) = game()?;
    let mut room = NetPlay::from_play(host, 2, Network::default())?;
    room.step(1)?;
    let a = room.id(room.peer(1)?.game().token(1).unwrap()).unwrap();
    let b = room.id(room.peer(1)?.game().token(2).unwrap()).unwrap();
    let old = room.entity(2, a).unwrap();
    let other = room.entity(2, b).unwrap();
    let noisy = Conditions { delay_ms: 100, jitter_ms: 30, duplicate: 1., loss: 0.05 };
    let clean = Conditions::default();
    room.link(2, clean, noisy)?.hold(1, "right")?.step(4)?.release(1, "right")?;
    room.link(2, clean, clean)?.press(1, "h")?.step(1)?;
    assert!(room.entity(2, a).is_none());
    let guest = &room.peer(2)?.game().world;
    assert!(!guest.contains(old));
    assert_eq!(guest.get::<Other>(other).unwrap().0, None);
    let mine = room.request(1, Use { target: a })?;
    room.step(1)?;
    assert_eq!(room.receipt(1, mine), Some(Receipt::Admitted));
    assert!(room.peer(2)?.game().flashes.is_empty());
    room.press(1, "s")?.step(1)?;
    let again = room.entity(2, a).unwrap();
    assert_ne!(again, old);
    assert_eq!(again.index(), old.index());
    assert_eq!(room.peer(2)?.game().world.get::<Other>(other).unwrap().0, Some(again));
    room.press(1, "r")?.step(10)?;
    let next = room.id(room.peer(1)?.game().token(1).unwrap()).unwrap();
    assert_ne!(next, a);
    assert!(room.entity(2, a).is_none());
    let replacement = room.entity(2, next).unwrap();
    assert_eq!(replacement.index(), old.index());
    assert_eq!(room.peer(2)?.game().world.get::<Transform>(replacement).unwrap().position, Vec3::ZERO);
    assert!(room.stats(2)?.obsolete_snapshots > 0);
    room.request(2, Use { target: b })?;
    room.leave(2)?.step(1)?;
    assert!(room.peer(1)?.game().token(2).is_none());
    assert_eq!(room.peer(1)?.game().leaves, [2]);
    let never = room.join(Network::default())?;
    room.leave(never)?.step(1)?;
    let fresh = room.join(Network::default())?;
    assert_eq!(fresh, 4);
    room.step(2)?;
    assert_eq!(room.peers().collect::<Vec<_>>(), [1, 4]);
    assert_eq!(room.peer(1)?.game().leaves, [2]);
    assert!(room.entity(fresh, b).is_none());
    room.check()
}

#[test]
fn a_reliable_command_survives_loss_once_and_an_old_grant_is_refused() -> Result {
    let (_folder, host) = game()?;
    let mut room = NetPlay::from_play(host, 2, Network::default())?;
    room.step(1)?;
    let b = room.id(room.peer(1)?.game().token(2).unwrap()).unwrap();
    let lost = Conditions { loss: 1., ..Default::default() };
    let clean = Conditions::default();
    room.link(2, lost, lost)?;
    let yes = room.request(2, Use { target: b })?;
    room.step(10)?;
    assert!(room.stats(2)?.queued_reliable_bytes > 0);
    room.link(2, clean, lost)?.step(3)?;
    assert_eq!(room.receipt(2, yes), Some(Receipt::Pending));
    room.link(2, clean, clean)?.step(1)?;
    assert_eq!(room.receipt(2, yes), Some(Receipt::Admitted));
    assert_eq!(room.peer(2)?.game().flashes, [12]);
    room.link(2, clean, lost)?.press(2, "t")?.step(1)?;
    let no = room.request(2, Use { target: b })?;
    room.link(2, clean, clean)?.step(4)?;
    assert_eq!(room.receipt(2, no), Some(Receipt::Refused));
    assert!(room.stats(2)?.input.stale_grant > 0);
    assert!(room.peer(2)?.game().world.get::<Private>(room.entity(2, b).unwrap()).is_none());
    room.check()
}

#[test]
fn the_wire_omits_secrets_and_bad_changes_are_atomic() -> Result {
    let (_folder, mut host) = game()?;
    let mut authority = Authority::new(&host.host.session)?;
    authority.admit(2, Tick(1))?;
    authority.step(&mut host.host)?;
    let sent = authority.outgoing(&host.host.session, 2, true)?;
    let changes = &sent.reliable[0];
    for packet in sent.reliable.iter().chain(&sent.datagrams) {
        assert!(!packet.windows(8).any(|w| w == (SECRET + 1).to_le_bytes()));
    }
    assert!(changes.windows(8).any(|w| w == (SECRET + 2).to_le_bytes()));
    let mut guest = Session::<Board>::new(8, None, host.host.session.base().folder.clone())?;
    let mut client = Client::new(2);
    let mut corrupt = changes.clone();
    corrupt.push(255);
    assert!(client.control(&mut guest, &authority.plan, &corrupt).is_err());
    assert!(guest.world().unwrap().is_empty());
    assert!(client.replica.local.is_empty());
    client.control(&mut guest, &authority.plan, changes)?;
    assert_eq!(guest.world().unwrap().len(), 2);
    assert!(client.control(&mut guest, &authority.plan, changes).is_err());
    let b = authority.objects.id(host.game().token(2).unwrap()).unwrap();
    let mut bytes = Vec::new();
    client.requests.send(&authority.plan, 2, &Use { target: b }, |p| {
        bytes = p;
        Ok(())
    })?;
    assert!(authority.request(2, &bytes[..bytes.len() - 1]).is_err());
    authority.request(2, &bytes)?;
    authority.request(2, &bytes)?;
    authority.step(&mut host.host)?;
    let world = &host.game().world;
    assert_eq!(world.get::<Count>(host.game().token(2).unwrap()).unwrap().n, 1);
    Ok(())
}

#[test]
fn samples_share_packets_and_do_not_starve_later_roots() -> Result {
    let (_folder, mut host) = game()?;
    for _ in 0..250 {
        let world = &mut host.game_mut().world;
        let e = world.spawn_unnamed();
        world.with(e, Token).with(e, Transform::default());
    }
    let mut authority = Authority::new(&host.host.session)?;
    authority.admit(2, Tick(1))?;
    let baseline = authority.outgoing(&host.host.session, 2, true)?;
    let mut guest = Session::<Board>::new(8, None, host.host.session.base().folder.clone())?;
    let mut client = Client::new(2);
    for packet in baseline.reliable {
        client.control(&mut guest, &authority.plan, &packet)?;
    }
    let entities: Vec<_> = host.game().world.entities().collect();
    for e in entities {
        host.game_mut().world.get_mut::<Transform>(e).unwrap().position.x = 7.;
    }
    for i in 1..=6 {
        authority.step(&mut host.host)?;
        let sent = authority.outgoing(&host.host.session, 2, false)?;
        assert!(sent.datagrams.len() <= 9);
        for packet in sent.reliable {
            client.control(&mut guest, &authority.plan, &packet)?;
        }
        for packet in sent.datagrams {
            assert!(packet.len() <= agentengine_net::DATAGRAM);
            if i == 3 && packet[1] == 3 {
                let mut broken = packet.clone();
                broken.pop();
                assert!(client.receive(&mut guest, &authority.plan, &broken).is_err());
            }
            client.receive(&mut guest, &authority.plan, &packet)?;
        }
    }
    assert_eq!(guest.world().unwrap().all::<Transform>().filter(|(_, p)| p.position.x == 7.).count(), 250);
    Ok(())
}

#[test]
fn requests_are_bounded_and_failures_do_not_spend_a_sequence_number() -> Result {
    let (_folder, host) = game()?;
    let mut room = NetPlay::from_play(host, 2, Network::default())?;
    room.step(1)?;
    let b = room.id(room.peer(1)?.game().token(2).unwrap()).unwrap();
    assert!(room.request(2, true).is_err());
    for i in 1..=128 {
        assert_eq!(room.request(2, Use { target: b })?, i);
    }
    assert!(room.request(2, Use { target: b }).is_err());
    room.step(1)?;
    assert_eq!(room.peer(2)?.game().flashes.len(), 32);
    assert_eq!(room.receipt(2, 33), Some(Receipt::Pending));
    assert_eq!(room.request(2, Use { target: b })?, 129);
    room.step(4)?;
    assert_eq!(room.peer(2)?.game().flashes.len(), 129);
    assert_eq!(room.receipt(2, 129), Some(Receipt::Admitted));
    assert_eq!(room.receipt(2, 1), None);
    room.check()
}

#[cfg(feature = "p2p")]
#[test]
fn a_slow_join_restarts_from_a_recent_baseline_without_an_early_pawn() -> Result {
    let (folder, _) = game()?;
    let mut host = Room::<Board>::host_in(folder.path(), 8, None, Route::local(), true)?;
    let invitation = super::live::ticket(&mut host)?;
    let mut join = Room::<Board>::join_in(folder.path(), None, Route::local(), &invitation)?;
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).ok())
    })?;
    let target = host.connection.id(host.game().token(1).unwrap()).unwrap();
    // Use both replacements without polling the guest in between.
    for _ in 0..270 {
        host.connection.request(Use { target })?;
        host.step()?;
        host.connection.forgive();
        assert_eq!(host.connection.roster(), [1]);
        assert!(host.game().token(2).is_none());
    }
    let mut guest = super::live::wait(|| {
        host.step()?;
        join.poll()
    })?;
    super::live::wait(|| {
        host.step()?;
        guest.step()?;
        Ok(guest.game().token(2))
    })?;
    let game = guest.game();
    let e = game.token(1).unwrap();
    assert_eq!(game.world.get::<Count>(e).unwrap().n, 270);
    // A fresh baseline captures the current spawn-only value, which a catch-up never changes.
    assert_eq!(game.world.get::<ValueAtSpawn>(e).unwrap().n, 42);
    assert!(game.flashes.is_empty());
    assert!(host.game().leaves.is_empty());
    Ok(())
}

#[cfg(feature = "p2p")]
#[test]
fn a_guest_who_leaves_during_loading_never_joins() -> Result {
    let (folder, _) = game()?;
    let mut host = Room::<Board>::host_in(folder.path(), 8, None, Route::local(), true)?;
    let invitation = super::live::ticket(&mut host)?;
    let join = Room::<Board>::join_in(folder.path(), None, Route::local(), &invitation)?;
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).ok())
    })?;
    drop(join);
    super::live::wait(|| {
        host.step()?;
        Ok(host.connection.stats(2).err())
    })?;
    assert_eq!(host.connection.roster(), [1]);
    assert!(matches!(host.connection.change(), Some(Change::Cancelled { id: 2, .. })));
    assert!(host.game().token(2).is_none());
    assert!(host.game().leaves.is_empty());
    Ok(())
}
