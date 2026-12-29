//! Local authenticated endpoints with generated microphones only. The
//! fixture's settings supply Tone, and no test enumerates or opens devices.
use super::*;
use crate::net::{
    HOST, Room, Route,
    tests::live::{pair, wait},
    voice::tests::Meter,
};
use crate::voice::{Consent, RATE};
use agentengine_audio::{Controller, Mixer, Player};
use agentengine_platform::{KEY_V, KEY_Y};

type Endpoint = Room<Meter>;

fn granted<G: Multiplayer>(room: &Room<G>, peer: PeerId) -> bool {
    room.connection
        .voice()
        .is_some_and(|chat| chat.slot(peer).is_some_and(|slot| chat.current.listen & (1 << slot) != 0))
}

fn connected(host: &mut Endpoint, guest: &mut Endpoint) -> Result {
    wait(|| {
        host.step()?;
        guest.step()?;
        Ok((granted(host, guest.connection.local()) && granted(guest, HOST)).then_some(()))
    })
}

fn start<G: Multiplayer>(room: &mut Room<G>) {
    let chat = room.connection.chat().unwrap();
    let key = |code| Input::Key { code, down: true, label: code, repeat: false };
    chat.event(&key(KEY_V), false);
    assert_eq!(chat.consent(), Consent::Asking);
    assert!(chat.notice().is_some());
    chat.presented();
    assert!(chat.event(&key(KEY_Y), false));
    chat.poll(|| None);
    assert_eq!(chat.consent(), Consent::Allowed);
}

// Keep the real reader connected so the test observes the live FIFO, not
// just the worker's packet counters. No audio leaves the offline mixer.
fn hear<G: Multiplayer>(room: &Room<G>, peer: PeerId) -> Result<(Output, u8, Controller, Mixer)> {
    let chat = room.connection.voice().unwrap();
    let slot = chat.slot(peer).unwrap();
    let (mut controller, mixer) = Mixer::new(RATE);
    controller.play(Player::default(), chat.output.source(usize::from(slot)))?;
    chat.output.level(usize::from(slot), 1.);
    Ok((chat.output.clone(), slot, controller, mixer))
}

#[test]
fn ordinary_admission_needs_no_voice_profile_connection_or_packets() -> Result {
    use crate::net::tests::Line;
    let folder = tempfile::tempdir()?;
    // Both endpoints deliberately share a folder. No voice identity should
    // be needed or generated for either side of the ordinary handshake.
    let mut host = Room::<Line>::host_in(folder.path(), 7, None, Route::local(), true)?;
    let mut guest = pair(&mut host, folder.path())?;
    assert_eq!(host.connection.roster(), [HOST, 2]);
    for (room, other) in [(&mut host, 2), (&mut guest, HOST)] {
        assert!(room.connection.voice().is_none());
        assert_eq!(room.connection.speaking(other), 0.);
        assert!(room.connection.mute(other, true).is_err());
        assert!(room.connection.block(other, true).is_err());
        assert!(room.connection.volume(other, 0.).is_err());
        assert!(room.connection.microphone(None).is_err());
        let stats = room.connection.stats(other)?.route;
        assert_eq!((stats.voice_sent, stats.voice_received, stats.voice_filtered), (0, 0, 0));
    }
    assert!(!folder.path().join(".x/saves").join(crate::player::FILE).with_added_extension("voice").exists());
    Ok(())
}

