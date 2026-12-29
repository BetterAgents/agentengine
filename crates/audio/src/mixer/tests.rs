use super::*;
use crate::{Clip, LoopMode, allocation::no_heap};

fn player(id: u32) -> Player {
    Player { id, ..Player::default() }
}

fn at(frame: u32) -> Option<Moment> {
    Some(Moment { id: 1, seconds: f64::from(frame) / 48000. })
}

fn quiet() -> Clip {
    Clip::generated(48000, vec![[0.; 2]; 4096]).unwrap().looping(LoopMode::Forward, 0, 4096).unwrap()
}

fn needle() -> Source {
    let mut frames = vec![[0.; 2]; 4096];
    frames[0] = [0.5; 2];
    Clip::generated(48000, frames).unwrap().into()
}

#[test]
fn a_replacement_accepted_during_render_survives_the_opening_of_the_old_gate() {
    for (count, first) in [(1, 2), (VOICES - 1, 2), (VOICES - 1, 300)] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let group = |first| {
            (first..first + count as u32).map(|id| (player(id), Source::from(clip.clone()))).collect::<Vec<_>>()
        };
        c.play(player(1), clip.clone()).unwrap();
        m.mix(&mut [[0.; 2]; 64]);
        let old = c.replace_together(&[1], at(300), 0., &mut group(2)).unwrap().unwrap();
        let mut block = [[0.; 2]; BLOCK];
        // The callback has drained its commands, but has not published the starts yet.
        no_heap(|| m.schedule(BLOCK));
        assert!(old.iter().all(Playback::waiting));
        let ids = (2..2 + count as u32).collect::<Vec<_>>();
        let mut next = group(first);
        next[0].1 = needle();
        let new = c.replace_together(&ids, at(300), 0., &mut next).unwrap().unwrap();
        no_heap(|| m.render(&mut block));
        assert!(old.iter().all(|p| p.position() == Some(276. / 48000.)));
        assert!(new.iter().all(Playback::waiting));
        no_heap(|| m.mix(&mut block));
        assert_eq!(new.iter().filter(|p| p.playing()).count(), count);
        assert!(new.iter().all(|p| p.position() == Some(512. / 48000.)));
        assert_eq!(block[2], [0.5; 2]);
        assert!(old.iter().all(|p| !p.playing()));
        c.collect();
        assert_eq!(c.outstanding, count);
        let ids = (first..first + count as u32).collect::<Vec<_>>();
        c.stop_at(&ids, None, 0.).unwrap();
        no_heap(|| m.mix(&mut block));
        c.collect();
        assert_eq!(c.outstanding, 0);
        assert!(m.voices.is_empty());
    }
}

#[test]
fn an_earlier_stop_in_the_queue_cannot_take_a_later_cancellation() {
    let (mut c, mut m) = Mixer::new(48000);
    c.play(player(1), quiet()).unwrap();
    let play = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    c.stop_at(&[2], at(1700), 1.).unwrap();
    c.stop_at(&[2], at(300), 0.).unwrap();
    no_heap(|| m.render(&mut block));
    assert_eq!(block[302], [0.5; 2]);
    // Only the second command cancels the play. Starting the first command's
    // one-second fade by mistake would keep the voice alive.
    no_heap(|| m.mix(&mut block));
    assert!(!play.playing());
}

#[test]
fn equal_moments_on_different_plays_leave_the_interval_between_them_audible() {
    let (mut c, mut m) = Mixer::new(48000);
    let clock = Player { polyphony: 2, ..player(1) };
    let mut block = [[0.; 2]; BLOCK];
    c.play(clock, quiet()).unwrap();
    m.mix(&mut block);
    let play = c.play(Player { at: at(2048), ..player(2) }, needle()).unwrap();
    m.mix(&mut block);
    c.play(clock, quiet()).unwrap();
    m.mix(&mut block);
    c.stop_at(&[2], at(2048), 0.).unwrap();
    // The clocks started 1024 samples apart. The second reaches the mark at frame 3072.
    no_heap(|| m.mix(&mut block));
    assert!(play.waiting());
    no_heap(|| m.mix(&mut block));
    assert_eq!(block[2], [0.5; 2]);
    no_heap(|| m.mix(&mut block));
    assert_eq!(play.position(), Some(1024. / 48000.));
    no_heap(|| m.mix(&mut block));
    assert!(!play.playing());
}

