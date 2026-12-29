use super::*;
use crate::net::{Conditions, Multiplayer, NetPlay, Network, Owner, PeerId, Plan, message};
use crate::{Controls, Game, Start, Step};
use agentengine_reflect::Reflect;
use agentengine_world::{Random, Types};

#[test]
fn reliable_turns_stay_within_one_degree_and_moving_grid_errors_are_bounded() -> Result {
    let mut random = Random::new(31);
    let mut worst = [0.0_f64; 3];
    let tied = [Quat::IDENTITY, Quat::new(0.5, -0.5, 0.5, -0.5), Quat::new(1., -1., 0., 0.).normalized()];
    for q in tied.into_iter().chain(
        (0..20_000).map(|_| Quat::from(std::array::from_fn::<_, 4, _>(|_| random.range(-1., 1.) as f32)).normalized()),
    ) {
        let word = pack(q)?;
        let saved = unpack(word)?;
        assert_eq!(pack(-q)?, word);
        assert_eq!(pack(saved)?, word);
        let normal = read_moving(moving(q, 7)?, 7)?;
        let large = read_moving(moving(q, 5)?, 5)?;
        for ((max, turn), bound) in worst.iter_mut().zip([saved, normal, large]).zip([1., 1., 4.]) {
            let angle = q.angle_to(turn).to_degrees();
            assert!(angle < bound, "{q:?} to {turn:?}: {angle}");
            *max = max.max(angle);
        }
    }
    eprintln!("worst rotation error in degrees, reliable, moving up to 19 and moving 20..24: {worst:?}");
    assert!(pack(Quat::new(0., 0., 0., 0.)).is_err());
    assert!(unpack(u32::MAX).is_err());
    Ok(())
}

