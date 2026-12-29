use crate::{
    Controls, Game, Settings, Start, Step,
    net::{Conditions, Multiplayer, NetPlay, Network, PeerId},
    voice::{File, Mic, RATE, Tone},
};
use agentengine_core::Result;
use agentengine_reflect::Reflect;

/// The only control this game ever samples is a byte. No scene or guest
/// data is needed for plain chat.
macro_rules! meter {
    ($name:ident, $title:literal, $open:literal) => {
        #[derive(Clone, Default, Reflect)]
        pub(in crate::net) struct $name {
            level: u8,
        }

        impl Game for $name {
            const NAME: &str = $title;
            type Command = u8;
            fn settings(settings: &mut Settings) {
                settings.voice.on = true;
                settings.voice.open = $open;
                settings.voice.mic_axis = true;
                settings.voice.from = Some(|| Ok(Box::new(Tone::new(242., 0.6)?)));
            }
            fn new(_: &mut Start) -> Result<Self> {
                Ok(Self::default())
            }
            fn step(&mut self, step: &mut Step<u8>) {
                self.level = step.commands.iter().copied().max().unwrap_or_default();
            }
        }
        impl Multiplayer for $name {
            type Input = u8;
            type View = u8;
            fn input(&self, _: PeerId, controls: &Controls) -> u8 {
                let scaled = 255. * controls.axis("mic");
                assert!((scaled.round() - scaled).abs() < 0.0001);
                scaled.round() as u8
            }
            fn command(_: PeerId, level: u8) -> u8 {
                level
            }
            fn view_for(&self, _: PeerId) -> u8 {
                self.level
            }
            fn apply(&mut self, _: PeerId, level: u8) -> Result {
                self.level = level;
                Ok(())
            }
        }
    };
}
meter!(Meter, "meter", false);
meter!(Automatic, "automatic", true);

pub(in crate::net) fn wav(hz: f32) -> Result<Box<dyn Mic>> {
    let mut samples = vec![0.; RATE as usize * 4];
    Tone::new(hz, 0.6)?.read(&mut samples)?;
    let pcm: Vec<_> = samples.into_iter().map(|s| (s * 32767.) as i16).collect();
    Ok(Box::new(File::wav(&crate::sound::wav(RATE, &pcm))?))
}

fn silent(room: &NetPlay<Meter>, listener: PeerId, speaker: PeerId) -> Result {
    let heard = room.heard(listener, speaker)?;
    assert_eq!((heard.ms, heard.forwarded, heard.packets, heard.level), (200, 0, 0, 0.), "{heard:?}");
    assert!(!room.hears(listener, speaker)?);
    Ok(())
}

#[test]
fn two_wavs_cross_separate_seeded_links_and_replay_only_the_level_byte() -> Result {
    for loss in [0.05, 0.12] {
        let leg = Conditions { delay_ms: 80, jitter_ms: 80, loss, duplicate: 0. };
        let mut room = NetPlay::<Meter>::with(741, 3, Network { to_host: leg, to_guest: leg, lead: None })?;
        room.speak(2, wav(241.)?)?.speak(3, wav(357.)?)?;
        assert!(room.hears(2, 3).is_err());
        room.step(24)?;
        silent(&room, 2, 3)?;
        room.hold(2, "v")?.hold(3, "v")?.step(100)?;
        for (listener, speaker) in [(1, 2), (2, 3), (3, 2)] {
            let heard = room.heard(listener, speaker)?;
            assert!(heard.forwarded > 0 && heard.packets > 0 && heard.level > 0., "{heard:?}");
        }
        silent(&room, 2, 2)?;
        let loss = Conditions { loss: 1., ..leg };
        room.link(2, loss, loss)?.step(12)?.link(2, leg, leg)?.step(60)?;
        assert!(room.hears(3, 2)?);
        room.release(2, "v")?.release(3, "v")?.step(90)?;
        silent(&room, 2, 3)?;
        silent(&room, 3, 2)?;
        room.check()?;
    }
    Ok(())
}