#[test]
fn replaying_a_group_uses_its_new_clock_even_when_the_old_one_is_alive() {
    let (mut c, mut m) = Mixer::new(48000);
    for _ in 0..2 {
        let group = [(player(1), quiet().into()), (Player { at: at(300), ..player(2) }, needle())];
        let handles = c.play_together(group).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
        assert_eq!(handles[1].position(), Some(212. / 48000.));
    }
}

#[test]
fn a_clock_can_arrive_in_a_later_command_of_the_same_block() {
    let (mut c, mut m) = Mixer::new(48000);
    let attack = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
    c.play(player(1), quiet()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.mix(&mut block));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
    assert_eq!(attack.position(), Some(212. / 48000.));
}

#[test]
fn a_clock_submitted_after_the_drain_cannot_move_an_attack_in_the_current_block() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    let clock = c.play(player(1), quiet()).unwrap();
    no_heap(|| m.render(&mut block));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(2));
    assert_eq!(clock.position(), Some(0.));
    no_heap(|| m.mix(&mut block));
    assert_eq!(play.position(), Some(1024. / 48000.));
    assert_eq!(clock.position(), Some(512. / 48000.));
}

#[test]
fn a_clock_opening_in_this_block_can_time_a_command_for_the_next() {
    let (mut c, mut m) = Mixer::new(48000);
    c.play(player(1), quiet()).unwrap();
    let clock = c.play(Player { at: at(300), ..player(2) }, quiet()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    let mark = Some(Moment { id: 2, seconds: 600. / 48000. });
    c.play(Player { at: mark, ..player(3) }, needle()).unwrap();
    no_heap(|| m.render(&mut block));
    assert_eq!(clock.position(), Some(212. / 48000.));
    no_heap(|| m.mix(&mut block));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(600 - 212 + 2));
}

#[test]
fn a_later_clock_in_the_same_drain_times_stops_too() {
    let (mut c, mut m) = Mixer::new(48000);
    let play = c.play(player(2), Clip::generated(48000, vec![[0.25; 2]; 2048]).unwrap()).unwrap();
    m.mix(&mut [[0.; 2]; 64]);
    c.stop_at(&[2], at(300), 0.).unwrap();
    c.play(player(1), quiet()).unwrap();
    let mut block = [[0.; 2]; 812];
    no_heap(|| m.mix(&mut block));
    assert_eq!(block[300], [0.25; 2]);
    assert_eq!(block[556], [0.125; 2]);
    assert!(!play.playing());
}

#[test]
fn a_start_on_its_own_player_needs_only_the_selected_clock_play() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = Player { polyphony: 2, ..player(1) };
    let old = c.play(p, quiet()).unwrap();
    let clock = c.play(p, quiet()).unwrap();
    m.mix(&mut [[0.; 2]; 64]);
    let next = c.play(Player { at: at(300), ..p }, needle()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.mix(&mut block));
    assert!(!old.playing() && clock.playing() && next.playing());
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238));
}

#[test]
fn a_fading_player_remains_a_clock_until_its_last_sample() {
    for elapsed in [0, 100] {
        let (mut c, mut m) = Mixer::new(48000);
        let clock = c.play(player(1), quiet()).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        m.mix(&mut block[..64]);
        c.stop_at(&[1], None, 2.).unwrap();
        no_heap(|| m.mix(&mut block[..elapsed]));
        let attack = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
        no_heap(|| m.mix(&mut block));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238 - elapsed));
        assert!(clock.playing() && !attack.waiting());
    }
}