#[derive(Clone, Default, Reflect, Component)]
struct Pawn;
message! { #[derive(Clone,Reflect,Component)] struct Motor { x:i32 } }
message! { #[derive(Clone,Reflect,Component)] struct Caption { tick:u32 } }

fn walk(motor: &mut Motor, input: &u8, _: Tick) {
    motor.x += i32::from(*input == 6);
}
fn place(motor: &Motor) -> Transform {
    Transform::at(Vec3::RIGHT * (f64::from(motor.x) * 0.01))
}

// Drive the handovers explicitly, so loss on exactly the last sample,
// the largest legal rig and index reuse do not depend on a solver.
#[derive(Clone, Reflect)]
struct Stage {
    world: World,
}

// Fill the ordinary room datagram to the last byte when requested.
struct View(bool);

impl Wire for View {
    fn write(&self, bytes: &mut Vec<u8>) -> Result {
        if self.0 {
            bytes.extend_from_slice(&[17; agentengine_net::DATAGRAM - 28]);
        }
        Ok(())
    }
    fn read(bytes: &mut &[u8]) -> Result<Self> {
        let full = !bytes.is_empty();
        if full && agentengine_net::take(bytes, agentengine_net::DATAGRAM - 28)?.iter().any(|&b| b != 17) {
            return Err(malformed());
        }
        Ok(Self(full))
    }
}

impl Stage {
    fn spawn(world: &mut World) -> Entity {
        let root = world.spawn("pawn");
        world.with(root, Pawn).with(root, Owner(2)).with(root, Motor { x: 0 }).with(root, Transform::default());
        root
    }
    fn fall(world: &mut World, root: Entity, count: usize) {
        let mut doll = Doll { phase: DollPhase::Falling, plan: 1, ..Doll::default() };
        for i in 0..count {
            let limb = world.spawn_unnamed();
            world.with(limb, Limb { of: root, part: i as u16 }).with(limb, Transform::default());
            doll.limbs.push(limb);
        }
        world.insert(root, doll);
    }
    fn root(&self) -> Entity {
        self.world.first::<Pawn>().unwrap().0
    }
}

impl Game for Stage {
    const NAME: &str = "figures";
    type Command = (u32, u8);
    fn types(types: &mut Types) {
        types.add::<Pawn>().add::<Owner>().add::<Motor>().add::<Caption>();
    }
    fn new(start: &mut Start) -> Result<Self> {
        let mut world = start.world();
        Self::spawn(&mut world);
        Ok(Self { world })
    }
    fn world(&self) -> Option<&World> {
        Some(&self.world)
    }
    fn world_mut(&mut self) -> Option<&mut World> {
        Some(&mut self.world)
    }
    fn step(&mut self, step: &mut Step<Self::Command>) {
        let mut root = self.root();
        let world = &mut self.world;
        for &(peer, key) in step.commands {
            match (peer, key) {
                (1, 1) => {
                    let count = if world.find("full").is_some() { LIMBS } else { 18 };
                    Self::fall(world, root, count);
                }
                (1, 2) => world.get_mut::<Doll>(root).unwrap().phase = DollPhase::Lying,
                (1, 3) => world.get_mut::<Doll>(root).unwrap().phase = DollPhase::Gathering,
                (1, 4 | 5) => {
                    for limb in world.remove::<Doll>(root).unwrap().limbs {
                        world.despawn(limb);
                    }
                    if key == 4 {
                        world.insert(root, Doll { phase: DollPhase::Rising, ..Doll::default() });
                    } else {
                        world.despawn(root);
                        root = Self::spawn(world);
                    }
                }
                (1, 7) if world.find("full").is_none() => {
                    world.spawn("full");
                }
                (2, _) if !world.get::<Doll>(root).is_some_and(Doll::physical) => {
                    let motor = world.get_mut::<Motor>(root).unwrap();
                    walk(motor, &key, step.tick);
                    let transform = place(motor);
                    world.insert(root, transform);
                }
                _ => {}
            }
        }
        let Some(doll) = world.get::<Doll>(root).filter(|d| d.physical() && d.phase != DollPhase::Lying) else {
            return;
        };
        let at = step.tick.0 as f64;
        let hips = Vec3::new(at as f32 * 0.01, 0.45, -1.);
        for (i, limb) in doll.limbs.clone().into_iter().enumerate() {
            let t = world.get_mut::<Transform>(limb).unwrap();
            t.position = hips + Vec3::UP * (i as f64 * 0.1);
            t.rotation = Quat::from_axis_angle(Vec3::RIGHT, i as f64 + at * 0.02);
        }
        world.get_mut::<Doll>(root).unwrap().hips = hips;
        world.insert(root, Transform::at(Vec3::new(hips.x, 0., hips.z)));
    }
}

impl Multiplayer for Stage {
    type Input = u8;
    type View = View;
    fn network(plan: &mut Plan<Self>) {
        plan.entity::<Pawn>().sample::<Transform>().doll();
        plan.predict::<Pawn, Motor>(walk, place);
    }
    fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
        Ok(Self { world: start.world() })
    }
    fn input(&self, _: PeerId, c: &Controls) -> u8 {
        ["f", "s", "g", "r", "d", "right", "v"].iter().position(|key| c.held(key)).map_or(0, |i| 1 + i as u8)
    }
    fn command(peer: PeerId, key: u8) -> Self::Command {
        (peer, key)
    }
    fn view_for(&self, _: PeerId) -> View {
        View(self.world.find("full").is_some())
    }
    fn apply(&mut self, _: PeerId, view: View) -> Result {
        if view.0 && self.world.find("full").is_none() {
            self.world.spawn("full");
        }
        Ok(())
    }
}

#[test]
fn reliable_rest_survives_an_outage_and_a_late_join_then_the_owner_walks_again() -> Result {
    let noisy = Conditions { delay_ms: 50, jitter_ms: 15, loss: 0.05, duplicate: 0.1 };
    let link = Network { to_host: noisy, to_guest: noisy, lead: None };
    let mut room = NetPlay::<Stage>::with(7, 2, link)?;
    let root = room.peer(2)?.game().root();
    room.hold(2, "right")?.step(15)?;
    assert!(room.peer(2)?.game().world.has::<Motor>(root));
    room.press(1, "f")?.step(15)?;
    let guest = &room.peer(2)?.game().world;
    assert!(!guest.has::<Motor>(root));
    assert_eq!(guest.len(), 1);
    assert_eq!(room.stats(2)?.prediction.predicted, None);
    let before = room.stats(2)?;
    let first = guest.get::<Doll>(root).unwrap().hips;
    room.step(60)?;
    let moving = room.stats(2)?;
    assert!(room.peer(2)?.game().world.get::<Doll>(root).unwrap().hips.x > first.x);
    assert_eq!(moving.to_guest.sent - before.to_guest.sent, 60);
    assert_eq!(moving.reliable_to_guest, before.reliable_to_guest);
    assert!(moving.to_guest.dropped > 0);
    room.link(2, noisy, Conditions { loss: 1., ..noisy })?.press(1, "s")?.step(15)?;
    assert!(room.stats(2)?.queued_reliable_bytes > 0);
    assert_eq!(room.peer(2)?.game().world.get::<Doll>(root).unwrap().phase, DollPhase::Falling);
    room.link(2, noisy, noisy)?.step(20)?;
    let late = room.join(link)?;
    let host = &room.peer(1)?.game().world;
    let (_, body) = host.first::<Doll>().unwrap();
    for peer in [2, late] {
        let guest = &room.peer(peer)?.game().world;
        let (_, pose) = guest.first::<Doll>().unwrap();
        assert!(pose.sampled() && !pose.physical());
        assert_eq!(pose.phase, DollPhase::Lying);
        assert_eq!(pose.hips, body.hips);
        assert_eq!(pose.kept.len(), body.limbs.len());
        for (&turn, &limb) in pose.kept.iter().zip(&body.limbs) {
            assert!(host.get::<Transform>(limb).unwrap().rotation.angle_to(turn.into()).to_degrees() < 1.);
        }
        assert_eq!(guest.len(), 1);
    }
    let rest = room.stats(2)?;
    room.step(60)?;
    let quiet = room.stats(2)?;
    let idle = quiet.to_guest.bytes - rest.to_guest.bytes;
    assert_eq!(quiet.to_guest.sent - rest.to_guest.sent, 60);
    assert_eq!(quiet.reliable_to_guest, rest.reliable_to_guest);
    assert_eq!(quiet.underruns, rest.underruns);
    let extra = moving.to_guest.bytes - before.to_guest.bytes - idle;
    assert_eq!(extra, 20 * (2 + 1 + 8 + 18 * 3));
    assert!(extra < 2_000);
    eprintln!("18 limbs: {extra} B/s in motion, 0 B/s asleep, {idle} B/s room snapshots");
    room.press(1, "g")?.step(15)?;
    assert!(!room.peer(2)?.game().world.has::<Motor>(root));
    room.press(1, "r")?.step(20)?;
    let guest = &room.peer(2)?.game().world;
    assert!(!guest.has::<Doll>(root) && guest.has::<Motor>(root));
    assert!(room.stats(2)?.prediction.predicted.is_some());
    assert!(!room.peer(late)?.game().world.has::<Motor>(room.peer(late)?.game().root()));
    room.release(2, "right")?.step(30)?;
    assert_eq!(
        room.peer(1)?.game().world.first::<Motor>().unwrap().1.x,
        room.peer(2)?.game().world.first::<Motor>().unwrap().1.x
    );
    room.check()
}

#[test]
fn the_room_sends_one_whole_packet_per_sample_and_a_reliable_correction_on_a_nudge() -> Result {
    use crate::net::{messages::CHANGES, room::Authority};
    for count in [1, 18, LIMBS] {
        let mut host = crate::Play::<Stage>::new(13)?.still();
        let mut room = Authority::new(&host.host.session)?;
        room.admit(2, Tick(1))?;
        let initial = room.outgoing(&host.host.session, 2, true)?;
        assert_eq!(initial.datagrams.len(), 2);
        let root = host.game().root();
        Stage::fall(&mut host.game_mut().world, root, count);
        host.step(1);
        let entering = room.outgoing(&host.host.session, 2, false)?;
        assert_eq!(entering.datagrams.len(), 1);
        assert_eq!(entering.reliable.len(), 1);
        let control = &entering.reliable[0];
        assert_eq!(control[0], CHANGES);
        assert_eq!(control.len(), 103 + 4 * count);
        host.step(2);
        let moving = room.outgoing(&host.host.session, 2, false)?;
        assert!(moving.reliable.is_empty());
        assert_eq!(moving.datagrams.len(), 1);
        let packet = &moving.datagrams[0];
        assert_eq!(packet[1], KIND);
        let added = packet.len() - initial.datagrams[0].len();
        assert_eq!(added, 2 + 9 + if count == LIMBS { 54 } else { 3 * count });
        assert!(20 * added + 2 * (4 + control.len()) < 2_000);
        let doll = host.game_mut().world.get_mut::<Doll>(root).unwrap();
        doll.phase = DollPhase::Lying;
        let joint = doll.limbs[count - 1];
        host.step(1);
        let rest = room.outgoing(&host.host.session, 2, false)?;
        assert_eq!(rest.reliable.len(), 1);
        assert_eq!(rest.reliable[0].len(), 52 + 4 * count);
        eprintln!(
            "{count} limbs, snapshot {} B, owner {} B, fall {} B, kind {KIND} {} B, rest {} B",
            initial.datagrams[0].len(),
            initial.datagrams[1].len(),
            control.len(),
            packet.len(),
            rest.reliable[0].len()
        );
        host.step(2);
        let quiet = room.outgoing(&host.host.session, 2, false)?;
        assert!(quiet.reliable.is_empty());
        assert_eq!(quiet.datagrams.len(), 1);
        host.game_mut().world.get_mut::<Transform>(joint).unwrap().rotation = Quat::from_axis_angle(Vec3::UP, 0.1);
        host.step(1);
        let nudged = room.outgoing(&host.host.session, 2, false)?;
        assert_eq!(nudged.reliable.len(), 1);
        assert_ne!(nudged.reliable[0], rest.reliable[0]);
        host.step(2);
        let quiet = room.outgoing(&host.host.session, 2, false)?;
        assert!(quiet.reliable.is_empty());
        assert_eq!(quiet.datagrams.len(), 1);
    }
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn whole_falls_include_both_reliable_handovers_and_every_byte_of_framing() -> Result {
    use crate::net::{messages::CHANGES, room::Authority};
    use crate::physics::Joint;
    let dir = prefab_files()?;
    for full in [false, true] {
        for (count, child, first, ticks) in
            [(19, true, 2, 60), (24, false, 2, 60), (24, true, 2, 60), (24, false, 1, 360), (24, true, 1, 360)]
        {
            let mut host = crate::Play::<Stage>::in_folder(dir.path(), 13, None)?.still();
            let root = if child {
                let base = host.host.session.base();
                let mut world = base.world();
                let root = base.scenes.spawn(&mut world, "pawn", "first", ())?;
                world.insert(root, Pawn);
                host.game_mut().world = world;
                root
            } else {
                host.game().root()
            };
            let actor = figure(&host.game().world, root, if child { "figure" } else { "" })?;
            if full {
                host.game_mut().world.spawn("full");
            }
            let mut room = Authority::new(&host.host.session)?;
            if child {
                room.plan.kinds.clear();
                room.plan.prefab::<Pawn>("pawn").sample::<Transform>().doll_on("figure");
            }
            room.admit(2, Tick(1))?;
            let initial = room.outgoing(&host.host.session, 2, true)?;
            let idle = initial.datagrams[0].len();
            assert_eq!(idle, if full { agentengine_net::DATAGRAM } else { 28 });
            Stage::fall(&mut host.game_mut().world, actor, count);
            let limbs = host.game().world.get::<Doll>(actor).unwrap().limbs.clone();
            for pair in limbs.windows(2) {
                host.game_mut().world.insert(
                    pair[1],
                    Joint { to: Some(pair[0]), to_anchor: Some(Vec3::new(0.15, 0.3, 0.1)), ..Joint::default() },
                );
            }
            let mut controls = Vec::new();
            let mut moving = Vec::new();
            let last = first + ticks - 1;
            for t in first..=last + 60 {
                host.host.session.tick = Tick(t);
                if t == last {
                    host.game_mut().world.get_mut::<Doll>(actor).unwrap().phase = DollPhase::Lying;
                }
                if t < last {
                    for (i, &limb) in limbs.iter().enumerate() {
                        let place = host.game_mut().world.get_mut::<Transform>(limb).unwrap();
                        place.position.x = t as f32 * 0.01;
                        place.rotation = Quat::from_axis_angle(Vec3::UP, (i as f64 + t as f64) * 0.01);
                    }
                    host.game_mut().world.get_mut::<Transform>(actor).unwrap().position.x = t as f32 * 0.01;
                }
                let out = room.outgoing(&host.host.session, 2, false)?;
                let sample = t > first && t < last && t.is_multiple_of(3);
                assert_eq!(out.datagrams.len(), 1 + usize::from(full && sample));
                let packet = out.datagrams.last().unwrap();
                if t == first || t == last {
                    assert_eq!(out.reliable.len(), 1);
                    assert_eq!(out.reliable[0][0], CHANGES);
                    controls.push(out.reliable[0].len() + 4); // live stream's u32 length
                } else {
                    assert!(out.reliable.is_empty());
                }
                if sample {
                    assert_eq!(packet[1], KIND);
                    moving.push(out.datagrams.iter().map(Vec::len).sum::<usize>() - idle);
                } else {
                    assert_eq!(packet[1], agentengine_net::SNAPSHOT);
                    assert_eq!(packet.len(), idle);
                }
            }
            assert_eq!(moving.len(), if ticks == 60 { 20 } else { 119 });
            let entering = (if child { 152 } else { 103 }) + count * 8;
            assert_eq!(controls, [entering, 56 + 4 * count]);
            assert!(moving.iter().all(|n| *n == moving[0]));
            assert_eq!(moving[0], 9 + if full { 12 } else { 2 } + if count == 19 { 57 } else { 54 });
            let total = moving.iter().sum::<usize>() + controls.iter().sum::<usize>();
            assert!(total as u64 * 60 < 2_000 * ticks);
            eprintln!(
                "{count} limbs child={child}, {ticks} ticks, {idle} B room + {} × {} B, controls {controls:?} B framed, {total} B, {:.2} B/s, asleep 0 B/s",
                moving.len(),
                moving[0],
                total as f64 * 60. / ticks as f64
            );
        }
    }
    Ok(())
}

#[test]
fn delayed_samples_cannot_move_a_replacement_with_the_same_world_index() -> Result {
    let mut room = NetPlay::<Stage>::new(1, 2)?;
    room.press(1, "f")?.step(6)?;
    let old = room.peer(2)?.game().root();
    let id = room.id(room.peer(1)?.game().root()).unwrap();
    let late = Conditions { delay_ms: 200, duplicate: 1., ..Default::default() };
    room.link(2, Conditions::default(), late)?.step(6)?;
    room.link(2, Conditions::default(), Conditions::default())?.press(1, "d")?.step(15)?;
    let new = room.peer(2)?.game().root();
    assert_eq!(new.index(), old.index());
    assert_ne!(new, old);
    assert!(room.entity(2, id).is_none());
    assert!(room.stats(2)?.obsolete_snapshots > 0);
    assert!(!room.peer(2)?.game().world.has::<Doll>(new));
    assert_eq!(room.shown(2, new, 1.)?.position, Vec3::ZERO);
    room.check()
}

#[test]
fn multiple_packets_share_the_budget_and_a_hidden_root_gets_a_fresh_track() -> Result {
    use crate::net::replicate::{Objects, Projection, Replica, SAMPLE};
    let mut plan = Plan::<Stage>::of()?;
    plan.kinds[0].sample::<Motor>().visible(|w, e, _| w.get::<Motor>(e).is_some_and(|m| m.x >= 0));
    let mut host = Stage { world: World::new() };
    // Enough to fill all eight datagrams with both kinds. Roots left
    // out of the first group must get the first places in the second.
    for _ in 0..128 {
        let root = Stage::spawn(&mut host.world);
        host.world.remove::<Owner>(root);
        Stage::fall(&mut host.world, root, LIMBS);
    }
    let mut objects = Objects::default();
    objects.sync(&host, &plan)?;
    let mut view = Projection::default();
    let mut replica = Replica::default();
    replica.verify = Some(2);
    let mut guest = crate::Play::<Stage>::new(1)?;
    let sync =
        |host: &Stage, view: &mut Projection, replica: &mut Replica, guest: &mut crate::Play<Stage>, at| -> Result {
            let ops = view.changes(&objects, host, &plan, 2, &[], Tick(at))?.unwrap();
            replica.changes(&mut guest.host.session, &plan, 2, view.revision, Tick(at), &ops)
        };
    sync(&host, &mut view, &mut replica, &mut guest, 0)?;
    for (&root, &id) in &view.names {
        let hip = host.world.get::<Doll>(root).unwrap().limbs[0];
        host.world.get_mut::<Transform>(hip).unwrap().position.x = id as f32 * 0.01;
        host.world.get_mut::<Motor>(root).unwrap().x = id as i32;
    }
    let shown = &mut guest.game_mut().world;
    for tick in [Tick(3), Tick(6)] {
        let packets = view.samples(&objects, &host, &plan, 2, tick)?;
        assert_eq!(packets.len(), 8);
        for (kind, bytes) in packets.into_iter().rev() {
            assert!(bytes.len() + 18 <= agentengine_net::DATAGRAM);
            if kind == KIND {
                assert!(receive(&mut replica.dolls, tick, &bytes)?);
            } else {
                assert_eq!(kind, SAMPLE);
                assert!(replica.sample(shown, &plan, tick, &bytes)?);
            }
        }
        for (&id, track) in &replica.dolls {
            assert_eq!(replica.last[&id], track.history.back().unwrap().tick);
        }
    }
    for (&id, &local) in &replica.local {
        replica.dolls[&id].show(shown, Tick(6));
        assert!((shown.get::<Doll>(local).unwrap().hips.x - id as f32 * 0.01).abs() < 1e-4);
        assert_eq!(shown.get::<Motor>(local).unwrap().x, id as i32);
    }
    let root = host.root();
    let id = view.names[&root];
    let old = replica.local[&id];
    host.world.get_mut::<Motor>(root).unwrap().x = -1;
    sync(&host, &mut view, &mut replica, &mut guest, 7)?;
    assert!(!replica.dolls.contains_key(&id));
    host.world.get_mut::<Motor>(root).unwrap().x = 0;
    sync(&host, &mut view, &mut replica, &mut guest, 8)?;
    assert_ne!(old, replica.local[&id]);
    assert_eq!(replica.dolls[&id].history.len(), 1);
    assert_eq!(replica.dolls[&id].history[0].tick, Tick(8));
    Ok(())
}

#[test]
fn bounded_packets_install_atomically_and_hold_an_independent_sample() -> Result {
    let plan = Plan::<Stage>::of()?;
    let field = plan.kinds[0].fields.iter().find(|f| f.when == When::Doll).unwrap();
    let mut host = World::new();
    let root = Stage::spawn(&mut host);
    Stage::fall(&mut host, root, LIMBS);
    let first = (field.encode)(&host, root, &BTreeMap::new())?;
    assert_eq!(first.len(), 2 + 8 + 12 + LIMBS * 4);
    for at in 0..first.len() {
        assert!((field.decode)(&first[..at]).is_err());
    }
    for tag in [0, 1, 4, 101, 255] {
        let mut bad = first.clone();
        bad[0] = tag;
        assert!((field.decode)(&bad).is_err());
    }
    let mut bad = first.clone();
    bad[2..10].fill(0);
    assert!((field.decode)(&bad).is_err());
    let mut bad = first.clone();
    bad[10..14].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!((field.decode)(&bad).is_err());
    assert!((field.decode)(&[&first[..], &[0]].concat()).is_err());
    let mut guest = World::new();
    let local = guest.spawn("copy");
    guest.insert(local, Transform::default());
    (field.decode)(&first)?(&mut guest, local, &BTreeMap::new())?;
    let anchor = Anchor::of(&host, root, &plan.kinds[0], Tick(0))?.unwrap();
    let track = Track::new(Anchor::of(&guest, local, &plan.kinds[0], Tick(0))?.unwrap(), &guest)?;
    let mut tracks = BTreeMap::from([(9, track)]);
    let hip = host.get::<Doll>(root).unwrap().limbs[0];
    host.get_mut::<Transform>(hip).unwrap().position = Vec3::new(0.3, 0.6, 0.9);
    let packet = anchor.sample(&host, Tick(3), 0)?;
    assert_eq!(2 + packet.len(), 65);
    assert!(20 * (2 + packet.len()) < 2_000);
    for at in 0..packet.len() {
        assert!(receive(&mut tracks, Tick(3), &packet[..at]).is_err());
    }
    for at in [0, 1, 9] {
        let mut bad = packet.clone();
        bad[at..at + 3].fill(255);
        if at == 1 {
            bad[2] = 127;
        }
        assert!(receive(&mut tracks, Tick(3), &bad).is_err());
    }
    assert!(receive(&mut tracks, Tick(3), &packet.repeat(2)).is_err());
    assert!(receive(&mut tracks, Tick(3), &[&packet[..], &[1]].concat()).is_err());
    assert!(receive(&mut tracks, Tick(4), &packet).is_err());
    assert_eq!(tracks[&9].history.len(), 1);
    assert!(receive(&mut tracks, Tick(6), &packet)?);
    assert!(!receive(&mut tracks, Tick(6), &packet)?);
    assert!(!receive(&mut tracks, Tick(3), &packet)?);
    tracks[&9].show(&mut guest, Tick(2));
    assert!(guest.get::<Doll>(local).unwrap().hips.distance_to(Vec3::new(0.1, 0.2, 0.3)) < 1e-5);
    tracks[&9].show(&mut guest, Tick(30));
    assert!(guest.get::<Doll>(local).unwrap().hips.distance_to(Vec3::new(0.3, 0.6, 0.9)) < 1e-5);
    host.get_mut::<Transform>(hip).unwrap().position.x = 100.;
    let distant = Anchor::of(&host, root, &plan.kinds[0], Tick(9))?.unwrap();
    assert!(Anchor::changed(Some(&anchor), Some(&distant)));
    Ok(())
}

#[cfg(feature = "remote")]
#[test]
fn net_test_with_five_percent_loss_replays_the_guest_and_host() -> Result {
    use crate::net::trial::trial;
    use serde_json::json;
    let dir = tempfile::tempdir()?;
    let trace = dir.path().join("fall.net");
    let request = json!({"test":{
        "setup":{"seed":31,"players":2,"link":{"up":50,"down":50,"jitter":15,"loss":0.05,"duplicate":0.}},
        "trace":{"peer":2,"file":trace},
        "steps":[
            {"do":"press","peer":1,"key":"v"}, {"do":"step","count":1},
            {"do":"press","peer":1,"key":"f"}, {"do":"step","count":119},
            {"do":"back","count":15}, {"do":"step","count":15},
            {"do":"press","peer":1,"key":"s"}, {"do":"step","count":30},
            {"do":"join"}, {"do":"stats","peer":2}, {"do":"check"}
        ]
    }});
    let answer = trial::<Stage>(dir.path(), &request.to_string())?;
    let stats = &answer["results"][1]["stats"];
    assert!(stats["to_guest"]["lost"].as_u64().unwrap() > 0);
    assert_eq!(stats["prediction"]["predicted"], json!(null));
    assert_eq!(answer["results"][2]["checked"], 150);
    let replay = trial::<Stage>(dir.path(), &json!({"replay":trace}).to_string())?;
    assert_eq!(replay["verified"], 150);
    Ok(())
}

fn prefab_files() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let assets = dir.path().join("assets");
    std::fs::create_dir_all(assets.join("animations"))?;
    std::fs::create_dir_all(assets.join("prefabs"))?;
    std::fs::write(assets.join("animations/move.toml"), "[doll]\n[states.rest]\nclip = 'idle'")?;
    std::fs::write(
        assets.join("prefabs/pawn.toml"),
        "transform = {}\n[parts.other]\ntransform = {}\n[parts.figure]\ntransform = {}\nanimator = {model='mannequin', graph='move'}",
    )?;
    Ok(dir)
}

#[test]
fn a_guest_loads_the_same_bones_without_a_solver_and_rejects_a_different_plan() -> Result {
    use crate::net::replicate::{Objects, Projection, Replica};
    let dir = prefab_files()?;
    let source = crate::Play::<Stage>::in_folder(dir.path(), 5, None)?;
    let base = source.host.session.base();
    let mut host = Stage { world: base.world() };
    let root = base.scenes.spawn(&mut host.world, "pawn", "first", ())?;
    host.world.insert(root, Pawn);
    let actor = figure(&host.world, root, "figure")?;
    let rig = base.library.figures_of(&host.world).doll_plan("mannequin", "move").unwrap().clone();
    assert_ne!(rig.id, 0);
    Stage::fall(&mut host.world, actor, rig.limbs.len());
    let limbs = host.world.get::<Doll>(actor).unwrap().limbs.clone();
    for (i, &limb) in limbs.iter().enumerate() {
        let place = host.world.get_mut::<Transform>(limb).unwrap();
        place.rotation = Quat::from_axis_angle(Vec3::RIGHT, i as f64 * 0.21);
        place.position = Vec3::new(0.3, 0.5, -0.7);
    }
    let mut plan = Plan::<Stage>::of()?;
    plan.kinds.clear();
    plan.prefab::<Pawn>("pawn").sample::<Transform>().doll_on("figure");
    let mut objects = Objects::default();
    objects.sync(&host, &plan)?;
    let mut guest = crate::Play::<Stage>::in_folder(dir.path(), 5, None)?;
    let local = guest.game().root();
    guest.game_mut().world.despawn(local);
    let mut replica = Replica::default();
    replica.verify = Some(2);
    for id in [rig.id.wrapping_add(1).max(1), rig.id] {
        let doll = host.world.get_mut::<Doll>(actor).unwrap();
        doll.plan = id;
        doll.phase = DollPhase::Lying;
        let mut view = Projection::default();
        let bytes = view.changes(&objects, &host, &plan, 2, &[], Tick(9))?.unwrap();
        let result = replica.changes(&mut guest.host.session, &plan, 2, view.revision, Tick(9), &bytes);
        if id != rig.id {
            assert!(result.is_err());
            assert!(replica.local.is_empty() && guest.game().world.is_empty());
        } else {
            result?;
        }
    }
    let world = &guest.game().world;
    let (copy, doll) = world.first::<Doll>().unwrap();
    assert_eq!(doll.plan, rig.id);
    assert!(doll.sampled() && world.first::<Limb>().is_none());
    let local = guest.host.session.base().library.figures_of(world);
    let skeleton = &local.rig("mannequin").unwrap().skeleton;
    let shown = local.pose(world, copy).unwrap().places(skeleton);
    for (part, &limb) in rig.limbs.iter().zip(&limbs) {
        let here = world.global(copy) * shown[part.bone];
        let rotation = host.world.get::<Transform>(limb).unwrap().rotation;
        assert!(here.basis.get_rotation_quaternion().angle_to(rotation).to_degrees() < 1.);
    }
    eprintln!("plan {:016x}, mapped bones {:?}", rig.id, rig.limbs.iter().map(|l| l.bone).collect::<Vec<_>>());
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn a_real_fall_on_a_prefab_child_poses_every_limb_on_join_and_rejoin() -> Result {
    use crate::Play;
    use crate::physics::{Body, Character, Collider, Physics};
    use agentengine_animation::Blow;

    #[derive(Clone, Reflect)]
    struct Fall {
        world: World,
        physics: Physics,
    }

    fn floor(world: &mut World) {
        let floor = world.spawn("floor");
        world.with(floor, Transform::at(Vec3::DOWN * 0.5)).with(floor, Collider::cuboid(Vec3::new(20., 1., 20.)));
    }

    fn drive(character: &mut Character, input: &u8, _: Tick) {
        character.walk = if *input == 1 { Vec3::RIGHT } else { Vec3::ZERO };
    }

    impl Game for Fall {
        const NAME: &str = "fall";
        type Command = (PeerId, u8);
        fn types(types: &mut Types) {
            types.add::<Pawn>().add::<Owner>();
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            floor(&mut world);
            let root = start.spawn(&mut world, "pawn", "first", Vec3::UP * 0.05)?;
            world
                .with(root, Pawn)
                .with(root, Owner(2))
                .with(root, Character::default())
                .with(root, Collider { offset: Vec3::UP * 0.9, ..Collider::capsule(0.3, 1.8) });
            let mut physics = Physics::new();
            physics.sync(&mut world);
            Ok(Self { world, physics })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<Self::Command>) {
            let root = self.world.first::<Pawn>().unwrap().0;
            let figure = self.world.find("first.figure").unwrap();
            for &(peer, key) in step.commands {
                let owner = self.world.get::<Owner>(root).copied();
                match key {
                    2 if owner.is_none() && peer > 1 => {
                        self.world.insert(root, Owner(peer));
                    }
                    3 if owner == Some(Owner(peer)) => {
                        self.world.remove::<Owner>(root);
                    }
                    4 if peer == 1 => {
                        self.world.remove::<Animator>(figure);
                    }
                    0 | 1 if owner == Some(Owner(peer)) => {
                        drive(self.world.get_mut::<Character>(root).unwrap(), &key, step.tick);
                    }
                    _ => {}
                }
            }
            if step.tick.0 == 2 {
                step.limp(&mut self.world, figure, Blow { way: Vec3::LEFT * 24., at: Vec3::UP * 1.3 });
            }
            step.physics(&mut self.world, &mut self.physics);
        }
    }

    impl Multiplayer for Fall {
        type Input = u8;
        type View = ();
        fn network(plan: &mut Plan<Self>) {
            plan.prefab::<Pawn>("pawn").sample::<Transform>().doll_on("figure");
            plan.character::<Pawn>(|game| &game.physics, drive);
        }
        fn replica(start: &mut Start, _: PeerId) -> Result<Self> {
            let mut world = start.world();
            world.spawn("view");
            floor(&mut world);
            Ok(Self { world, physics: Physics::new() })
        }
        fn input(&self, _: PeerId, controls: &Controls) -> u8 {
            if controls.pressed("r") { 4 } else { u8::from(controls.held("right")) }
        }
        fn command(peer: PeerId, input: u8) -> Self::Command {
            (peer, input)
        }
        fn joined(peer: PeerId) -> Option<Self::Command> {
            Some((peer, 2))
        }
        fn left(peer: PeerId) -> Option<Self::Command> {
            Some((peer, 3))
        }
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
    }

    let dir = prefab_files()?;
    let play = Play::<Fall>::in_folder(dir.path(), 5, None)?;
    let noisy = Conditions { delay_ms: 50, jitter_ms: 15, loss: 0.05, ..Default::default() };
    let link = Network { to_host: noisy, to_guest: noisy, lead: None };
    let mut room = NetPlay::from_play(play, 2, link)?;
    // The reliable baseline binds a stable prefab part before any fall.
    // Display names and entity numbers are local to this world.
    let plan = Plan::<Fall>::of()?;
    let field = plan.kinds[0].fields.iter().find(|f| f.when == When::Doll).unwrap();
    let check_part = |room: &NetPlay<Fall>, peer| -> Result {
        let host = &room.peer(1)?.game().world;
        let root = host.first::<Pawn>().unwrap().0;
        let bytes = (field.encode)(host, root, &BTreeMap::new())?;
        let mut copy = room.peer(peer)?.game().world.clone();
        let local = copy.first::<Pawn>().unwrap().0;
        let target = figure(&copy, local, "figure")?;
        assert_ne!(target, figure(host, root, "figure")?);
        copy.rename(target, "another");
        assert_eq!(figure(&copy, local, "figure")?, target);
        assert!(figure(&copy, local, "figuer").unwrap_err().to_string().contains("figure"));
        copy.get_mut::<Animator>(target).unwrap().graph = "other".into();
        let before = copy.remove::<Doll>(target);
        assert!((field.decode)(&bytes)?(&mut copy, local, &BTreeMap::new()).is_err());
        assert!(!copy.has::<Doll>(target));
        copy.get_mut::<Animator>(target).unwrap().graph = "move".into();
        (field.decode)(&bytes)?(&mut copy, local, &BTreeMap::new())?;
        assert_eq!(copy.get::<Doll>(target), before.as_ref());
        let other = figure(&copy, local, "other")?;
        copy.get_mut::<Origin>(other).unwrap().name = "figure".into();
        assert!(figure(&copy, local, "figure").is_err());
        Ok(())
    };
    check_part(&room, 2)?;
    assert!(room.peer(2)?.game().world.first::<Character>().is_some());
    room.step(1)?;
    let start = room.stats(2)?;
    room.until(1, 365, |g| g.world.first::<Doll>().is_some_and(|(_, d)| d.phase == DollPhase::Lying))?;
    let ticks = room.tick().0 - 1;
    let end = room.stats(2)?;
    let reliable = end.reliable_to_guest - start.reliable_to_guest + 2 * 4;
    let samples = end.to_guest.bytes - start.to_guest.bytes * (ticks + 1);
    let rate = (samples + reliable) * u64::from(Tick::RATE) / ticks;
    assert!(rate < 2_000 && samples > 0 && reliable > 0);
    room.step(24)?;
    assert!(room.peer(2)?.game().world.first::<Character>().is_none());
    assert_eq!(room.stats(2)?.prediction.predicted, None);
    assert!(room.stats(2)?.to_guest.dropped > 0);
    let late = room.join(link)?;
    for peer in [2, late] {
        let host = &room.peer(1)?.game().world;
        let (_, physical) = host.first::<Doll>().unwrap();
        let guest = room.peer(peer)?;
        let world = &guest.game().world;
        let (e, doll) = world.first::<Doll>().unwrap();
        assert_eq!(world.get::<Origin>(e).unwrap().name, "figure");
        assert_eq!(doll.phase, DollPhase::Lying);
        assert!(world.first::<Limb>().is_none() && world.first::<Body>().is_none());
        let library = guest.host.session.base().library.figures_of(world);
        let plan = library.doll_plan("mannequin", "move").unwrap();
        let shown = library.pose(world, e).unwrap().places(&library.rig("mannequin").unwrap().skeleton);
        assert_eq!(plan.limbs.len(), physical.limbs.len());
        let mut worst = 0.0_f64;
        let mut farthest = 0.0_f64;
        for (i, (part, &id)) in plan.limbs.iter().zip(&physical.limbs).enumerate() {
            let actual = world.global(e) * shown[part.bone];
            let expected = host.get::<Transform>(id).unwrap();
            if i == 0 {
                assert!(actual.origin.distance_to(expected.position) < 1e-4);
            }
            farthest = farthest.max(actual.origin.distance_to(expected.position));
            worst = worst.max(actual.basis.get_rotation_quaternion().angle_to(expected.rotation).to_degrees());
        }
        assert!(worst < 1.);
        assert!(farthest < 0.04, "farthest joint {farthest} m");
        eprintln!(
            "peer {peer}, {} limbs, {ticks} ticks, {samples} datagram + {reliable} framed reliable bytes, {rate} B/s, worst {worst} degrees, {farthest} m",
            plan.limbs.len()
        );
    }
    room.leave(late)?;
    let back = room.join(link)?;
    check_part(&room, back)?;
    assert_eq!(
        room.peer(back)?.game().world.first::<Doll>().unwrap().1.kept,
        room.peer(2)?.game().world.first::<Doll>().unwrap().1.kept
    );
    // The returning owner gets a new peer ID while the same pawn is down.
    room.leave(2)?;
    let owner = room.join(link)?;
    room.step(20)?;
    let world = &room.peer(owner)?.game().world;
    assert_eq!(world.first::<Owner>().unwrap().1.0, owner);
    assert!(world.first::<Doll>().unwrap().1.sampled());
    assert!(world.first::<Character>().is_none() && room.stats(owner)?.prediction.predicted.is_none());
    // Removing the animator triggers the real host teardown. The next
    // checkpoint must mount a fresh character even on this lossy link.
    room.press(1, "r")?.hold(owner, "right")?.step(30)?;
    let world = &room.peer(owner)?.game().world;
    let (root, character) = world.first::<Character>().unwrap();
    assert!(world.first::<Doll>().is_none() && world.first::<Limb>().is_none());
    assert!(room.stats(owner)?.prediction.predicted.is_some() && character.walk.x > 0.);
    assert!(world.has::<Transform>(root));
    let late = room.join(link)?;
    assert!(room.peer(late)?.game().world.first::<Doll>().is_none());
    room.check()
}

// Drive the two clocks separately so the reliable stream can overtake
// the frame being displayed, and a named part can disappear mid-fall.
struct Pair {
    _dir: tempfile::TempDir,
    host: Stage,
    root: Entity,
    actor: Entity,
    plan: Plan<Stage>,
    objects: crate::net::replicate::Objects,
    view: crate::net::replicate::Projection,
    guest: crate::Play<Stage>,
    replica: crate::net::replicate::Replica,
    display: crate::net::present::Presentation,
}

impl Pair {
    fn new() -> Result<Self> {
        let dir = prefab_files()?;
        let mut guest = crate::Play::<Stage>::in_folder(dir.path(), 5, None)?.still();
        let base = guest.host.session.base();
        let mut host = Stage { world: base.world() };
        let root = base.scenes.spawn(&mut host.world, "pawn", "first", ())?;
        host.world.with(root, Pawn).with(root, Motor { x: 0 }).with(root, Owner(2));
        let actor = figure(&host.world, root, "figure")?;
        let rig = base.library.figures_of(&host.world).doll_plan("mannequin", "move").unwrap().clone();
        Stage::fall(&mut host.world, actor, rig.limbs.len());
        host.world.get_mut::<Doll>(actor).unwrap().plan = rig.id;
        let local = guest.game().root();
        guest.game_mut().world.despawn(local);
        guest.host.session.smooth = true;
        let mut plan = Plan::<Stage>::of()?;
        plan.kinds.clear();
        plan.prefab::<Pawn>("pawn").sample::<Transform>().doll_on("figure");
        let mut objects = crate::net::replicate::Objects::default();
        objects.sync(&host, &plan)?;
        let mut replica = crate::net::replicate::Replica::default();
        replica.verify = Some(2);
        Ok(Self {
            _dir: dir,
            host,
            root,
            actor,
            plan,
            guest,
            objects,
            replica,
            view: Default::default(),
            display: Default::default(),
        })
    }

    fn set(&mut self, phase: DollPhase, x: f32) {
        let world = &mut self.host.world;
        let d = world.get_mut::<Doll>(self.actor).unwrap();
        d.phase = phase;
        let limbs = d.limbs.clone();
        for limb in limbs {
            let t = world.get_mut::<Transform>(limb).unwrap();
            t.position = Vec3::new(x, 0.25, 0.);
            t.rotation = Quat::from_axis_angle(Vec3::BACK, f64::from(x) * 0.1);
        }
        world.insert(self.actor, Transform::at(Vec3::new(x, 0., 0.)));
    }

    fn send(&mut self, tick: u64, cuts: &[Entity]) -> Result {
        let tick = Tick(tick);
        if let Some(bytes) = self.view.changes(&self.objects, &self.host, &self.plan, 2, cuts, tick)? {
            self.replica.changes(&mut self.guest.host.session, &self.plan, 2, self.view.revision, tick, &bytes)?;
            for &e in &self.replica.cuts {
                self.display.forget(e);
            }
        }
        if tick.0.is_multiple_of(3) {
            for (kind, bytes) in self.view.samples(&self.objects, &self.host, &self.plan, 2, tick)? {
                assert_eq!(kind, KIND);
                assert!(receive(&mut self.replica.dolls, tick, &bytes)?);
            }
        }
        Ok(())
    }

    fn begin(&mut self) {
        let session = &mut self.guest.host.session;
        session.places.keep(Some(&session.state.game.world));
        self.replica.cuts.clear();
    }

    fn show(&mut self, at: u64) {
        let session = &mut self.guest.host.session;
        self.display.show(session, &self.plan, &self.replica, None, Tick(at + 6), 0);
        session.presented(Tick(at + 6));
    }

    fn copied(&self) -> Entity {
        figure(&self.guest.game().world, self.guest.game().root(), "figure").unwrap()
    }

    fn hip(&self) -> (String, usize) {
        let lib = self.guest.host.session.base().library.figures();
        let index = lib.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
        (lib.rig("mannequin").unwrap().skeleton.bones[index].name.clone(), index)
    }
}

#[test]
fn a_lost_child_or_animator_clears_the_old_binding_and_allows_a_fresh_join() -> Result {
    use crate::net::replicate::{Projection, Replica};
    for despawn in [false, true] {
        let mut pair = Pair::new()?;
        pair.send(1, &[])?;
        let copy = pair.copied();
        assert!(pair.guest.game().world.has::<Doll>(copy));
        assert!(pair.plan.checkpoint(&pair.host, 2, &pair.view.names, Tick(1), pair.view.revision, 2)?.is_none());
        if despawn {
            pair.host.world.despawn(pair.actor);
        } else {
            pair.host.world.remove::<Animator>(pair.actor);
            pair.host.world.remove::<Doll>(pair.actor);
        }
        pair.send(2, &[])?;
        assert!(pair.replica.dolls.is_empty() && !pair.guest.game().world.has::<Doll>(copy));
        assert!(pair.plan.checkpoint(&pair.host, 2, &pair.view.names, Tick(2), pair.view.revision, 2)?.is_some());
        let mut view = Projection::default();
        let mut next = Replica::default();
        next.verify = Some(3);
        let ops = view.changes(&pair.objects, &pair.host, &pair.plan, 3, &[], Tick(3))?.unwrap();
        next.changes(&mut pair.guest.host.session, &pair.plan, 3, view.revision, Tick(3), &ops)?;
        assert_eq!(next.local.len(), 1);
        assert!(next.dolls.is_empty());
        assert!(pair.guest.game().world.first::<Doll>().is_none());
    }
    Ok(())
}

#[test]
fn an_active_root_prefab_requires_the_matching_animator_before_commit() -> Result {
    let mut pair = Pair::new()?;
    pair.plan.kinds.clear();
    pair.plan.prefab::<Pawn>("pawn").sample::<Transform>().doll();
    let world = &mut pair.host.world;
    let d = world.get::<Doll>(pair.actor).unwrap();
    let (id, n) = (d.plan, d.limbs.len());
    Stage::fall(world, pair.root, n);
    world.insert(pair.root, Animator::with_graph("mannequin", "move"));
    world.get_mut::<Doll>(pair.root).unwrap().plan = id;
    let error = pair.send(1, &[]).unwrap_err();
    assert!(error.to_string().contains("animator"));
    assert!(pair.replica.local.is_empty() && pair.guest.game().world.is_empty());
    Ok(())
}

#[test]
fn an_independent_figure_never_moves_its_sibling_and_sleep_preserves_root_edits() -> Result {
    let mut pair = Pair::new()?;
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    let root = pair.guest.game().root();
    let copy = pair.copied();
    let sibling = figure(&pair.guest.game().world, root, "other")?;
    let before = pair.guest.game().world.global(sibling);
    pair.set(DollPhase::Falling, 3.);
    pair.send(3, &[])?;
    pair.show(3);
    let world = &pair.guest.game().world;
    assert_eq!(world.global(sibling), before);
    assert_eq!(world.global(root).origin, Vec3::ZERO);
    assert!((world.global(copy).origin.x - 3.).abs() < 1e-5);
    pair.set(DollPhase::Lying, 4.);
    pair.send(4, &[])?;
    pair.show(4);
    let place = Transform::at(Vec3::BACK).turned(Vec3::UP, 40.).scaled(Vec3::new(1., 1.2, 1.));
    pair.host.world.insert(pair.root, place);
    pair.send(5, &[])?;
    pair.show(5);
    assert_eq!(pair.guest.game().world.get::<Transform>(root), Some(&place));
    assert_eq!(pair.guest.game().world.global(copy), pair.host.world.global(pair.actor));
    pair.host.world.remove::<Transform>(pair.root);
    pair.send(6, &[])?;
    pair.show(6);
    assert!(!pair.guest.game().world.has::<Transform>(root));
    assert_eq!(pair.guest.game().world.global(sibling), before);
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn changing_the_carrier_rebinds_the_child_without_guest_physics() -> Result {
    use crate::physics::Character;
    let mut pair = Pair::new()?;
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    let root = pair.guest.game().root();
    let copy = pair.copied();
    pair.host.world.insert(pair.root, Character::default());
    for t in [2, 3] {
        pair.set(DollPhase::Falling, t as f32);
        pair.host.world.insert(pair.actor, Transform::default());
        pair.host.world.insert(pair.root, Transform::at(Vec3::RIGHT * t as f64));
        pair.send(t, &[])?;
        pair.show(t);
    }
    let world = &pair.guest.game().world;
    assert!(!world.has::<Character>(root));
    assert_eq!(world.global(root).origin, Vec3::RIGHT * 3.);
    assert_eq!(world.get::<Transform>(copy), Some(&Transform::default()));
    pair.host.world.remove::<Character>(pair.root);
    pair.host.world.insert(pair.root, Transform::default());
    for t in [4, 6] {
        pair.set(DollPhase::Falling, t as f32);
        pair.send(t, &[])?;
        pair.show(t);
    }
    let world = &pair.guest.game().world;
    assert_eq!(world.global(root).origin, Vec3::ZERO);
    assert_eq!(world.global(copy).origin, Vec3::RIGHT * 6.);
    Ok(())
}

#[cfg(feature = "physics")]
#[test]
fn the_head_and_wrists_match_across_unmapped_bones_with_local_playback() -> Result {
    use crate::physics::Joint;
    use agentengine_animation::{Library, animate, attach_to_bone, mannequin};

    let mut library = Library::with_mannequin();
    let graph = "[parameters]\nspeed = 0.0\n[states.rest]\nclip = 'idle'\n\
        [states.swing]\nclip = 'run'\nlayer = 'arm'\n\
        [layers.arm]\nmask = 'upper_arm.l'\nstart = 'swing'\nweight = 'speed'\n[doll]";
    library.add_graph("move", "move.toml", graph).unwrap();
    // Use a small explicit mapping. Automatic fitting can combine a hand
    // with its forearm, while leave_out excludes the entire subtree.
    let mut plan = library.make_doll_plan("mannequin", "move", mannequin())?;
    let skeleton = &library.rig("mannequin").unwrap().skeleton;
    let names = ["hips", "head", "hand.l", "hand.r"];
    let bones = names.map(|name| skeleton.find(name).unwrap());
    let forearm = skeleton.find("forearm.l").unwrap();
    assert!(bones.is_sorted());
    assert!(!bones.contains(&forearm) && skeleton.is_below(bones[2], forearm));
    plan.limbs.truncate(bones.len());
    assert_eq!(plan.limbs.len(), bones.len());
    for (i, limb) in plan.limbs.iter_mut().enumerate() {
        limb.bone = bones[i];
        limb.parent = (i > 0).then_some(0);
    }
    plan.apart = vec![(0, 1), (0, 2), (0, 3)];
    library.add_doll_plan("mannequin", "move", plan);
    let plan = library.doll_plan("mannequin", "move").unwrap();
    let actor = |speed: f64| {
        let mut world = World::new();
        let e = world.spawn("actor");
        let mut animator = Animator::with_graph("mannequin", "move");
        animator.set("speed", speed);
        world.with(e, animator).with(e, Transform::default());
        for _ in 0..9 {
            animate(&mut world, &library, Tick::DT);
        }
        (world, e)
    };
    let (mut host, root) = actor(1.);
    let (mut guest, copy) = actor(0.);
    let before = guest.get::<Animator>(copy).unwrap().clone();
    let arm = library.body_pose(&guest, copy).unwrap().bones[forearm];
    assert_ne!(arm, library.body_pose(&host, root).unwrap().bones[forearm]);
    let cuff = guest.spawn("cuff");
    attach_to_bone(&mut guest, cuff, copy, "forearm.l")?;
    Stage::fall(&mut host, root, bones.len());
    let doll = host.get_mut::<Doll>(root).unwrap();
    doll.plan = plan.id;
    let limbs = doll.limbs.clone();
    let offsets = [Vec3::ZERO, Vec3::UP * 0.625, Vec3::LEFT * 0.5, Vec3::RIGHT * 0.5];
    for (i, &limb) in limbs.iter().enumerate() {
        host.insert(limb, Transform::at(Vec3::UP + offsets[i]));
        if i > 0 {
            host.insert(limb, Joint { to: Some(limbs[0]), to_anchor: Some(offsets[i]), ..Joint::default() });
        }
    }
    let initial = encode_pose(&host, root, "", false)?;
    assert_eq!(initial.len(), 50);
    decode_pose(&initial, "", false)?(&mut guest, copy, &BTreeMap::new())?;
    library.follow_sampled(&mut guest, &[copy]);
    let at_start = guest.global(cuff).origin;
    assert_eq!(library.pose(&guest, copy).unwrap().bones[forearm], arm);
    let network = Plan::<Stage>::of()?;
    let kind = &network.kinds[0];
    let mut track = Track::new(Anchor::of(&guest, copy, kind, Tick(1))?.unwrap(), &guest)?;
    host.get_mut::<Doll>(root).unwrap().phase = DollPhase::Lying;
    let hips = Vec3::new(0.25, 0.4, -1.);
    host.insert(root, Transform::at(Vec3::new(hips.x, 0., hips.z)));
    let turn = Quat::from_axis_angle(Vec3::UP, 0.29);
    for (i, &limb) in limbs.iter().enumerate() {
        let t = host.get_mut::<Transform>(limb).unwrap();
        t.position = hips + turn * offsets[i];
        t.rotation = turn * Quat::from_axis_angle(Vec3::RIGHT, i as f64 * 0.31);
    }
    let tick = Tick(6);
    let mut rest = Vec::new();
    Anchor::of(&host, root, kind, tick)?.unwrap().write_rest(&host, &mut rest)?;
    assert_eq!(rest.len(), 40);
    track.rest(&Anchor::of(&guest, copy, kind, tick)?.unwrap(), &mut rest.as_slice(), true)?;
    track.show(&mut guest, tick);
    library.follow_sampled(&mut guest, &[copy]);
    assert_eq!(guest.get::<Animator>(copy), Some(&before));
    assert_eq!(library.pose(&guest, copy).unwrap().bones[forearm], arm);
    let local = library.bone(&guest, copy, "forearm.l").unwrap();
    assert!(guest.global(cuff).origin.distance_to(at_start) > 0.5);
    assert!(guest.global(cuff).origin.distance_to(local.origin) < 1e-5);
    assert!(guest.global(cuff).basis.get_rotation_quaternion().angle_to(local.basis.get_rotation_quaternion()) < 0.002);

    let (mut late, joined) = actor(0.5);
    late.insert(joined, *host.get::<Transform>(root).unwrap());
    let baseline = encode_pose(&host, root, "", false)?;
    assert_eq!(baseline.len(), initial.len());
    decode_pose(&baseline, "", false)?(&mut late, joined, &BTreeMap::new())?;
    for (peer, world, e) in [("current", &guest, copy), ("late", &late, joined)] {
        assert!(world.first::<Limb>().is_none());
        for name in names {
            let a = library.bone(&host, root, name).unwrap();
            let b = library.bone(world, e, name).unwrap();
            let angle = a.basis.get_rotation_quaternion().angle_to(b.basis.get_rotation_quaternion()).to_degrees();
            let distance = a.origin.distance_to(b.origin);
            assert!(angle < 1. && distance < 0.003, "{name} differs by {angle} degrees and {distance} m");
            eprintln!("{peer} guest mapped {name} with local arm playback, {angle} degrees, {distance} m");
        }
    }
    Ok(())
}

fn gear(world: &mut World, actor: Entity, bone: &str) -> Result<[Entity; 2]> {
    use agentengine_animation::{Spans, attach_to_bone};
    let item = world.spawn_unnamed();
    attach_to_bone(world, item, actor, bone)?;
    let line = world.spawn_unnamed();
    world.attach(line, Some(actor))?;
    world.insert(line, Spans { bone: bone.to_owned(), to: Vec3::RIGHT, ..Spans::default() });
    for e in [item, line] {
        world.insert(e, Transform::at(Vec3::LEFT));
    }
    Ok([item, line])
}

#[test]
fn attachments_and_spans_return_to_the_clip_once_on_release() -> Result {
    for (rising, lost_child) in [(true, false), (false, false), (false, true)] {
        let mut pair = Pair::new()?;
        pair.set(DollPhase::Falling, 3.);
        pair.send(1, &[])?;
        let actor = pair.copied();
        let (bone, index) = pair.hip();
        let world = &mut pair.guest.game_mut().world;
        let [item, line] = gear(world, actor, &bone)?;
        let animator = world.get::<Animator>(actor).unwrap().clone();
        let other = world.spawn_unnamed();
        world.with(other, animator.clone()).with(other, Transform::default());
        let unrelated = gear(world, other, &bone)?;
        pair.show(1);
        let fallen = pair.guest.game().world.global(item).origin;
        assert!(fallen.distance_to(Vec3::new(3., 0.25, 0.)) < 1e-4);
        if lost_child {
            pair.host.world.despawn(pair.actor);
        } else if rising {
            pair.host.world.get_mut::<Doll>(pair.actor).unwrap().phase = DollPhase::Rising;
        } else {
            pair.host.world.remove::<Doll>(pair.actor);
        }
        pair.begin();
        pair.send(2, &[])?;
        pair.show(2);
        let world = &pair.guest.game().world;
        assert_eq!(world.get::<Animator>(actor), Some(&animator));
        assert!(world.first::<Doll>().is_none());
        let animated = {
            let lib = pair.guest.host.session.base().library.figures();
            let pose = lib.pose(world, actor).unwrap();
            let here = pose.places(&lib.rig("mannequin").unwrap().skeleton)[index];
            (world.global(actor) * here).origin
        };
        assert!(animated.distance_to(fallen) > 0.1);
        for e in [item, line] {
            assert!(world.global(e).origin.distance_to(animated) < 1e-4);
        }
        for e in unrelated {
            assert_eq!(world.get::<Transform>(e), Some(&Transform::at(Vec3::LEFT)));
        }
        for e in [item, line] {
            pair.guest.game_mut().world.insert(e, Transform::at(Vec3::LEFT));
        }
        pair.begin();
        pair.show(3);
        for e in [item, line] {
            assert_eq!(pair.guest.game().world.get::<Transform>(e), Some(&Transform::at(Vec3::LEFT)));
        }
    }
    Ok(())
}

#[test]
fn two_guests_follow_their_own_last_pose_without_touching_unrelated_or_reused_gear() -> Result {
    let mut a = Pair::new()?;
    let mut b = Pair::new()?;
    // This prefab has no peer-private fields. Deliver the same ordered
    // transaction to two independent replica worlds and presentation clocks.
    let control = |a: &mut Pair, b: &mut Pair, tick: Tick| -> Result {
        let bytes = a.view.changes(&a.objects, &a.host, &a.plan, 2, &[], tick)?.unwrap();
        let revision = a.view.revision;
        for (id, peer) in [(2, a), (3, b)] {
            peer.replica.verify = Some(id);
            peer.replica.changes(&mut peer.guest.host.session, &peer.plan, id, revision, tick, &bytes)?;
            for &e in &peer.replica.cuts {
                peer.display.forget(e);
            }
        }
        Ok(())
    };
    a.set(DollPhase::Falling, 1.);
    control(&mut a, &mut b, Tick(1))?;
    let (bone, _) = a.hip();
    let equip = |peer: &mut Pair| -> Result<_> {
        let actor = peer.copied();
        let world = &mut peer.guest.game_mut().world;
        let own = gear(world, actor, &bone)?;
        let other = world.spawn_unnamed();
        world.with(other, Animator::with_graph("mannequin", "move")).with(other, Transform::default());
        let unrelated = gear(world, other, &bone)?;
        peer.show(1);
        peer.begin();
        for e in own {
            peer.guest.game_mut().world.insert(e, Transform::at(Vec3::UP));
        }
        Ok((actor, own, unrelated))
    };
    let first = equip(&mut a)?;
    let second = equip(&mut b)?;
    a.set(DollPhase::Falling, 4.);
    a.send(3, &[])?; // The second guest lost this pose.
    for (peer, (_, own, unrelated), x) in [(&mut a, first, 4.), (&mut b, second, 1.)] {
        peer.show(3);
        let world = &peer.guest.game().world;
        for e in own {
            assert!(world.global(e).origin.distance_to(Vec3::new(x, 0.25, 0.)) < 1e-4);
        }
        for e in unrelated {
            assert_eq!(world.get::<Transform>(e), Some(&Transform::at(Vec3::LEFT)));
        }
        peer.begin();
    }
    a.host.world.despawn(a.root);
    a.objects.sync(&a.host, &a.plan)?;
    control(&mut a, &mut b, Tick(4))?;
    for (peer, (actor, own, unrelated)) in [(&mut a, first), (&mut b, second)] {
        let world = &mut peer.guest.game_mut().world;
        assert!(!world.contains(actor) && own.iter().all(|&e| !world.contains(e)));
        let replacement =
            (0..=actor.index()).map(|_| world.spawn_unnamed()).find(|e| e.index() == actor.index()).unwrap();
        assert_ne!(replacement, actor);
        world.with(replacement, Animator::with_graph("mannequin", "move")).with(replacement, Transform::default());
        let fresh = gear(world, replacement, &bone)?;
        peer.show(4);
        peer.show(5);
        let world = &peer.guest.game().world;
        for e in unrelated.into_iter().chain(fresh) {
            assert_eq!(world.get::<Transform>(e), Some(&Transform::at(Vec3::LEFT)));
        }
    }
    Ok(())
}

#[test]
fn rest_waits_for_the_display_tick_but_a_teleport_cuts_both_pose_histories() -> Result {
    let mut pair = Pair::new()?;
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    let copy = pair.copied();
    pair.show(1);
    pair.begin();
    pair.set(DollPhase::Falling, 3.);
    pair.send(3, &[])?;
    pair.show(3);
    pair.begin();
    pair.set(DollPhase::Lying, 6.);
    pair.send(6, &[])?;
    assert!(pair.replica.cuts.is_empty());
    assert_eq!(pair.guest.game().world.get::<Doll>(copy).unwrap().phase, DollPhase::Falling);
    let check = |pair: &Pair, start: f32, end: f32| {
        let session = &pair.guest.host.session;
        let world = &pair.guest.game().world;
        let lib = session.base().library.figures();
        let skeleton = &lib.rig("mannequin").unwrap().skeleton;
        let bone = lib.doll_plan("mannequin", "move").unwrap().limbs[0].bone;
        for weight in [0., 0.25, 0.5, 0.75, 1.] {
            let pose = session.poses.pose(copy, weight).unwrap();
            let carrier = session.places.global(world, copy, weight);
            let hip = carrier * pose.places(skeleton)[bone];
            let x = start + (end - start) * weight as f32;
            assert!((carrier.origin.x - x).abs() < 1e-4);
            assert!(hip.origin.distance_to(Vec3::new(x, 0.25, 0.)) < 1e-4);
            let turn = Quat::from_axis_angle(Vec3::BACK, f64::from(x) * 0.1);
            assert!(hip.basis.get_rotation_quaternion().angle_to(turn).to_degrees() < 1.);
        }
    };
    for t in 4..=6 {
        pair.show(t);
        check(&pair, (t - 1) as f32, t as f32);
        let phase = if t == 6 { DollPhase::Lying } else { DollPhase::Falling };
        assert_eq!(pair.guest.game().world.get::<Doll>(copy).unwrap().phase, phase);
        pair.begin();
    }
    pair.set(DollPhase::Falling, 15.);
    pair.send(8, &[pair.root])?;
    assert!(pair.replica.cuts.contains(&copy));
    pair.show(7);
    check(&pair, 15., 15.);
    Ok(())
}

#[test]
fn the_guest_reads_joint_anchors_even_in_a_build_without_physics() -> Result {
    let mut pair = Pair::new()?;
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    let copy = pair.copied();
    let host = &pair.host.world;
    let field = pair.plan.kinds[0].fields.iter().find(|f| f.when == When::Doll).unwrap();
    let count = host.get::<Doll>(pair.actor).unwrap().limbs.len();
    assert!(count > 1);
    let mut wire = (field.encode)(host, pair.root, &pair.view.names)?;
    // Emulate the joint section written by a physics host. The rest of
    // the packet is the actual reliable handover of this prefab.
    let flags = 1 + 8 + 1 + 40;
    wire[flags] |= JOINTS;
    let turns = wire.split_off(wire.len() - count * 4);
    let mut expected = Vec::new();
    for i in 1..count {
        let offset = Vec3::new(i as f32 / 128., 0.25, -0.125);
        expected.push(offset);
        pack_offset(offset)?.write(&mut wire)?;
    }
    wire.extend(turns);
    let root = pair.guest.game().root();
    let guest = &mut pair.guest.game_mut().world;
    (field.decode)(&wire)?(guest, root, &pair.replica.local)?;
    let d = guest.get::<Doll>(copy).unwrap();
    assert!(d.sampled() && !d.physical());
    assert_eq!(d.guest.as_ref().unwrap().offsets, expected);
    assert_eq!((field.encode)(guest, root, &BTreeMap::new())?, wire);
    assert!(guest.first::<Limb>().is_none());
    let mut bad = wire.clone();
    bad[flags] |= 128;
    assert!((field.decode)(&bad).is_err());
    let first = wire.len() - 4 * (2 * count - 1);
    wire[first..first + 4].fill(255);
    assert!((field.decode)(&wire).is_err());
    assert!(pack_offset(Vec3::RIGHT * 33.).is_err());
    for offset in [Vec3::RIGHT, Vec3::UP * 4., Vec3::new(18., -12., 5.)] {
        assert_eq!(unpack_offset(pack_offset(offset)?)?, offset);
    }
    Ok(())
}

#[test]
fn malformed_combined_packets_do_not_apply_partial_poses_or_relax_view_checks() -> Result {
    use crate::net::room::{Authority, Client, same_snapshot, snapshot};
    use agentengine_net::Arrival;
    let mut host = crate::Play::<Stage>::new(12)?.still();
    let mut guest = crate::Play::<Stage>::new(12)?.still();
    let local = guest.game().root();
    guest.game_mut().world.despawn(local);
    let root = host.game().root();
    Stage::fall(&mut host.game_mut().world, root, 21);
    let mut room = Authority::new(&host.host.session)?;
    room.admit(2, Tick(1))?;
    let mut client = Client::<Stage>::new(2);
    let baseline = room.outgoing(&host.host.session, 2, true)?;
    let session = &mut guest.host.session;
    client.control(session, &room.plan, &baseline.reliable[0])?;
    client.receive(session, &room.plan, &baseline.datagrams[0])?;
    host.step(3);
    let out = room.outgoing(&host.host.session, 2, false)?;
    let packet = &out.datagrams[0];
    assert_eq!(packet[1], KIND);
    let revision = client.replica.revision;
    let rebuilt = snapshot(&host.host.session, 2, revision, Arrival::default())?;
    assert!(same_snapshot(rebuilt.clone(), packet)?);
    for at in [0, 2, 12, packet.len() - 1] {
        let mut other = packet.clone();
        other[at] ^= 1;
        assert!(!same_snapshot(rebuilt.clone(), &other)?);
    }
    let len = usize::from(u16::from_le_bytes([packet[10], packet[11]]));
    let mut bad = packet.clone();
    bad[10..12].copy_from_slice(&0x7fff_u16.to_le_bytes());
    assert!(client.receive(session, &room.plan, &bad).is_err());
    let mut bad = packet.clone();
    bad[20 + len - 1] |= 128; // unused high bits for 21 turns
    assert!(client.receive(session, &room.plan, &bad).is_err());
    assert!(client.receive(session, &room.plan, &packet[..packet.len() - 1]).is_err());
    assert!(client.receive(session, &room.plan, &[packet.as_slice(), &[0]].concat()).is_err());
    assert_eq!(client.replica.dolls.values().next().unwrap().history.len(), 1);
    assert_eq!(client.confirmed, Some(Tick(0)));
    client.receive(session, &room.plan, packet)?;
    assert_eq!(client.replica.dolls.values().next().unwrap().history.len(), 2);
    assert_eq!(client.confirmed, Some(Tick(3)));
    Ok(())
}

#[test]
fn a_saturated_view_still_sends_twenty_poses_and_retries_the_terminal_frame() -> Result {
    let mut room = NetPlay::<Stage>::new(57, 2)?;
    room.press(1, "v")?.step(1)?.press(1, "f")?.step(12)?;
    let before = room.stats(2)?;
    room.step(60)?;
    let after = room.stats(2)?;
    assert_eq!(after.to_guest.sent - before.to_guest.sent, 80);
    assert_eq!(after.to_guest.bytes - before.to_guest.bytes, 60 * 1000 + 20 * 75);
    assert_eq!(after.reliable_to_guest, before.reliable_to_guest);
    let lost = Conditions { loss: 1., ..Conditions::default() };
    room.link(2, Conditions::default(), lost)?.press(1, "s")?.step(12)?;
    let waiting = room.stats(2)?;
    assert_eq!(waiting.queued_reliable_bytes, 148);
    assert_eq!(room.peer(2)?.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Falling);
    let late = room.join(Network::default())?;
    let baseline = room.peer(late)?.game().world.first::<Doll>().unwrap().1.clone();
    assert_eq!(baseline.phase, DollPhase::Lying);
    assert_eq!(baseline.kept.len(), LIMBS);
    room.link(2, Conditions::default(), Conditions::default())?.step(12)?;
    assert_eq!(room.stats(2)?.queued_reliable_bytes, 0);
    assert_eq!(room.peer(2)?.game().world.first::<Doll>().unwrap().1, &baseline);
    room.leave(late)?;
    let start = room.stats(2)?;
    room.step(60)?;
    let end = room.stats(2)?;
    assert_eq!(end.to_guest.bytes - start.to_guest.bytes, 60 * 1000);
    assert_eq!(end.reliable_to_guest, start.reliable_to_guest);
    room.check()
}

#[test]
fn only_a_full_view_can_extend_the_short_revision_window() -> Result {
    use crate::net::room::{Authority, Client};
    let mut host = crate::Play::<Stage>::new(12)?.still();
    let mut guest = crate::Play::<Stage>::new(12)?.still();
    let local = guest.game().root();
    guest.game_mut().world.despawn(local);
    let root = host.game().root();
    host.game_mut().world.spawn("full");
    Stage::fall(&mut host.game_mut().world, root, LIMBS);
    host.host.session.tick = Tick(1);
    let mut room = Authority::new(&host.host.session)?;
    room.admit(2, Tick(2))?;
    let mut client = Client::<Stage>::new(2);
    let session = &mut guest.host.session;
    let initial = room.outgoing(&host.host.session, 2, true)?;
    client.control(session, &room.plan, &initial.reliable[0])?;
    client.receive(session, &room.plan, &initial.datagrams[0])?;
    host.host.session.tick = Tick(2);
    let second = room.outgoing(&host.host.session, 2, false)?;
    host.host.session.tick = Tick(32_769);
    let a = room.outgoing(&host.host.session, 2, false)?;
    assert_eq!(a.datagrams[1].len(), 75);
    let newest = |c: &Client<Stage>| c.replica.dolls.values().next().unwrap().history.back().unwrap().tick;
    // The same valid datagram is at +32768 until the complete view of
    // tick 2 arrives. Then it is exactly at the last admissible tick.
    client.receive(session, &room.plan, &a.datagrams[1])?;
    assert_eq!(newest(&client), Tick(1));
    client.receive(session, &room.plan, &second.datagrams[0])?;
    client.receive(session, &room.plan, &a.datagrams[1])?;
    assert_eq!(newest(&client), Tick(32_769));
    assert_eq!(client.confirmed, Some(Tick(2)));
    host.host.session.tick = Tick(65_535);
    let b = room.outgoing(&host.host.session, 2, false)?;
    client.receive(session, &room.plan, &b.datagrams[1])?;
    assert_eq!(newest(&client), Tick(32_769));
    client.receive(session, &room.plan, &a.datagrams[0])?;
    client.receive(session, &room.plan, &b.datagrams[1])?;
    assert_eq!(newest(&client), Tick(65_535));
    assert_eq!(client.obsolete, 2);
    Ok(())
}

#[test]
fn structural_ticks_fence_old_residues_and_full_counters_cannot_wrap() -> Result {
    use crate::net::replicate::{Projection, Replica};
    let mut pair = Pair::new()?;
    pair.view.revision = 0x7ffe;
    pair.replica.revision = 0x7ffe;
    pair.send(1, &[])?;
    assert!(pair.replica.accepts_pose(Tick(3), 0x7fff, None));
    pair.send(4, &[pair.root])?;
    assert_eq!(pair.replica.revision, 0x8000);
    assert!(!pair.replica.accepts_pose(Tick(3), 0, None));
    assert!(!pair.replica.accepts_pose(Tick(6), 0x7fff, None));
    assert!(pair.replica.accepts_pose(Tick(6), 0, None));
    assert!(pair.send(4, &[]).is_err());
    assert!(pair.send(2, &[]).is_err());
    // A new baseline starts at revision one even on a much older host.
    let mut view = Projection::default();
    let mut fresh = Replica::default();
    let tick = Tick(70_000);
    let ops = view.changes(&pair.objects, &pair.host, &pair.plan, 3, &[], tick)?.unwrap();
    assert_eq!(view.revision, 1);
    fresh.changes(&mut pair.guest.host.session, &pair.plan, 3, 1, tick, &ops)?;
    assert!(!fresh.accepts_pose(Tick(69_999), 1, Some(tick)));
    assert!(fresh.accepts_pose(Tick(70_002), 1, Some(tick)));
    pair.view.revision = u64::MAX;
    assert!(pair.send(8, &[pair.root]).is_err());
    assert_eq!(pair.view.revision, u64::MAX);
    let mut overflow = Replica::default();
    overflow.revision = u64::MAX;
    assert!(overflow.changes(&mut pair.guest.host.session, &pair.plan, 3, 0, tick, &ops).is_err());
    assert!(overflow.dolls.is_empty() && overflow.local.is_empty());
    assert_eq!(overflow.revision, u64::MAX);
    Ok(())
}

#[test]
fn a_truncated_rest_cannot_advance_the_track_or_its_revision() -> Result {
    let mut pair = Pair::new()?;
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    pair.set(DollPhase::Lying, 3.);
    let revision = pair.replica.revision;
    let tick = Tick(3);
    let ops = pair.view.changes(&pair.objects, &pair.host, &pair.plan, 2, &[], tick)?.unwrap();
    let id = pair.view.names[&pair.root];
    let figure = pair.copied();
    let session = &mut pair.guest.host.session;
    let animator = session.state.game.world.remove::<Animator>(figure).unwrap();
    assert!(pair.replica.changes(session, &pair.plan, 2, revision + 1, tick, &ops).is_err());
    session.state.game.world.insert(figure, animator);
    for at in [0, 8, 9, 12, 32, ops.len() - 2, ops.len() - 1] {
        assert!(pair.replica.changes(session, &pair.plan, 2, revision + 1, tick, &ops[..at]).is_err());
    }
    let mut bad = ops.clone();
    bad[9..13].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(pair.replica.changes(session, &pair.plan, 2, revision + 1, tick, &bad).is_err());
    let mut bad = ops.clone();
    bad[33..37].fill(255);
    assert!(pair.replica.changes(session, &pair.plan, 2, revision + 1, tick, &bad).is_err());
    assert_eq!(pair.replica.revision, revision);
    assert_eq!(pair.replica.dolls[&id].history.len(), 1);
    pair.replica.changes(session, &pair.plan, 2, revision + 1, tick, &ops)?;
    assert_eq!(pair.replica.dolls[&id].history.len(), 2);
    assert!(pair.replica.changes(session, &pair.plan, 2, revision + 2, Tick(6), &ops).is_err());
    assert_eq!(pair.replica.revision, revision + 1);
    Ok(())
}

#[test]
fn rest_carries_other_changes_and_samples_in_the_same_transaction() -> Result {
    let mut pair = Pair::new()?;
    pair.plan.kinds[0].sample::<Motor>().on_change::<Caption>();
    pair.set(DollPhase::Falling, 1.);
    pair.send(1, &[])?;
    let root = pair.guest.game().root();
    let id = pair.view.names[&pair.root];
    assert!(!pair.guest.game().world.has::<Caption>(root));
    pair.set(DollPhase::Lying, 2.);
    pair.host.world.get_mut::<Motor>(pair.root).unwrap().x = 20;
    pair.host.world.insert(pair.root, Caption { tick: 2 });
    pair.send(2, &[])?;
    assert_eq!(pair.guest.game().world.get::<Motor>(root).unwrap().x, 20);
    assert_eq!(pair.guest.game().world.get::<Caption>(root).unwrap().tick, 2);
    assert_eq!(pair.replica.last[&id], Tick(2));
    assert_eq!(pair.replica.dolls[&id].history.len(), 2);
    pair.show(2);
    assert_eq!(pair.guest.game().world.first::<Doll>().unwrap().1.phase, DollPhase::Lying);
    Ok(())
}

#[test]
fn the_ordinary_view_keeps_its_full_revision_and_arrival_bytes() -> Result {
    use crate::net::room::{Authority, same_snapshot};
    use agentengine_net::{Arrival, SNAPSHOT, encode};
    let mut host = crate::Play::<Stage>::new(9)?.still();
    let mut room = Authority::new(&host.host.session)?;
    room.admit(2, Tick(1))?;
    let mut ordinary = encode(SNAPSHOT, Tick(0), &1_u64)?;
    Arrival::default().write(&mut ordinary)?;
    let before = room.outgoing(&host.host.session, 2, true)?;
    assert_eq!(before.datagrams[0], ordinary);
    assert!(same_snapshot(ordinary.clone(), &before.datagrams[0])?);
    assert_eq!(before.datagrams[1][1], crate::net::motion::OWNER);
    let root = host.game().root();
    Stage::fall(&mut host.game_mut().world, root, LIMBS);
    host.game_mut().world.spawn("full");
    host.host.session.tick = Tick(3);
    let entering = room.outgoing(&host.host.session, 2, false)?;
    assert_eq!(entering.datagrams.len(), 1);
    host.host.session.tick = Tick(6);
    let moving = room.outgoing(&host.host.session, 2, false)?;
    assert_eq!(moving.datagrams.len(), 2);
    let mut full = encode(SNAPSHOT, Tick(6), &2_u64)?;
    Arrival::default().write(&mut full)?;
    View(true).write(&mut full)?;
    assert_eq!(moving.datagrams[0], full);
    assert_eq!(moving.datagrams[1][1], KIND);
    assert_eq!(&moving.datagrams[1][10..12], &0x8002_u16.to_le_bytes());
    Ok(())
}