/// Words of 400 ms in two WAVs, one each second, over links that lose and
/// reorder packets. Every time here is simulated. The usual word starts within
/// 150 ms and the usual way of a packet. One that lost its first packet, or came
/// before the jitter was known, starts within 150 ms and the longest way.
#[test]
fn words_reach_every_ear_in_time_over_links_with_loss_and_jitter() -> Result {
    const WORDS: usize = 10;
    const DELAY: usize = 80;
    const JITTER: usize = 80;
    // Listener, speaker, the block of the first word and the legs between them.
    const ROUTES: [(PeerId, PeerId, usize, usize); 3] = [(1, 2, 10, 1), (3, 2, 10, 2), (2, 3, 45, 2)];
    let words = |hz, first: usize| -> Result<Box<dyn Mic>> {
        let mut samples = vec![0.; RATE as usize * (WORDS + 1)];
        Tone::new(hz, 0.6)?.read(&mut samples)?;
        let word = |i: usize| (i / 480).checked_sub(first).is_some_and(|block| block % 100 < 40);
        let level = |i| if word(i) { 32767. } else { 100. };
        let pcm: Vec<_> = samples.iter().enumerate().map(|(i, s)| (s * level(i)) as i16).collect();
        Ok(Box::new(File::wav(&crate::sound::wav(RATE, &pcm))?))
    };
    // For each route the ms from mouth to ear and the blocks heard of each word.
    let run = |loss, seed| -> Result<[Vec<(usize, usize)>; 3]> {
        let leg = Conditions { delay_ms: DELAY as u32, jitter_ms: JITTER as u32, loss, duplicate: 0. };
        let mut room = NetPlay::<Meter>::with(seed, 3, Network { to_host: leg, to_guest: leg, lead: None })?;
        room.speak(2, words(241., 10)?)?.speak(3, words(357., 45)?)?.hold(2, "v")?.hold(3, "v")?;
        let mut levels = [const { Vec::new() }; 3];
        // Three ticks are five blocks of 10 ms.
        for _ in 0..(WORDS + 1) * 20 {
            room.step(3)?;
            for (levels, (listener, speaker, ..)) in levels.iter_mut().zip(ROUTES) {
                let window = room.blocks(listener, speaker)?;
                levels.extend_from_slice(&window[window.len() - 5..]);
            }
        }
        let mut heard = [const { Vec::new() }; 3];
        for ((heard, levels), (_, _, first, _)) in heard.iter_mut().zip(&levels).zip(ROUTES) {
            // Up to the next word, and to the end of the block where it starts.
            for second in levels[first..].chunks(100).take(WORDS) {
                let start = second.iter().position(|&level| level > 0.1).map_or(usize::MAX, |i| i * 10 + 10);
                heard.push((start, second.iter().filter(|&&level| level > 0.1).count().min(40)));
            }
        }
        Ok(heard)
    };
    for loss in [0.05, 0.12] {
        let runs: Vec<_> = std::thread::scope(|scope| {
            let threads = [0, 1, 2, 3].map(|seed| scope.spawn(move || run(loss, seed)));
            threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Result<_>>()
        })?;
        for (route, (listener, speaker, _, legs)) in ROUTES.into_iter().enumerate() {
            let mut words: Vec<_> = runs.iter().flat_map(|run| run[route].iter().copied()).collect();
            words.sort_unstable();
            let (usual, last) = (words[words.len() / 2].0, words[words.len() - 1].0);
            let blocks: usize = words.iter().map(|(_, blocks)| blocks).sum();
            let report = format!(
                "loss {loss}, {speaker} to {listener}: usually {usual} ms, at most {last} ms, {blocks} of {} blocks",
                words.len() * 40
            );
            println!("{report}");
            assert!(usual < 150 + legs * DELAY, "{report}");
            assert!(last <= 150 + legs * (DELAY + JITTER), "{report}");
            assert!(blocks * 10 >= words.len() * 40 * 9, "{report}");
            // Over one leg most of the first word is waited for, though not with every seed.
            let first: Vec<_> = runs.iter().map(|run| run[route][0].1).collect();
            assert!(legs == 2 || first.iter().all(|&blocks| blocks >= 30), "{report}, first words {first:?}");
        }
    }
    Ok(())
}