#[test]
fn host_policy_changes_revoke_queued_speech_even_when_the_listener_still_requests_it() -> Result {
    use crate::net::voice::tests::placement::Places;
    let (home, a, b) = (tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Room::<Places>::host_in(home.path(), 31, None, Route::local(), true)?;
    let mut speaker = pair(&mut host, a.path())?;
    let mut listener = pair(&mut host, b.path())?;
    wait(|| {
        speaker.step()?;
        host.step()?;
        listener.step()?;
        Ok(granted(&listener, 2).then_some(()))
    })?;
    let (output, slot, _controller, mut mixer) = hear(&listener, 2)?;
    start(&mut speaker);
    // Only the host moves the source, removes it, or forbids listening.
    // No guest preference transaction changes during these round trips.
    for key in ["left", "right", "space"] {
        wait(|| {
            speaker.step()?;
            host.step()?;
            listener.step()?;
            if output.queued(slot) > 480 {
                mixer.mix(&mut [[0.; 2]; 480]);
            }
            Ok((listener.connection.speaking(2) > 0. && output.queued(slot) > 0).then_some(()))
        })?;
        host.key(key, true)?;
        wait(|| {
            speaker.step()?;
            host.step()?;
            listener.step()?;
            Ok((!granted(&listener, 2)).then_some(()))
        })?;
        assert_ne!(listener.connection.voice().unwrap().listen() & (1 << slot), 0);
        assert_eq!(listener.connection.speaking(2), 0.);
        assert_eq!(output.queued(slot), 0);
        let mut frames = [[0.; 2]; 1024];
        mixer.mix(&mut frames);
        assert!(frames.iter().all(|frame| *frame == [0.; 2]));
        // The host reads its counters at the start of a step and revokes near
        // the end. Read them again, or a packet that it forwarded in between
        // looks like one that left after the revoke.
        host.step()?;
        let before = host.connection.stats(3)?.route;
        wait(|| {
            speaker.step()?;
            host.step()?;
            listener.step()?;
            Ok((host.connection.stats(3)?.route.voice_filtered >= before.voice_filtered + 3).then_some(()))
        })?;
        assert_eq!(host.connection.stats(3)?.route.voice_sent, before.voice_sent);
        assert_eq!(output.queued(slot), 0);
        host.key(key, false)?;
    }
    wait(|| {
        speaker.step()?;
        host.step()?;
        listener.step()?;
        mixer.mix(&mut [[0.; 2]; 720]);
        Ok((listener.connection.speaking(2) > 0.).then_some(()))
    })
}

#[test]
fn a_guest_revokes_buffered_host_speech_and_the_host_stops_sending() -> Result {
    let (home, away) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 19, None, Route::local(), true)?;
    let mut guest = pair(&mut host, away.path())?;
    connected(&mut host, &mut guest)?;
    host.key("v", true)?;
    host.key("y", true)?;
    host.step()?;
    assert_eq!(host.connection.voice().unwrap().consent(), Consent::Idle);
    assert_eq!(guest.connection.voice().unwrap().consent(), Consent::Idle);
    guest.connection.chat().unwrap().duck_db = -12.;
    let (output, slot, _controller, mut mixer) = hear(&guest, HOST)?;
    output.level(usize::from(slot), 0.);
    start(&mut host);
    wait(|| {
        host.step()?;
        guest.step()?;
        let report = guest.connection.voice().unwrap().state().speakers[usize::from(slot)];
        Ok((report.decoded > 0 && output.queued(slot) > 0).then_some(()))
    })?;
    // Decoder activity alone must neither light a badge nor duck music.
    assert_eq!(guest.connection.speaking(HOST), 0.);
    assert_eq!(guest.connection.voice().unwrap().voices().peak, 0.);
    output.level(usize::from(slot), 1.);
    wait(|| {
        host.step()?;
        guest.step()?;
        mixer.mix(&mut [[0.; 2]; 720]);
        Ok((guest.connection.speaking(HOST) > 0. && guest.connection.voice().unwrap().voices().peak > 0.).then_some(()))
    })?;
    guest.connection.mute(HOST, true)?;
    assert_eq!(output.queued(slot), 0);
    assert_eq!(guest.connection.speaking(HOST), 0.);
    assert_eq!(guest.connection.voice().unwrap().voices().peak, 0.);
    let mut frames = [[0.; 2]; 1024];
    mixer.mix(&mut frames);
    assert!(frames.iter().all(|&frame| frame == [0.; 2]));
    let filtered = host.connection.stats(2)?.route.voice_filtered;
    wait(|| {
        guest.step()?;
        host.step()?;
        Ok((host.connection.stats(2)?.route.voice_filtered >= filtered + 3).then_some(()))
    })?;
    let sent = host.connection.stats(2)?.route.voice_sent;
    let received = guest.connection.stats(HOST)?.route.voice_received;
    wait(|| {
        guest.step()?;
        host.step()?;
        Ok((host.connection.stats(2)?.route.voice_filtered >= filtered + 7).then_some(()))
    })?;
    assert_eq!(host.connection.stats(2)?.route.voice_sent, sent);
    assert_eq!(guest.connection.stats(HOST)?.route.voice_received, received);
    assert_eq!(output.queued(slot), 0);
    // The first response authorizes the same mask but answers an older
    // transaction. It must not reopen the local receive gate.
    guest.connection.mute(HOST, false)?;
    guest.connection.mute(HOST, true)?;
    guest.connection.mute(HOST, false)?;
    assert!(!granted(&guest, HOST));
    connected(&mut host, &mut guest)?;
    wait(|| {
        guest.step()?;
        host.step()?;
        mixer.mix(&mut [[0.; 2]; 720]);
        Ok((guest.connection.speaking(HOST) > 0.).then_some(()))
    })?;
    guest.connection.volume(HOST, 0.)?;
    assert_eq!(guest.connection.speaking(HOST), 0.);
    assert_eq!(output.queued(slot), 0);
    assert!(guest.connection.volume(HOST, f32::NAN).is_err());
    assert!(guest.connection.block(guest.connection.local(), true).is_err());
    host.connection.leave();
    assert_eq!(host.connection.voice().unwrap().state().level, 0.);
    Ok(())
}

