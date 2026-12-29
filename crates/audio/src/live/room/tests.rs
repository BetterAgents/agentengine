use crate::{Clip, Frame, Mixer, Player, Reverb, allocation::no_heap, live, live_room};
use agentengine_core::Result;

#[test]
fn a_dry_private_input_matches_the_existing_live_source_bit_for_bit() -> Result {
    for rate in [16_000, 44_100, 48_000, 96_000] {
        let render = |private| -> Result<Vec<Frame>> {
            let (mut controller, mut mixer) = Mixer::new(rate);
            let (mut input, source) = if private { live_room(48_000, 0.1) } else { live(48_000, 0.1) };
            if !private {
                assert!(input.room(Some(Reverb::HALL), 1.).is_err());
            }
            let _playing = controller.play(Player::default(), source)?;
            let wave: [f32; 2000] = std::array::from_fn(|i| (i % 71) as f32 / 100. - 0.35);
            assert_eq!(input.push(&wave), wave.len());
            let mut output = vec![[0.; 2]; 6000];
            no_heap(|| mixer.mix(&mut output));
            Ok(output)
        };
        assert!(render(true)? == render(false)?);
    }
    Ok(())
}

#[test]
fn clearing_one_live_room_leaves_another_tail_and_an_ordinary_sound_unchanged() -> Result {
    for rate in [16_000, 48_000, 96_000] {
        let render = |first: bool, second: bool, clear: bool| -> Result<Vec<Frame>> {
            let (mut controller, mut mixer) = Mixer::new(rate);
            let (mut a, source_a) = live_room(48_000, 0.1);
            let (mut b, source_b) = live_room(48_000, 0.1);
            let _first = controller.play(Player { id: 1, ..Default::default() }, source_a)?;
            let _second = controller.play(Player { id: 2, ..Default::default() }, source_b)?;
            let clip = Clip::generated(rate, vec![[0.01, -0.01]; rate as usize])?;
            let _ordinary = controller.play(Player { id: 3, ..Default::default() }, clip)?;
            a.room(Some(Reverb::CATHEDRAL), 1.)?;
            b.room(Some(Reverb::HALL), 1.)?;
            if first {
                a.push(&[0.08; 960]);
            }
            if second {
                b.push(&[-0.05; 960]);
            }
            let mut opening = vec![[0.; 2]; rate as usize / 20];
            no_heap(|| mixer.mix(&mut opening));
            if clear {
                a.clear();
                // Overwrite pending controls many times between callbacks.
                // Even a final request for the old shape cannot revive its history.
                for n in 0..2000 {
                    a.room(Some(Reverb::CAVE), (n % 10) as f32 * 0.1)?;
                }
                a.room(Some(Reverb::CATHEDRAL), 1.)?;
            }
            let mut tail = vec![[0.; 2]; rate as usize / 2];
            no_heap(|| mixer.mix(&mut tail));
            Ok(tail)
        };
        let ordinary = render(false, false, false)?;
        let second = render(false, true, false)?;
        assert!(ordinary.iter().any(|f| f[0] > 0.));
        assert!(ordinary != second);
        assert!(render(true, false, false)? != ordinary);
        assert!(render(true, false, true)? == ordinary);
        assert!(render(true, true, true)? == second);
    }
    Ok(())
}

#[test]
fn the_latest_complete_room_wins_and_changes_crossfade_while_moving() -> Result {
    let (mut control, mut echo) = super::new(48_000);
    for n in 0..10_000 {
        control.set(Some(Reverb::HALL), (n % 9) as f32 / 10.)?;
    }
    control.set(Some(Reverb::SMALL_ROOM), 0.5)?;
    assert!(control.set(Some(Reverb::CAVE), f32::NAN).is_err());
    echo.begin(false);
    assert!(echo.new == super::Shape::new(48_000, Reverb::SMALL_ROOM, 0.5));
    for _ in 0..10_000 {
        echo.sample(0.1);
    }
    let before = echo.sample(0.1);
    control.set(None, 0.)?;
    echo.begin(false);
    let first = echo.sample(0.1);
    assert!((first[0] - before[0]).abs() < 0.001);
    assert!(first[0] > 0.1);
    for _ in 0..1000 {
        echo.sample(0.1);
    }
    assert_eq!(echo.sample(0.1), [0.1; 2]);
    Ok(())
}