/// Three speak over a bad line. One of them loses everything for a moment, and once the game stands still.
#[test]
fn speech_returns_after_a_burst_and_never_goes_to_who_muted_or_blocked_it() -> Result {
    let line = |loss| Conditions { delay_ms: 20, jitter_ms: 80, loss, duplicate: 0. };
    for loss in [0.05, 0.12] {
        let mut room =
            NetPlay::<Meter>::with(73, 5, Network { to_host: line(loss), to_guest: line(loss), lead: None })?;
        room.speak(2, Box::new(Tone::new(241., 0.6)?))?.speak(3, Box::new(Tone::new(357., 0.6)?))?;
        room.speak(5, Box::new(Tone::new(466., 0.6)?))?.hold(5, "v")?;
        room.hold(2, "v")?.hold(3, "v")?.mute(4, 2, true)?.block(5, 3, true)?.step(60)?;
        for tick in 0..240 {
            // For 120 ms nothing arrives.
            let loss = if tick % 120 < 7 { 1. } else { loss };
            room.link(2, line(loss), line(loss))?;
            room.step(1)?;
            for (listener, speaker) in [(4, 2), (5, 3), (3, 5)] {
                silent(&room, listener, speaker)?;
            }
            // 200 ms after the burst. Over both legs the line still loses up to 23 %, and what is filled fades.
            if tick % 120 > 30 {
                for (listener, speaker) in [(1, 2), (3, 2), (5, 2), (1, 3), (4, 3)] {
                    let blocks = room.blocks(listener, speaker)?;
                    let heard = blocks.iter().filter(|&&level| level > 0.1).count();
                    assert!(heard >= 10, "loss {loss}, tick {tick}, {speaker} to {listener}: {blocks:?}");
                }
            }
        }
        // 300 ms without a tick of the game. Who speaks is still heard, and nobody else hears them.
        room.stall(18)?;
        for (listener, speaker) in [(4, 2), (5, 3), (3, 5)] {
            silent(&room, listener, speaker)?;
        }
        for (listener, speaker) in [(1, 2), (3, 2), (1, 3), (4, 3), (1, 5)] {
            let blocks = room.blocks(listener, speaker)?;
            assert!(blocks.iter().filter(|&&level| level > 0.1).count() >= 10, "{speaker} to {listener}: {blocks:?}");
        }
        room.check()?;
    }
    Ok(())
}

#[test]
fn a_nearly_silent_speaker_does_not_inherit_another_speakers_level() -> Result {
    let mut room = NetPlay::<Meter>::new(26, 3)?;
    room.speak(2, wav(255.)?)?.volume(1, 2, 1e-8)?.hold(2, "v")?.step(35)?;
    assert!(!room.hears(1, 2)?);
    room.speak(3, wav(382.)?)?.hold(3, "v")?.step(35)?;
    let quiet = room.heard(1, 2)?;
    assert!(quiet.packets > 0 && quiet.forwarded > 0 && quiet.level == 0., "{quiet:?}");
    assert!(room.hears(1, 3)? && room.hears(3, 2)?);
    room.check()
}

#[test]
fn replacing_a_speaking_source_with_silence_discards_both_links_and_only_its_meter() -> Result {
    let leg = Conditions { delay_ms: 120, jitter_ms: 80, loss: 0., duplicate: 0.1 };
    let mut room = NetPlay::<Meter>::with(481, 3, Network { to_host: leg, to_guest: leg, lead: None })?;
    room.speak(2, wav(271.)?)?.speak(3, wav(374.)?)?.hold(2, "v")?.hold(3, "v")?.step(60)?;
    assert!(room.hears(1, 2)? && room.hears(1, 3)? && room.hears(3, 2)?);
    let zero = File::wav(&crate::sound::wav(RATE, &vec![0; RATE as usize]))?;
    room.speak(2, Box::new(zero))?;
    assert!(room.heard(1, 2).is_err() && room.heard(3, 2).is_err());
    // Old packets are still in flight on both links. The other speaker
    // is audible in the same mix and must not light this speaker's meter.
    room.step(12)?;
    silent(&room, 1, 2)?;
    silent(&room, 3, 2)?;
    assert!(room.hears(1, 3)?);
    room.step(18)?;
    silent(&room, 1, 2)?;
    silent(&room, 3, 2)?;
    assert!(room.hears(1, 3)?);
    room.check()
}