#[test]
fn a_block_follows_a_rejoining_identity_but_not_the_next_occupant_of_its_slot() -> Result {
    let (home, away, other) = (tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 17, None, Route::local(), true)?;
    let mut guest = pair(&mut host, away.path())?;
    connected(&mut host, &mut guest)?;
    let (output, slot, _controller, _mixer) = hear(&guest, HOST)?;
    start(&mut host);
    wait(|| {
        host.step()?;
        guest.step()?;
        Ok((output.queued(slot) > 0).then_some(()))
    })?;
    host.connection.block(2, true)?;
    assert!(!granted(&host, 2));
    wait(|| {
        host.step()?;
        guest.step()?;
        Ok((!granted(&guest, HOST)).then_some(()))
    })?;
    assert_eq!(output.queued(slot), 0);
    assert_eq!(guest.connection.speaking(HOST), 0.);
    let seat = host.connection.voice().unwrap().slot(2).unwrap();
    host.connection.remove(2)?;
    guest.close();
    let mut same = pair(&mut host, away.path())?;
    wait(|| {
        host.step()?;
        same.step()?;
        Ok(same.connection.voice().unwrap().current.local)
    })?;
    assert_eq!(same.connection.local(), 3);
    assert!(host.connection.voice().unwrap().blocked(3));
    assert!(!granted(&host, 3) && !granted(&same, HOST));
    host.connection.remove(3)?;
    same.close();
    let mut next = pair(&mut host, other.path())?;
    connected(&mut host, &mut next)?;
    let listener = host.connection.voice().unwrap();
    assert_eq!(listener.slot(4), Some(seat));
    assert!(!listener.blocked(4));
    assert_eq!(listener.slot(2), None);
    assert!(!listener.muted(4));
    assert_eq!(listener.volume(4), Some(1.));
    Ok(())
}

#[test]
fn copies_started_from_one_folder_meet_and_hear_each_other() -> Result {
    let folder = tempfile::tempdir()?;
    let mut host = Endpoint::host_in(folder.path(), 41, None, Route::local(), true)?;
    let mut first = pair(&mut host, folder.path())?;
    let mut second = pair(&mut host, folder.path())?;
    wait(|| {
        host.step()?;
        first.step()?;
        second.step()?;
        Ok((granted(&first, HOST) && granted(&second, HOST) && granted(&second, 2)).then_some(()))
    })?;
    let keys = host.connection.voice().unwrap().roster.keys;
    assert!(keys[0] != keys[1] && keys[0] != keys[2] && keys[1] != keys[2]);
    let (_a, _b, _first, mut near) = hear(&first, HOST)?;
    let (_c, _d, _second, mut far) = hear(&second, HOST)?;
    start(&mut host);
    wait(|| {
        host.step()?;
        first.step()?;
        second.step()?;
        near.mix(&mut [[0.; 2]; 720]);
        far.mix(&mut [[0.; 2]; 720]);
        Ok((first.connection.speaking(HOST) > 0. && second.connection.speaking(HOST) > 0.).then_some(()))
    })?;
    // A block names one key, though all three have the same folder. The
    // copy with a key of its own for today still writes into that list.
    second.connection.block(HOST, true)?;
    assert!(!granted(&second, HOST) && granted(&second, 2) && granted(&first, HOST));
    first.connection.block(3, true)?;
    first.close();
    second.close();
    host.close();
    let (kept, _) = Profile::open("meter", folder.path(), None)?;
    assert!(kept.contains(&keys[0]) && kept.contains(&keys[2]) && !kept.contains(&keys[1]));
    // The first copy had the key that stays.
    drop(kept);
    let again = Endpoint::host_in(folder.path(), 41, None, Route::local(), true)?;
    assert!(again.connection.voice().unwrap().roster.keys[0] == keys[0]);
    Ok(())
}