#[test]
fn a_full_mixer_keeps_a_fading_clock_for_a_replacement() {
    for (elapsed, split) in [(0, 0), (0, 64), (64, 0), (64, 64)] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let before = c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[1], None, 2.).unwrap();
        no_heap(|| m.mix(&mut block[..elapsed]));
        let mut group = vec![(player(VOICES as u32 + 1), needle())];
        let next = c.replace_together(&[2], at(300), 0., &mut group).unwrap().unwrap();
        no_heap(|| m.mix(&mut block[..split]));
        let extra = (elapsed + split > 0).then(|| c.play(player(VOICES as u32 + 2), clip).unwrap());
        no_heap(|| m.mix(&mut block[split..]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238 - elapsed));
        assert!(before[0].playing() && before[1].playing() && !before[2].playing());
        if let Some(extra) = extra {
            assert!(extra.playing() && !before[3].playing());
        }
        assert_eq!(next[0].position(), Some((276 + elapsed) as f64 / 48000.));
    }
}

#[test]
fn a_fading_clock_needs_a_voice_but_leaves_its_player_free() {
    for elapsed in [0, 64] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let clock = c.play(player(1), clip.clone()).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[1], None, 2.).unwrap();
        no_heap(|| m.mix(&mut block[..elapsed]));
        // Reuse the ID while keeping the original clock through the attack.
        let mut group = vec![(player(1), needle())];
        group.extend((2..=VOICES as u32).map(|id| (player(id), clip.clone().into())));
        assert!(c.replace_together(&[], at(300), 0., &mut group).is_err());
        assert_eq!(group.len(), VOICES);
        group.pop();
        let next = c.replace_together(&[], at(300), 0., &mut group).unwrap().unwrap();
        let mut extra = vec![(player(300), clip.into())];
        assert!(c.replace_together(&[], None, 0., &mut extra).unwrap().is_none());
        no_heap(|| m.mix(&mut block[..32]));
        assert!(c.replace_together(&[], None, 0., &mut extra).unwrap().is_none());
        assert_eq!(extra.len(), 1);
        no_heap(|| m.mix(&mut block[32..]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238 - elapsed));
        assert!(clock.playing() && next.iter().all(Playback::playing));
        let last = c.replace_together(&[], None, 0., &mut extra).unwrap().unwrap();
        no_heap(|| m.mix(&mut block));
        assert!(!clock.playing() && last[0].playing() && next.iter().all(Playback::playing));
    }
}

#[test]
fn an_ordinary_group_must_protect_its_fading_clock_before_the_first_eviction() {
    for (elapsed, later) in [(0, false), (0, true), (64, false), (64, true)] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let old = c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[1, 2, 3], None, 2.).unwrap();
        if elapsed != 0 {
            // This gate pins the clock now, but will open before the next drain.
            c.play(Player { at: at(100), ..player(300) }, clip.clone()).unwrap();
            no_heap(|| m.schedule(elapsed));
        }
        let plain = (player(400), clip.into());
        let gated = (Player { at: at(300), ..player(401) }, needle());
        let both = c.play_together(if later { [plain, gated] } else { [gated, plain] }).unwrap();
        if elapsed != 0 {
            no_heap(|| m.render(&mut block[..elapsed]));
        }
        no_heap(|| m.mix(&mut block));
        assert!(old[0].playing() && !old[1].playing() && !old[2].playing());
        assert!(both.iter().all(Playback::playing));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238 - elapsed));
    }
}

#[test]
fn a_play_starting_and_fading_in_one_block_can_time_the_next() {
    let (mut c, mut m) = Mixer::new(48000);
    c.play(player(1), quiet()).unwrap();
    let clock = c.play(Player { at: at(100), ..player(2) }, quiet()).unwrap();
    c.stop_at(&[2], at(200), 2.).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    let mark = Some(Moment { id: 2, seconds: 600. / 48000. });
    c.play(Player { at: mark, ..player(3) }, needle()).unwrap();
    no_heap(|| m.render(&mut block));
    assert_eq!(clock.position(), Some(412. / 48000.));
    no_heap(|| m.mix(&mut block));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(600 - 412 + 2));
}