#[test]
fn the_first_audible_generated_block_fits_the_processing_allowance_without_network_delay() -> Result {
    let mut room = NetPlay::<Meter>::new(17, 2)?;
    room.speak(2, wav(268.)?)?.hold(2, "v")?;
    let mut first = None;
    for tick in 1..=9 {
        room.step(1)?;
        if room.hears(1, 2)? {
            first = Some(tick);
            break;
        }
    }
    assert!(first.is_some_and(|tick| tick < 9), "no decoded signal before 150 ms, first tick {first:?}");
    assert_ne!(room.peer(1)?.game().level, 0);
    room.check()
}

#[test]
fn mute_volume_block_and_reuse_close_the_route_before_forwarding() -> Result {
    let mut room = NetPlay::<Meter>::new(5, 3)?;
    room.speak(2, wav(222.)?)?.speak(3, wav(350.)?)?.hold(2, "v")?.hold(3, "v")?.step(30)?;
    assert!(room.hears(2, 3)? && room.hears(3, 2)?);
    room.mute(3, 2, true)?.volume(3, 2, 1.5)?.step(15)?;
    silent(&room, 3, 2)?;
    assert!(room.hears(2, 3)?);
    room.mute(3, 2, false)?.step(18)?;
    assert!(room.hears(3, 2)?);
    room.volume(3, 2, 0.)?.step(15)?;
    silent(&room, 3, 2)?;
    room.volume(3, 2, 1.)?.block(3, 2, true)?.step(15)?;
    silent(&room, 3, 2)?;
    silent(&room, 2, 3)?;
    assert!(room.hears(1, 2)?);
    room.leave(2)?;
    let replacement = room.join(Network::default())?;
    assert!(room.hears(3, 2).is_err());
    room.step(20)?;
    silent(&room, 3, replacement)?;
    room.speak(replacement, wav(305.)?)?.hold(replacement, "v")?.step(30)?;
    assert!(room.hears(3, replacement)?);
    room.check()
}

#[test]
fn the_mic_axis_is_bounded_and_scriptable_without_a_source() -> Result {
    let mut room = NetPlay::<Meter>::new(12, 2)?;
    for (level, byte) in [(0.5, 128), (0.2, 51), (2., 255), (-1., 0)] {
        room.axis(1, "mic", level)?.step(1)?;
        assert_eq!(room.peer(1)?.game().level, byte);
    }
    room.check()
}

#[test]
fn unobserved_voice_changes_no_inspect_save_gameplay_packet_trace_hash_or_recording() -> Result {
    #[derive(Clone, Default, Reflect)]
    struct Quiet {
        count: u32,
    }
    impl Game for Quiet {
        const NAME: &str = "quiet";
        type Command = bool;
        fn settings(settings: &mut Settings) {
            settings.voice.on = true;
            settings.voice.from = Some(|| panic!("an in-memory room must never open the configured input"));
        }
        fn new(_: &mut Start) -> Result<Self> {
            Ok(Self::default())
        }
        fn step(&mut self, step: &mut Step<bool>) {
            self.count += step.commands.iter().filter(|&&on| on).count() as u32;
        }
    }
    impl Multiplayer for Quiet {
        type Input = bool;
        type View = u32;
        fn input(&self, _: PeerId, c: &Controls) -> bool {
            c.held("right")
        }
        fn command(_: PeerId, action: bool) -> bool {
            action
        }
        fn view_for(&self, _: PeerId) -> u32 {
            self.count
        }
        fn apply(&mut self, _: PeerId, count: u32) -> Result {
            self.count = count;
            Ok(())
        }
    }
    let run = |enabled: bool, talk: bool| -> Result<_> {
        let leg = Conditions { delay_ms: 40, jitter_ms: 35, loss: 0.12, duplicate: 0.1 };
        let mut room = NetPlay::<Quiet>::with(3701, 2, Network { to_host: leg, to_guest: leg, lead: None })?;
        if !enabled {
            for id in [1, 2] {
                room.player(id)?.host.session.settings.voice = crate::Voice::off();
            }
            assert!(room.speak(2, wav(362.)?).is_err());
        }
        room.trace(2)?.hold(2, "right")?;
        if talk {
            room.speak(2, wav(362.)?)?.hold(2, "v")?;
        }
        room.step(70)?;
        if talk {
            assert!(room.hears(1, 2)?);
        }
        // Inspect both ends while speech is audible. Use the same public
        // inspection as a game test, including the picture's sound listing.
        let mut players = Vec::new();
        for id in [1, 2] {
            let play = room.player(id)?;
            assert!(play.sounds().is_empty());
            players.push((play.inspect()?, play.save_bytes(), play.hash()));
        }
        room.check()?;
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("room.replay");
        room.record(&path)?;
        Ok((players, room.stats(2)?, room.frames().to_vec(), std::fs::read(path)?))
    };
    let ordinary = run(false, false)?;
    assert!(ordinary == run(true, false)?);
    assert!(ordinary == run(true, true)?);
    Ok(())
}