#[test]
fn a_damaged_profile_turns_off_only_the_voice_of_that_player() -> Result {
    let (home, away) = (tempfile::tempdir()?, tempfile::tempdir()?);
    for folder in [&home, &away] {
        let (profile, _) = Profile::open("meter", folder.path(), None)?;
        std::fs::write(profile.file(), [0; 31])?;
    }
    let mut host = Endpoint::host_in(home.path(), 43, None, Route::local(), true)?;
    let mut guest = pair(&mut host, away.path())?;
    for (room, other) in [(&mut host, 2), (&mut guest, HOST)] {
        let fault = room.connection.voice().unwrap().state().fault.unwrap();
        assert!(fault.cause.contains("voice profile"), "{fault}");
        assert!(room.connection.block(other, true).is_err());
        let chat = room.connection.chat().unwrap();
        chat.event(&Input::Key { code: KEY_V, down: true, label: KEY_V, repeat: false }, false);
        assert_eq!(chat.consent(), Consent::Idle);
    }
    let tick = guest.tick();
    wait(|| {
        host.step()?;
        guest.step()?;
        Ok((guest.tick().0 > tick.0 + 20).then_some(()))
    })?;
    assert!(!granted(&host, 2) && !granted(&guest, HOST));
    Ok(())
}

#[test]
fn a_stalled_device_reports_local_overrun_without_replacing_another_fault() -> Result {
    use agentengine_net::peer::Switch;
    use agentengine_voice::{Ear, FRAME};
    let folder = tempfile::tempdir()?;
    let (profile, _) = Profile::open("test", folder.path(), None)?;
    let settings = crate::Voice { on: true, ..crate::Voice::off() };
    let mut chat = Chat::new(HOST, &settings, Ok(profile), Switch::default().voice());
    // Feed the device directly so the loss counter is independent of
    // arrival jitter and the operating system's loopback scheduling.
    chat.roster = VoiceRoster { peers: [HOST, 2, 0, 0, 0, 0, 0, 0], revision: 1, ..Default::default() };
    chat.hearing.sources[1] = Some(crate::Place::Everywhere);
    chat.grant(2, 0);
    let _idle = chat.output.source(1);
    for _ in 0..10 {
        chat.output.push(1, &[0.5; FRAME]);
    }
    assert_eq!(chat.output.queued(1), 10 * FRAME);
    assert!(chat.state().fault.is_none());
    chat.output.push(1, &[-0.5; FRAME]);
    assert_eq!(chat.output.queued(1), FRAME);
    let state = chat.state();
    assert!(state.fault.unwrap().cause.contains("voice output for player 2 overflowed"));
    assert_eq!(state.speakers[1].lost, 0);
    chat.fault = Some(Fault::new("earlier problem").fix("retry"));
    assert_eq!(chat.state().fault.unwrap().cause, "earlier problem");
    chat.fault = None;
    chat.edit(2, Change::Mute(true))?;
    assert_eq!(chat.output.reading(1), (0., false));
    assert!(chat.state().fault.is_none());
    Ok(())
}

#[test]
fn a_rejected_voice_bind_keeps_the_same_revision_and_other_speech() -> Result {
    let (home, away) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 23, None, Route::local(), true)?;
    let mut talker = pair(&mut host, away.path())?;
    connected(&mut host, &mut talker)?;
    let (output, slot, _controller, mut mixer) = hear(&host, 2)?;
    start(&mut talker);
    wait(|| {
        host.step()?;
        talker.step()?;
        Ok((output.queued(slot) >= 2400).then_some(()))
    })?;
    let before = output.queued(slot);
    let revision = host.connection.voice().unwrap().roster.revision;
    let Role::Host(server) = &mut host.connection.role else { unreachable!() };
    // READY has activated the game player. Use an already bound pipe to
    // make the switch reject the bind without racing a socket close.
    let id = server.room.next();
    server.room.admit(id, server.room.tick.next())?;
    let fault = server.bind_occupied_pipe(2, id).unwrap_err();
    let after_bind = output.queued(slot);
    server.disconnect(id, &mut host.connection.events, Some(fault))?;
    let chat = host.connection.voice().unwrap();
    assert_eq!(chat.roster.revision, revision);
    assert_eq!(chat.slot(id), None);
    assert!(after_bind >= before, "the failed bind discarded speech");
    assert!(output.queued(slot) >= before, "disconnect discarded speech");
    assert!(granted(&host, 2));
    let mut frames = [[0.; 2]; 1440];
    mixer.mix(&mut frames);
    assert!(frames.iter().any(|s| s[0].abs() > 0.001));
    Ok(())
}