#[test]
fn moving_an_ordinary_stop_off_the_start_keeps_the_attack() {
    for elapsed in [0, 64] {
        let (mut c, mut m) = Mixer::new(48000);
        c.play(player(1), quiet()).unwrap();
        let attack = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
        c.stop_at(&[2], at(300), 0.).unwrap();
        let mut block = [[0.; 2]; 1200 + BLOCK];
        no_heap(|| m.mix(&mut block[..elapsed]));
        c.stop_at(&[2], at(1200), 0.).unwrap();
        no_heap(|| m.mix(&mut block[elapsed..1200]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
        assert_eq!(attack.position(), Some(900. / 48000.));
        no_heap(|| m.mix(&mut block[1200..]));
        assert!(!attack.playing());
    }
}

#[test]
fn a_replacement_with_silence_still_cancels_the_waiting_play() {
    let (mut c, mut m) = Mixer::new(48000);
    c.play(player(1), quiet()).unwrap();
    let play = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
    c.stop_at(&[2], at(300), 1.).unwrap();
    let muted = c.replace_together(&[2], at(300), 0., &mut Vec::new()).unwrap().unwrap();
    assert!(muted.is_empty());
    c.stop_at(&[2], at(1200), 0.).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.mix(&mut block));
    assert!(!play.playing());
    assert_eq!(block, [[0.; 2]; BLOCK]);
}

#[test]
fn a_stop_at_the_start_releases_both_ids_even_across_a_drain() {
    for drained in [0, 64, BLOCK] {
        let (mut c, mut m) = Mixer::new(48000);
        let clock = c.play(player(1), quiet()).unwrap();
        let play = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        if drained != 0 {
            no_heap(|| m.schedule(drained));
        }
        c.stop_at(&[2], at(300), 0.).unwrap();
        if drained != 0 {
            no_heap(|| m.render(&mut block[..drained]));
        }
        // In the last case the attack was already scheduled when the stop arrived.
        assert_eq!(block[302][0], if drained == BLOCK { 0.5 } else { 0. });
        let next = c.play_together([(player(1), quiet().into()), (player(2), needle())]).unwrap();
        no_heap(|| m.mix(&mut block));
        assert!(!clock.playing() && !play.playing());
        assert!(next.iter().all(|p| p.position() == Some(512. / 48000.)));
        assert_eq!(block[2], [0.5; 2]);
        c.collect();
        assert_eq!(c.outstanding, 2);
    }
}

#[test]
fn a_gated_first_member_is_the_oldest_play_of_its_id() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = Player { polyphony: 2, ..player(2) };
    let clip = quiet();
    c.play(player(1), clip.clone()).unwrap();
    let pair = c.play_together([(Player { at: at(300), ..p }, clip.clone().into()), (p, clip.clone().into())]).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.mix(&mut block));
    assert_eq!(pair[0].position(), Some(212. / 48000.));
    assert_eq!(pair[1].position(), Some(512. / 48000.));
    let third = c.play(p, clip).unwrap();
    no_heap(|| m.mix(&mut block));
    assert!(!pair[0].playing() && pair[1].playing() && third.playing());
}