#[cfg(feature = "physics-flat")]
#[test]
fn distance_uses_the_flat_world_scale_and_missing_or_ambiguous_anchors_fail_closed() {
    use super::{Hearing, Hears, Owner};
    use agentengine_core::Vec2;
    use agentengine_physics::Physics2;
    use agentengine_world::{Entity, Transform2, World};
    #[derive(Clone, Reflect)]
    struct Map {
        world: World,
        physics: Physics2,
        source: Entity,
    }
    impl Game for Map {
        const NAME: &str = "anchors";
        type Command = ();
        fn new(_: &mut Start) -> Result<Self> {
            unreachable!()
        }
        fn step(&mut self, _: &mut Step<()>) {}
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
    }
    impl Multiplayer for Map {
        type Input = ();
        type View = ();
        fn input(&self, _: PeerId, _: &Controls) {}
        fn command(_: PeerId, _: ()) {}
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
        fn hears(&self, speaker: PeerId, _: PeerId) -> Hears {
            if speaker == 300 { Hears::At(self.source) } else { Hears::No }
        }
    }
    let mut world = World::new();
    let ear = world.spawn("ear");
    let source = world.spawn("sound");
    world.with(ear, Owner(1));
    world.with(source, Transform2::at(Vec2::new(350., 0.)));
    let mut game = Map { world, physics: Physics2::new(), source };
    game.physics.unit = 100.;
    let near = |game: &Map, range, open| Hearing::for_player(game, &[1, 300, 0, 0, 0, 0, 0, 0], 1, range, open).mask();
    let mask = |game: &Map, range| near(game, range, 0);
    assert_eq!(mask(&game, 4.), 0);
    game.world.with(ear, Transform2::at(Vec2::ZERO));
    assert_eq!(mask(&game, 4.), 2);
    assert_eq!((mask(&game, 3.5), near(&game, 3.5, 2)), (0, 0));
    // On the line an open route stays open and a closed one stays closed.
    assert_eq!((mask(&game, 3.6), near(&game, 3.6, 2)), (0, 2));
    assert_eq!(mask(&game, f32::NAN), 0);
    let other = game.world.spawn("other");
    game.world.with(other, Owner(1));
    assert_eq!(mask(&game, 4.), 0);
    game.world.remove::<Owner>(other);
    game.world.remove::<Transform2>(source);
    assert_eq!(mask(&game, 4.), 0);
    game.world.despawn(source);
    assert_eq!(mask(&game, 4.), 0);
}

pub(in crate::net) mod placement {
    use super::*;
    use crate::net::Hears;
    use agentengine_core::Vec3;
    use agentengine_world::{Entity, Transform, World};
    #[derive(Clone, Reflect)]
    pub(in crate::net) struct Places {
        world: World,
        speaker: Entity,
        listener: Entity,
        forbid: bool,
    }
    impl Game for Places {
        const NAME: &str = "places";
        type Command = u8;
        fn settings(settings: &mut Settings) {
            settings.voice.on = true;
            settings.voice.range = 6.;
            settings.voice.from = Some(|| Ok(Box::new(Tone::new(356., 0.6)?)));
        }
        fn new(start: &mut Start) -> Result<Self> {
            let mut world = start.world();
            let listener = world.spawn("listener");
            let speaker = world.spawn("speaker");
            world.with(listener, Transform::at(Vec3::ZERO));
            world.with(speaker, Transform::at(Vec3::RIGHT));
            Ok(Self { world, listener, speaker, forbid: false })
        }
        fn world(&self) -> Option<&World> {
            Some(&self.world)
        }
        fn world_mut(&mut self) -> Option<&mut World> {
            Some(&mut self.world)
        }
        fn step(&mut self, step: &mut Step<u8>) {
            let action = step.commands.iter().copied().max().unwrap_or_default();
            self.forbid = action == 3;
            if action == 2 {
                self.world.remove::<Transform>(self.speaker);
            } else {
                let distance = if action == 1 { 7. } else { 1. };
                self.world.with(self.speaker, Transform::at(Vec3::RIGHT * distance));
            }
        }
    }
    impl Multiplayer for Places {
        type Input = u8;
        type View = ();
        fn input(&self, _: PeerId, c: &Controls) -> u8 {
            if c.held("left") {
                1
            } else if c.held("right") {
                2
            } else if c.held("space") {
                3
            } else {
                0
            }
        }
        fn command(_: PeerId, command: u8) -> u8 {
            command
        }
        // The guest keeps an unobstructed local scene throughout. It cannot
        // expand the policy of the authoritative copy.
        fn view_for(&self, _: PeerId) {}
        fn apply(&mut self, _: PeerId, _: ()) -> Result {
            Ok(())
        }
        fn hears(&self, speaker: PeerId, listener: PeerId) -> Hears {
            match (speaker, listener) {
                (2, 3) if !self.forbid => Hears::At(self.speaker),
                (3, 3) => Hears::At(self.listener),
                (2, 1) => Hears::Plain,
                _ => Hears::No,
            }
        }
    }
}