#[test]
fn an_unrelated_mute_preserves_playout_but_a_new_roster_requires_a_fresh_grant() -> Result {
    let (home, a, b) = (tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 17, None, Route::local(), true)?;
    let mut talker = pair(&mut host, a.path())?;
    let mut other = pair(&mut host, b.path())?;
    wait(|| {
        host.step()?;
        talker.step()?;
        other.step()?;
        Ok((granted(&host, 2) && granted(&host, 3) && granted(&other, 2)).then_some(()))
    })?;
    let (output, slot, _controller, mut mixer) = hear(&host, 2)?;
    start(&mut talker);
    wait(|| {
        host.step()?;
        talker.step()?;
        other.step()?;
        Ok((output.queued(slot) >= 2400).then_some(()))
    })?;
    let before = output.queued(slot);
    assert!(before > 0);
    host.connection.mute(3, true)?;
    assert!(granted(&host, 2));
    assert!(output.queued(slot) >= before);
    let mut frames = [[0.; 2]; 1440];
    mixer.mix(&mut frames);
    assert!(frames.iter().any(|s| s[0].abs() > 0.001));
    wait(|| Ok((host.connection.speaking(2) > 0.).then_some(())))?;
    host.connection.remove(3)?;
    other.close();
    assert!(!granted(&host, 2));
    assert_eq!(host.connection.speaking(2), 0.);
    assert_eq!(output.queued(slot), 0);
    mixer.mix(&mut frames);
    assert!(frames.iter().all(|&s| s == [0.; 2]));
    connected(&mut host, &mut talker)?;
    assert_eq!(host.connection.voice().unwrap().slot(2), Some(slot));
    wait(|| {
        host.step()?;
        talker.step()?;
        mixer.mix(&mut frames);
        Ok(frames.iter().any(|s| s[0].abs() > 0.001).then_some(()))
    })
}

/// Measure the actual silent blocks heard by a playing authority and
/// another guest while the room confirms its new membership.
#[test]
#[ignore = "measure regrant on an idle loopback connection"]
fn continuing_speech_after_a_guest_departs() -> Result {
    use crate::sound::{Ear, Speaker};
    use std::time::{Duration, Instant};
    let (home, a, b, c) = (tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 71, None, Route::local(), true)?;
    let mut talker = pair(&mut host, a.path())?;
    let mut listener = pair(&mut host, b.path())?;
    let mut leaving = pair(&mut host, c.path())?;
    wait(|| {
        host.step()?;
        talker.step()?;
        listener.step()?;
        leaving.step()?;
        Ok((granted(&host, 2) && granted(&listener, 2) && granted(&listener, 4)).then_some(()))
    })?;
    let mut ears = [Speaker::offline(), Speaker::offline()];
    start(&mut talker);
    let mut warm = [0; 2];
    let mut pending = [0; 2];
    let mut missing = [0; 2];
    let mut resumed = [None; 2];
    let mut tail = [0; 2];
    let first = Instant::now();
    for step in 0..90 {
        let due = first + Duration::from_millis(step * 10);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        if step == 30 {
            host.connection.remove(4)?;
            leaving.connection.leave();
            assert!(!granted(&host, 2));
        }
        // Tick both replicas and the host at the engine rate.
        if step * 60 / 100 != (step + 1) * 60 / 100 {
            host.step()?;
            talker.step()?;
            listener.step()?;
            if step < 30 {
                leaving.step()?;
            }
        }
        for (i, room) in [&host, &listener].into_iter().enumerate() {
            let (speaker, mixer) = &mut ears[i];
            let session = &room.host.session;
            speaker.voices(Some(room.connection.voice().unwrap().voices()));
            session.heard_from(Ear::Nowhere, |around| speaker.hear_players(around, &session.preferences()));
            let mut samples = [[0.; 2]; 480];
            mixer.mix(&mut samples);
            let heard = samples.iter().flatten().any(|s| s.abs() > 1e-4);
            if !granted(room, 2) {
                assert!(!heard, "voice while waiting for a grant at block {step}");
                pending[i] += 1;
            }
            if (20..30).contains(&step) {
                warm[i] += usize::from(heard);
            } else if step >= 30 {
                missing[i] += usize::from(!heard);
                if heard && pending[i] > 0 {
                    resumed[i].get_or_insert(step - 30);
                }
                if step >= 80 {
                    tail[i] += usize::from(heard);
                }
            }
        }
    }
    println!(
        "10 ms blocks for host and guest, warm {warm:?}, unconfirmed {pending:?}, silent in 60 {missing:?}, first regranted sound {resumed:?}, final ten {tail:?}"
    );
    assert!(warm.iter().chain(&tail).all(|&n| n >= 8));
    assert!(granted(&host, 2) && granted(&listener, 2));
    Ok(())
}