#[test]
fn queued_retriggers_count_only_the_surviving_play_for_a_transition() {
    for elapsed in [0, 64] {
        let (mut c, mut m) = Mixer::new(48000);
        let old = c.play(player(1), quiet()).unwrap();
        let clock = c.play(player(1), quiet()).unwrap();
        let mut block = [[0.; 2]; 1024];
        no_heap(|| m.mix(&mut block[..elapsed]));
        let mut group = vec![(Player { polyphony: 2, ..player(1) }, needle())];
        let next = c.replace_together(&[1], at(300), 0., &mut group).unwrap().unwrap();
        no_heap(|| m.mix(&mut block[elapsed..]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
        assert!(!old.playing() && !clock.playing() && next[0].playing());
        c.collect();
        assert_eq!(c.outstanding, 1);
    }
}

#[test]
fn cancelling_a_queued_retrigger_does_not_restore_the_play_it_displaced() {
    for (before, after) in [(0, 0), (64, 0), (0, 64), (64, 64)] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        c.play(player(1), clip.clone()).unwrap();
        let first = c.play(player(2), clip).unwrap();
        let mut block = [[0.; 2]; 1024];
        no_heap(|| m.mix(&mut block[..before]));
        let retrigger = c.play(Player { at: at(300), ..player(2) }, needle()).unwrap();
        let mut group = vec![(player(2), needle())];
        if before != 0 {
            // Leave exactly enough commands for the stop and play, or one
            // too few so the same group must survive a retry after the drain.
            let room = if after == 0 { 2 } else { 1 };
            for _ in 1..COMMANDS - room {
                c.pause(0, false).unwrap();
            }
            if room == 1 {
                assert!(c.replace_together(&[2], at(300), 0., &mut group).unwrap().is_none());
                assert_eq!(group.len(), 1);
            }
        }
        no_heap(|| m.mix(&mut block[before..before + after]));
        let next = c.replace_together(&[2], at(300), 0., &mut group).unwrap().unwrap();
        no_heap(|| m.mix(&mut block[before + after..]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
        assert_eq!(block[302], [0.5; 2]);
        assert!(!first.playing() && !retrigger.playing() && next[0].playing());
        c.collect();
        assert_eq!(c.outstanding, 2);
    }
}

#[test]
fn a_replacement_behind_a_queued_retrigger_keeps_its_attack() {
    // All six ways to interleave the two submissions with schedule and
    // render. End before, exactly on, and just beyond the original gate.
    for n in [64, 300, 301, BLOCK] {
        for trigger in 0..=2 {
            for replace in trigger..=2 {
                let (mut c, mut m) = Mixer::new(48000);
                let clip = quiet();
                let pair = Player { polyphony: 2, ..player(2) };
                c.play(player(1), clip.clone()).unwrap();
                c.play(Player { at: at(300), ..pair }, clip.clone()).unwrap();
                c.play(pair, clip.clone()).unwrap();
                let mut block = [[0.; 2]; 3 * BLOCK];
                let mut group = vec![(pair, needle())];
                let mut next = None;
                let mut elapsed = n;
                for phase in 0..=2 {
                    if phase == trigger {
                        c.play(pair, clip.clone()).unwrap();
                    }
                    if phase == replace {
                        if phase == 2 && n > 300 {
                            // The gate is already open. Both surviving plays
                            // must fit alongside the replacement.
                            if trigger == 2 {
                                // This ordinary retrigger followed the opening.
                                // Its choice is known after one drain.
                                assert!(c.replace_together(&[2], at(300), 0., &mut group).unwrap().is_none());
                                assert_eq!((group.len(), m.queue.slots()), (1, 1));
                                no_heap(|| m.mix(&mut block[n..n + 1]));
                                elapsed += 1;
                            }
                            let queued = m.queue.slots();
                            assert!(c.replace_together(&[2], at(300), 0., &mut group).is_err());
                            assert_eq!((group.len(), m.queue.slots()), (1, queued));
                            group[0].0.polyphony = 3;
                        }
                        next = c.replace_together(&[2], at(300), 0., &mut group).unwrap();
                    }
                    match phase {
                        0 => no_heap(|| m.schedule(n)),
                        1 => no_heap(|| m.render(&mut block[..n])),
                        _ => no_heap(|| m.mix(&mut block[elapsed..])),
                    }
                }
                let start = if replace == 0 { 300 } else { elapsed.max(300) };
                let attacks: Vec<_> = block.iter().enumerate().filter(|(_, f)| f[0] > 0.).collect();
                assert_eq!(attacks, [(start + 2, &[0.5; 2])], "{n} {trigger} {replace}");
                assert_eq!(next.unwrap()[0].position(), Some((block.len() - start) as f64 / 48000.));
                c.collect();
                assert_eq!(c.outstanding, 2);
            }
        }
    }
}

#[test]
fn a_group_behind_a_scheduled_fade_keeps_its_clock() {
    for n in [35, 36, 37, 64] {
        for submit in 0..=2 {
            let (mut c, mut m) = Mixer::new(48000);
            let clip = quiet();
            let old = c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
            let mut block = [[0.; 2]; BLOCK];
            no_heap(|| m.mix(&mut block[..64]));
            c.stop_at(&[1], at(100), 2.).unwrap();
            c.stop_at(&[2], None, 2.).unwrap();
            if submit > 0 {
                no_heap(|| m.schedule(n));
            }
            if submit == 2 {
                no_heap(|| m.render(&mut block[..n]));
            }
            let group = [(player(400), clip.into()), (Player { at: at(300), ..player(401) }, needle())];
            let both = c.play_together(group).unwrap();
            if submit == 1 {
                no_heap(|| m.render(&mut block[..n]));
            }
            let elapsed = if submit == 0 { 0 } else { n };
            no_heap(|| m.mix(&mut block));
            assert_eq!(block.iter().position(|f| f[0] > 0.), Some(238 - elapsed));
            assert!(old[0].playing() && !old[1].playing() && both.iter().all(Playback::playing));
        }
    }
}

#[test]
fn a_full_group_protects_each_external_clock_in_every_order() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let old = c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[1, 2, 3], None, 2.).unwrap();
        let group = order.map(|id| {
            if id == 0 {
                (player(400), clip.clone().into())
            } else {
                let at = Some(Moment { id, seconds: f64::from(200 + 100 * id) / 48000. });
                (Player { at, ..player(400 + id) }, needle())
            }
        });
        let next = c.play_together(group).unwrap();
        c.play(player(500), clip).unwrap();
        no_heap(|| m.mix(&mut block[..128]));
        no_heap(|| m.mix(&mut block[128..]));
        assert!(old[0].playing() && old[1].playing() && !old[2].playing());
        assert!(next.iter().all(Playback::playing));
        let attacks: Vec<_> = block.iter().enumerate().filter_map(|(i, f)| (f[0] > 0.).then_some(i)).collect();
        assert_eq!(attacks, [238, 338], "{order:?}");
    }
}