#[test]
fn the_host_withholds_missing_distant_and_forbidden_speech_even_if_the_guest_wants_it() -> Result {
    for (jitter_ms, loss) in [(0, 0.), (80, 0.12)] {
        let line = Conditions { delay_ms: 0, jitter_ms, loss, duplicate: 0. };
        let mut room = NetPlay::<placement::Places>::with(9, 3, Network { to_host: line, to_guest: line, lead: None })?;
        room.speak(2, Box::new(Tone::new(356., 0.6)?))?.hold(2, "v")?.step(30)?;
        for key in ["left", "right", "space"] {
            assert!(room.hears(3, 2)?);
            room.hold(1, key)?.step(18)?;
            let heard = room.heard(3, 2)?;
            assert_eq!((heard.ms, heard.forwarded, heard.packets, heard.level), (200, 0, 0, 0.), "{key}, loss {loss}");
            assert!(room.hears(1, 2)?);
            room.release(1, key)?.step(30)?;
        }
        assert!(room.hears(3, 2)?);
        room.check()?;
    }
    Ok(())
}

#[test]
fn a_simulated_player_lowers_its_own_music_while_it_talks() -> Result {
    let mut room = NetPlay::<Meter>::with(5, 2, Network::default())?;
    room.speak(2, wav(241.)?)?.step(12)?;
    let lowered =
        |room: &NetPlay<Meter>, peer| Ok::<_, agentengine_core::Fault>(room.peer(peer)?.host.session.now.lowered.get());
    assert_eq!(lowered(&room, 2)?, None);
    room.hold(2, "v")?.step(60)?;
    let (db, by) = lowered(&room, 2)?.unwrap();
    assert!((-12.1..-11.9).contains(&db), "{db}");
    assert_eq!(by, "settings.voice.talk_duck_db");
    // Hearing somebody else is `duck_db`, which is off.
    assert!(room.hears(1, 2)?);
    assert_eq!(lowered(&room, 1)?, None);
    Ok(())
}

#[test]
fn the_headset_of_a_simulated_player_can_change_while_it_talks() -> Result {
    let mut room = NetPlay::<Meter>::with(5, 2, Network::default())?;
    room.speak(2, wav(241.)?)?.hold(2, "v")?.step(60)?;
    for headset in [true, false] {
        room.player(2)?.host.session.settings.voice.headset = headset;
        // The music takes 4 s to be back within 0.05 dB.
        room.step(300)?;
        assert_eq!(room.peer(2)?.host.session.now.lowered.get().is_none(), headset);
    }
    Ok(())
}

#[test]
fn an_open_microphone_leaves_the_music_of_a_simulated_player_alone() -> Result {
    let mut room = NetPlay::<Automatic>::with(5, 2, Network::default())?;
    room.speak(2, Box::new(super::trial::Babble::new(130.)))?.hold(2, "v")?;
    for _ in 0..30 {
        room.step(6)?;
        assert_eq!(room.peer(2)?.host.session.now.lowered.get(), None);
    }
    assert!(room.hears(1, 2)?);
    Ok(())
}