#[test]
fn a_dedicated_host_forwards_only_after_both_guests_confirm_the_current_roster() -> Result {
    let (home, a, b, c) = (tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 21, None, Route::local(), false)?;
    assert!(host.connection.voice().is_none());
    let mut first = pair(&mut host, a.path())?;
    let mut second = pair(&mut host, b.path())?;
    // The first guest did not advance through the other guest's handshake.
    assert!(!granted(&first, 3) && !granted(&second, 2));
    wait(|| {
        first.step()?;
        second.step()?;
        host.step()?;
        Ok((granted(&first, 3) && granted(&second, 2)).then_some(()))
    })?;
    let (output, slot, _controller, _mixer) = hear(&first, 3)?;
    start(&mut second);
    wait(|| {
        first.step()?;
        second.step()?;
        host.step()?;
        Ok((output.queued(slot) > 0).then_some(()))
    })?;
    // Several roster changes can be waiting by the time a stalled guest
    // starts stepping. The final occupant must start silent.
    host.connection.remove(3)?;
    second.close();
    let mut replacement = pair(&mut host, c.path())?;
    assert!(!granted(&replacement, 2));
    wait(|| {
        first.step()?;
        replacement.step()?;
        host.step()?;
        Ok((granted(&first, 4) && granted(&replacement, 2)).then_some(()))
    })?;
    assert_eq!(first.connection.voice().unwrap().slot(4), Some(slot));
    assert_eq!(output.queued(slot), 0);
    assert_eq!(first.connection.speaking(3), 0.);
    assert_eq!(first.connection.speaking(4), 0.);
    assert_eq!(first.connection.voice().unwrap().state().speakers[usize::from(slot)].received, 0);
    Ok(())
}

#[test]
fn losing_a_generated_microphone_leaves_incoming_speech_and_the_game_running() -> Result {
    struct Removed;
    impl crate::voice::Mic for Removed {
        fn read(&mut self, _: &mut [f32]) -> Result<usize> {
            Err(Fault::new("the selected input was removed").fix("choose another microphone"))
        }
    }
    let (home, away) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 9, None, Route::local(), true)?;
    let mut guest = pair(&mut host, away.path())?;
    connected(&mut host, &mut guest)?;
    let (_output, _slot, _controller, mut mixer) = hear(&guest, HOST)?;
    guest.connection.chat().unwrap().capture =
        Capture::new(&crate::Voice { on: true, from: Some(|| Ok(Box::new(Removed))), ..crate::Voice::off() });
    start(&mut guest);
    wait(|| {
        let chat = guest.connection.chat().unwrap();
        chat.poll(|| None);
        Ok((chat.consent() == Consent::Denied).then_some(()))
    })?;
    assert!(guest.connection.voice().unwrap().state().fault.unwrap().cause.contains("removed"));
    let tick = guest.tick();
    start(&mut host);
    wait(|| {
        host.step()?;
        guest.step()?;
        mixer.mix(&mut [[0.; 2]; 720]);
        Ok((guest.connection.speaking(HOST) > 0. && guest.tick() > tick).then_some(()))
    })?;
    assert_eq!(guest.connection.voice().unwrap().state().level, 0.);
    Ok(())
}