#[test]
fn a_later_play_cannot_steal_an_immediate_stem_before_the_group_is_heard() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = quiet();
    c.play(player(1), clip.clone()).unwrap();
    c.play_together((2..VOICES as u32 - 1).map(|id| (Player { at: at(300), ..player(id) }, clip.clone().into())))
        .unwrap();
    let both = c.play_together([(player(400), needle()), (Player { at: at(300), ..player(401) }, needle())]).unwrap();
    let mut extra = vec![(player(402), clip.into())];
    assert!(c.replace_together(&[], None, 0., &mut extra).unwrap().is_none());
    assert_eq!((extra.len(), m.queue.slots()), (1, VOICES));
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.mix(&mut block[..64]));
    assert!(both[0].playing() && both[1].waiting());
    let last = c.replace_together(&[], None, 0., &mut extra).unwrap().unwrap();
    no_heap(|| m.mix(&mut block[64..]));
    assert_eq!(block[2], [0.5; 2]);
    assert_eq!(block[302], [0.5; 2]);
    assert!(!both[0].playing() && both[1].playing() && last[0].playing());
}

#[test]
fn rejected_groups_do_not_bind_a_missing_clock_or_publish_a_stop() {
    let (mut c, mut m) = Mixer::new(48000);
    let old = c.play(player(2), quiet()).unwrap();
    let serial = c.admission.serial;
    let mut group = vec![(player(2), needle())];
    assert!(c.replace_together(&[2], at(300), 0., &mut group).is_err());
    let gated = Player { at: at(300), ..player(3) };
    assert!(c.play_together([(gated, needle()), (gated, needle())]).is_err());
    assert_eq!((c.admission.serial, c.outstanding, m.queue.slots()), (serial, 1, 1));
    assert!(c.admission.expected.is_empty() && c.admission.plays[0].stop.is_none());
    group[0].0.polyphony = 2;
    let next = c.replace_together(&[2], at(300), 0., &mut group).unwrap().unwrap();
    let clock = c.play(player(1), quiet()).unwrap();
    let mut block = [[0.; 2]; 1024];
    no_heap(|| m.mix(&mut block));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
    assert!(clock.playing() && !old.playing() && next[0].playing());
}

