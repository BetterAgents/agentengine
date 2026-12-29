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
    for elapsed in [0, 64] {
        let (mut c, mut m) = Mixer::new(48000);
        let clip = quiet();
        c.play_together((1..=VOICES as u32).map(|id| (player(id), clip.clone().into()))).unwrap();
        let mut block = [[0.; 2]; BLOCK];
        no_heap(|| m.mix(&mut block[..64]));
        c.stop_at(&[1, 2, 3], None, 2.).unwrap();
        if elapsed != 0 {
            // This gate pins the clock now, but will open before the next drain.
            c.play(Player { at: at(100), ..player(300) }, clip.clone()).unwrap();
            no_heap(|| m.schedule(elapsed));
        }
        let group = || [(player(400), clip.clone().into()), (Player { at: at(300), ..player(401) }, needle())];
        assert!(c.play_together(group()).is_err());
        let [first, second] = group();
        let both = c.play_together([second, first]).unwrap();
        if elapsed != 0 {
            no_heap(|| m.render(&mut block[..elapsed]));
        }
        no_heap(|| m.mix(&mut block));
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
fn an_opening_gate_can_change_which_voice_the_retrigger_fades() {
    let (mut c, mut m) = Mixer::new(48000);
    let clip = quiet();
    let pair = Player { polyphony: 2, ..player(2) };
    c.play(player(1), clip.clone()).unwrap();
    let first = c.play(Player { at: at(300), ..pair }, clip.clone()).unwrap();
    let second = c.play(pair, clip.clone()).unwrap();
    let mut block = [[0.; 2]; BLOCK];
    no_heap(|| m.schedule(BLOCK));
    // The oldest play is still protected here. It will be eligible when
    // the mixer actually drains the retrigger, so the second must count.
    let third = c.play(pair, clip).unwrap();
    no_heap(|| m.render(&mut block));
    no_heap(|| m.mix(&mut block));
    assert!(!first.playing() && second.playing() && third.playing());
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