#[test]
fn a_custom_line_has_no_media_before_the_grant_or_after_a_route_failure() -> Result {
    use crate::voice::{Line, Packet, RoomLine};
    use agentengine_net::peer::Switch;
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    #[derive(Default)]
    struct Transport {
        routes: Mutex<Routes>,
        sent: Mutex<Vec<(u8, u8)>>,
        fail: AtomicBool,
    }
    impl RoomLine for Transport {
        fn routes(&self, routes: Routes) -> Result {
            if self.fail.swap(false, Ordering::SeqCst) {
                return Err(Fault::new("cannot change recipients").fix("reconnect the custom transport"));
            }
            *self.routes.lock().unwrap() = routes;
            Ok(())
        }
    }
    impl Line for Transport {
        fn send(&self, packet: &Packet) -> bool {
            let audience = self.routes.lock().unwrap().audience;
            self.sent.lock().unwrap().push((packet.speaker, audience));
            true
        }
        fn next(&self) -> Option<Packet> {
            None
        }
        fn loss(&self) -> f32 {
            0.
        }
    }
    let line = Arc::new(Transport::default());
    let settings = crate::Voice { on: true, ..crate::Voice::off() }.with_line(line.clone());
    let folder = tempfile::tempdir()?;
    let (profile, _) = Profile::open("test", folder.path(), None)?;
    let mut chat = Chat::new(520, &settings, Ok(profile), Switch::default().voice());
    let packet = Packet { speaker: 0, number: 1, level: 2, last: false, data: vec![3] };
    chat.install(VoiceRoster { peers: [1, 0, 0, 0, 0, 0, 520, 300], revision: 14, ..Default::default() });
    assert!(!chat.media.send(&packet));
    chat.grant(0, 128);
    wait(|| Ok(chat.media.send(&packet).then_some(())))?;
    assert_eq!(*line.sent.lock().unwrap(), vec![(6, 128)]);
    assert_eq!(line.routes.lock().unwrap().peers[7], 300);
    chat.restrict(0, 0);
    assert!(!chat.media.send(&packet));
    line.fail.store(true, Ordering::SeqCst);
    chat.grant(0, 1);
    assert!(chat.state().fault.is_some());
    assert_eq!(*line.routes.lock().unwrap(), Routes::default());
    assert!(!chat.media.send(&packet));
    Ok(())
}

/// The same path as below in simulated time: the steps of both workers, the
/// routes and the PCM queues, without a thread, a socket or a clock.
#[test]
fn speech_goes_on_through_a_300_ms_hitch_of_both_games() -> Result {
    use crate::net::voice::tests::wav;
    use crate::voice::{Line, Listener, Packet, RoomLine, Talker};
    use agentengine_net::peer::Switch;
    use std::{collections::VecDeque, sync::Mutex};
    type Queue = Arc<Mutex<VecDeque<Packet>>>;
    struct Wire {
        out: Queue,
        back: Queue,
    }
    impl RoomLine for Wire {
        fn routes(&self, _: Routes) -> Result {
            Ok(())
        }
    }
    impl Line for Wire {
        fn send(&self, packet: &Packet) -> bool {
            self.out.lock().unwrap().push_back(packet.clone());
            true
        }
        fn next(&self) -> Option<Packet> {
            self.back.lock().unwrap().pop_front()
        }
        fn loss(&self) -> f32 {
            0.
        }
    }
    let folder = tempfile::tempdir()?;
    let roster = VoiceRoster { peers: [HOST, 2, 0, 0, 0, 0, 0, 0], revision: 1, ..Default::default() };
    let wires = [Queue::default(), Queue::default()];
    let mut ends = Vec::new();
    for slot in 0..2 {
        let line = Arc::new(Wire { out: wires[slot].clone(), back: wires[1 - slot].clone() });
        let settings = crate::Voice { on: true, ..crate::Voice::off() }.with_line(line);
        let (profile, _) = Profile::open("test", &folder.path().join(slot.to_string()), None)?;
        let mut chat = Chat::new(roster.peers[slot], &settings, Ok(profile), Switch::default().voice());
        chat.install(roster);
        let other = 1 - slot;
        chat.hearing = Hearing::for_player(&Meter::default(), &roster.peers, roster.peers[slot], settings.range);
        chat.grant(1 << other, 1 << other);
        assert_eq!(chat.current.listen, 1 << other);
        // The test takes the steps of the worker from here on.
        chat.worker = None;
        let (mut controller, mixer) = Mixer::new(RATE);
        controller.play(Player::default(), chat.output.source(other))?;
        chat.output.level(other, 1.);
        let talker = Talker::new(wav(266. + 131. * slot as f32)?, None, How::default())?;
        ends.push((chat, Listener::new(), talker, controller, mixer));
    }
    // Nothing below calls the game, the room or the controls of the voice.
    let mut heard = [[false; 30]; 2];
    for step in 0..30 {
        for ((chat, listener, talker, _, mixer), heard) in ends.iter_mut().zip(&mut heard) {
            listener.step(&*chat.media, &mut chat.output);
            talker.step(true, &*chat.media)?;
            let mut frames = [[0.; 2]; 480];
            mixer.mix(&mut frames);
            heard[step] = frames.iter().any(|frame| frame[0].abs() > 0.0001);
        }
    }
    for heard in heard {
        let first = heard.iter().position(|&heard| heard).unwrap();
        assert!(first < 14, "{heard:?}");
        assert!(heard[first..].iter().all(|&heard| heard), "{heard:?}");
    }
    Ok(())
}