#[test]
fn an_ordinary_retrigger_waits_for_natural_ends_before_counting_the_overlap() {
    for (ends, unrelated) in [(None, false), (Some(0), false), (Some(1), false), (Some(1), true)] {
        let (mut c, mut m) = Mixer::new(48000);
        c.play(player(1), quiet()).unwrap();
        let pair = Player { polyphony: 2, ..player(2) };
        let old = [0, 1].map(|i| {
            let clip = if ends == Some(i) { Clip::generated(48000, vec![[0.; 2]; 8]).unwrap() } else { quiet() };
            c.play(pair, clip).unwrap()
        });
        if unrelated {
            c.play(Player { at: at(300), ..player(9) }, quiet()).unwrap();
        }
        let mut block = [[0.; 2]; 1024];
        no_heap(|| m.schedule(64));
        let third = c.play(pair, quiet()).unwrap();
        let mut group = vec![(Player { polyphony: 3, ..pair }, needle())];
        assert!(c.replace_together(&[2], at(300), 0., &mut group).unwrap().is_none());
        assert_eq!((group.len(), m.queue.slots()), (1, 1));
        // An unrelated gate does not rely on which of the two will fade.
        let other = c.play(Player { at: at(300), ..player(3) }, quiet()).unwrap();
        no_heap(|| m.render(&mut block[..64]));
        no_heap(|| m.mix(&mut block[..64]));
        assert!(third.playing() && other.waiting());
        if let Some(i) = ends {
            assert!(!old[i].playing() && old[1 - i].playing());
            assert!(!old[1 - i].progress.stopping.load(Ordering::Relaxed));
        } else {
            assert!(old[0].progress.stopping.load(Ordering::Relaxed));
            assert!(!old[1].progress.stopping.load(Ordering::Relaxed));
        }
        let new = c.replace_together(&[2], at(300), 0., &mut group).unwrap().unwrap();
        no_heap(|| m.mix(&mut block));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(174));
        assert_eq!(other.position(), new[0].position());
        assert!(old.iter().all(|p| !p.playing()) && !third.playing());
    }
}

#[test]
fn an_earlier_queued_eviction_must_drain_before_choosing_another_clock() {
    for short in [false, true] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let old = c
            .play_together((1..=VOICES as u32).map(|id| {
                let sound =
                    if short && id == 5 { Clip::generated(48000, vec![[0.; 2]; 96]).unwrap() } else { clip.clone() };
                (player(id), sound.into())
            }))
            .unwrap();
        let mut block = [[0.; 2]; 1024];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[2], None, 2.).unwrap();
        no_heap(|| m.schedule(64));
        let extra = c.play(player(400), clip.clone()).unwrap();
        let mut group = vec![(player(401), needle()), (player(402), clip.clone().into())];
        assert!(c.replace_together(&[3], at(300), 0., &mut group).unwrap().is_none());
        assert!(c.play(Player { at: at(300), ..player(403) }, clip).is_err());
        assert!(c.stop_at(&[4], at(300), 0.).is_err());
        assert_eq!((group.len(), m.queue.slots(), c.outstanding), (2, 1, VOICES + 1));
        no_heap(|| m.render(&mut block[..64]));
        no_heap(|| m.mix(&mut block[..64]));
        assert!(old[0].playing() && old[2].playing() && extra.playing());
        assert_eq!(old[1].playing(), short);
        let next = c.replace_together(&[3], at(300), 0., &mut group).unwrap().unwrap();
        assert!(group.is_empty());
        no_heap(|| m.mix(&mut block));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(110));
        assert_eq!(next[0].position(), next[1].position());
        assert!(old[0].playing() && !old[2].playing() && next.iter().all(Playback::playing));
    }
}

#[test]
fn opening_a_gate_does_not_change_a_published_retrigger() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = quiet();
    let pair = Player { polyphony: 2, ..player(2) };
    c.play(player(1), clip.clone()).unwrap();
    let first = c.play(Player { at: at(300), ..pair }, clip.clone()).unwrap();
    let second = c.play(pair, clip.clone()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    // The oldest play is still protected here. Opening its gate cannot
    // change the victim halfway through a sequence of queued commands.
    let third = c.play(pair, clip).unwrap();
    no_heap(|| m.render(&mut block));
    no_heap(|| m.mix(&mut block));
    assert!(first.playing() && !second.playing() && third.playing());
    let mut group = vec![(pair, needle())];
    assert!(c.replace_together(&[2], at(1200), 0., &mut group).is_err());
    group[0].0.polyphony = 3;
    let next = c.replace_together(&[2], at(1200), 0., &mut group).unwrap().unwrap();
    no_heap(|| m.mix(&mut block));
    assert!(next[0].playing());
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(178));
}

#[test]
fn a_cancelled_retrigger_leaves_the_other_polyphonic_play_reserved() {
    for elapsed in [0, 64] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        let pair = Player { polyphony: 2, ..player(2) };
        c.play(player(1), clip.clone()).unwrap();
        let first = c.play(pair, clip.clone()).unwrap();
        let second = c.play(pair, clip.clone()).unwrap();
        let waiting = c.play(Player { at: at(300), ..pair }, clip).unwrap();
        let mut block = [[0.; 2]; 1024];
        no_heap(|| m.mix(&mut block[..elapsed]));
        let mut group = vec![(player(2), needle())];
        assert!(c.replace_together(&[2], at(300), 0., &mut group).is_err());
        assert_eq!(group.len(), 1);
        group[0].0 = pair;
        let next = c.replace_together(&[2], at(300), 0., &mut group).unwrap().unwrap();
        no_heap(|| m.mix(&mut block[elapsed..128]));
        assert!(!first.playing() && second.playing() && !waiting.playing() && next[0].waiting());
        no_heap(|| m.mix(&mut block[128..]));
        assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
        assert!(!second.playing() && next[0].playing());
    }
}

#[test]
fn changing_polyphony_in_the_queue_preserves_real_overlap_limits() {
    let (mut c, mut m) = Mixer::new(48000);
    let p = |polyphony| Player { polyphony, ..player(1) };
    let plays = [2, 2, 1, 2].map(|limit| c.play(p(limit), quiet()).unwrap());
    let mut next = vec![(p(2), needle())];
    assert!(c.replace_together(&[1], at(300), 0., &mut next).is_err());
    assert_eq!(next.len(), 1);
    next[0].0 = p(3);
    let attack = c.replace_together(&[1], at(300), 0., &mut next).unwrap().unwrap();
    assert!(c.play(p(3), quiet()).is_err());
    let fourth = c.play(p(4), quiet()).unwrap();
    let mut block = [[0.; 2]; 1024];
    no_heap(|| m.mix(&mut block[..64]));
    assert!(plays[..2].iter().all(|p| !p.playing()));
    assert!(plays[2..].iter().all(Playback::playing));
    assert!(fourth.playing() && attack[0].waiting());
    no_heap(|| m.mix(&mut block[64..]));
    assert_eq!(block.iter().position(|f| f[0] > 0.), Some(302));
    assert!(plays.iter().all(|p| !p.playing()));
    assert!(fourth.playing() && attack[0].playing());
}