/// Quiet-turn measurement. The reader below takes the place of the audio
/// callback. Neither the host nor the guest advances a single game tick.
#[test]
#[ignore = "measure generated speech on an idle loopback connection"]
fn two_live_workers_keep_speaking_through_a_300_ms_game_hitch() -> Result {
    use crate::net::voice::tests::wav;
    use crate::voice::Mic;
    use std::{
        sync::OnceLock,
        time::{Duration, Instant},
    };
    struct Marked {
        source: Box<dyn Mic>,
        first: Arc<OnceLock<Instant>>,
    }
    impl Mic for Marked {
        fn read(&mut self, mono: &mut [f32]) -> Result<usize> {
            self.first.get_or_init(Instant::now);
            self.source.read(mono)
        }
    }
    let (home, away) = (tempfile::tempdir()?, tempfile::tempdir()?);
    let mut host = Endpoint::host_in(home.path(), 99, None, Route::local(), true)?;
    let mut guest = pair(&mut host, away.path())?;
    connected(&mut host, &mut guest)?;
    let (_local, _a, _first, mut ears_a) = hear(&host, 2)?;
    let (_remote, _b, _second, mut ears_b) = hear(&guest, HOST)?;
    let ticks = (host.tick(), guest.tick());
    let rtt = host.connection.stats(2)?.route.rtt.as_secs_f64() * 1000.;
    let speaking = |room: &Endpoint, source| {
        let worker = room.connection.voice().unwrap().worker.as_ref().unwrap();
        let first = Arc::new(OnceLock::new());
        worker.input(Some(Box::new(Marked { source, first: first.clone() })), None, How::default());
        worker.talk(true);
        first
    };
    let (a, b) = (wav(266.)?, wav(397.)?);
    let sent = [speaking(&guest, b), speaking(&host, a)];
    let mut delay = [None; 2];
    let mut tail = [0; 2];
    let start = Instant::now();
    for step in 0..30 {
        let due = start + Duration::from_millis(step * 10);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        for (index, mixer) in [&mut ears_a, &mut ears_b].into_iter().enumerate() {
            let mut frames = [[0.; 2]; 480];
            let at = Instant::now();
            mixer.mix(&mut frames);
            if let Some(i) = frames.iter().position(|s| s[0].abs() > 0.0001) {
                let elapsed = at.saturating_duration_since(*sent[index].get().unwrap());
                delay[index].get_or_insert(elapsed.as_secs_f64() * 1000. + i as f64 / 48.);
                tail[index] += usize::from(step >= 20);
            }
        }
    }
    std::thread::sleep((start + Duration::from_millis(300)).saturating_duration_since(Instant::now()));
    assert_eq!(ticks, (host.tick(), guest.tick()));
    println!(
        "First generated sample to mixed output in ms {delay:?}, loopback RTT {rtt:.2} ms, final 10 blocks with sound {tail:?}"
    );
    for i in 0..2 {
        assert!(delay[i].is_some_and(|ms| ms < 150. + rtt / 2.));
        assert!(tail[i] >= 8);
    }
    Ok(())
}
