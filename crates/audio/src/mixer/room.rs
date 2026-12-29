//! A slot runs at most two effects at a time. A third request during a
//! crossfade replaces the waiting one, never an effect that can still be heard.
use super::{BLOCK, Frame, LEAVE, Listener, Producer, Ramp, Spent, Unit, Vec3};

#[derive(Default)]
enum Change {
    #[default]
    Steady,
    /// Keep the original twelve-block fade between delay networks.
    Leave,
    /// A response and its replacement share the same input for 150 ms. When
    /// `follows`, the new one also answers to all that the old one has heard.
    Cross { at: usize, length: usize, follows: bool },
}

pub(super) struct Slot {
    unit: Option<Box<Unit>>,
    next: Option<Box<Unit>>,
    pending: Option<Option<Box<Unit>>>,
    /// The slot was to be empty since the last fade began. The next response starts anew.
    forget: bool,
    change: Change,
    gain: Ramp,
    fed: Ramp,
    next_fed: Ramp,
    pan: Ramp,
    pub from: Vec3,
    pub input: [f32; BLOCK],
}

fn unity() -> Ramp {
    Ramp { value: [1.; 2], target: [1.; 2], ..Ramp::default() }
}

/// The first reflection arrives a block later, when a crossfade is already
/// audible. Ramp the input of each unit that begins with an empty past.
fn rise<'a>(ramp: &mut Ramp, input: &'a [f32], rising: &'a mut [f32; BLOCK]) -> &'a [f32] {
    if ramp.left == 0 {
        return input;
    }
    for (out, sample) in rising.iter_mut().zip(input) {
        *out = sample * ramp.next()[0];
    }
    &rising[..input.len()]
}

impl Default for Slot {
    fn default() -> Self {
        Self {
            unit: None,
            next: None,
            pending: None,
            forget: false,
            change: Change::Steady,
            gain: unity(),
            fed: Ramp::default(),
            next_fed: Ramp::default(),
            pan: unity(),
            from: Vec3::ZERO,
            input: [0.; BLOCK],
        }
    }
}

impl Slot {
    /// Retarget the last accepted room, even while an older fade finishes.
    pub(super) fn set_level(&mut self, level: f32) {
        let newest = self.pending.as_mut().and_then(Option::as_deref_mut);
        if let Some(Unit::Response(unit)) = newest.or(self.next.as_deref_mut()).or(self.unit.as_deref_mut()) {
            unit.set_level(level);
        }
    }

    /// Return any displaced, unheard unit for destruction by the controller.
    pub fn enter(&mut self, unit: Option<Box<Unit>>) -> Option<Box<Unit>> {
        if self.unit.is_none() {
            self.unit = unit;
            self.fed = Ramp::default();
            self.fed.to([1.; 2]);
            self.forget = false;
            return None;
        }
        self.forget |= unit.is_none();
        if matches!(self.change, Change::Cross { at: 1.., .. }) {
            return self.pending.replace(unit).flatten();
        }
        let response = |unit: &Option<Box<Unit>>| matches!(unit.as_deref(), Some(Unit::Response(_)));
        if response(&self.unit) || response(&unit) {
            // A response can also replace a network already on its way out.
            // Keep its current level as the starting point.
            self.gain.left = 0;
            self.gain.target = self.gain.value;
            self.next_fed = Ramp::default();
            self.next_fed.to([1.; 2]);
            self.change = Change::Cross { at: 0, length: 0, follows: false };
        } else {
            self.change = Change::Leave;
            self.gain.within([0.; 2], LEAVE * BLOCK);
        }
        std::mem::replace(&mut self.next, unit)
    }

    pub fn answer(&mut self, output: &mut [Frame], listener: Listener, rate: u32, returned: &mut Producer<Spent>) {
        if self.unit.is_none() {
            return;
        }
        if self.from == Vec3::ZERO {
            self.pan.to([1.; 2]);
        } else {
            let side = (self.from.dot(listener.basis.x()) as f32).clamp(-1., 1.);
            self.pan.to([(1. - side).sqrt(), (1. + side).sqrt()]);
        }
        let mut offset = 0;
        while offset < output.len() {
            let Some(unit) = self.unit.as_mut() else { break };
            let mut n = output.len() - offset;
            if let Change::Cross { at, length, follows } = &mut self.change {
                if *length == 0
                    && !std::mem::take(&mut self.forget)
                    && let (Unit::Response(old), Some(Unit::Response(new))) = (&mut **unit, self.next.as_deref_mut())
                    && new.follow(old)
                {
                    *follows = true;
                    self.next_fed = std::mem::take(&mut self.fed);
                }
                let frames = (f64::from(rate) * 0.15).round().max(1.) as usize;
                if frames != *length {
                    // The device can change in the middle of a fade.
                    *at = (*at as f64 * frames as f64 / (*length).max(1) as f64).round() as usize;
                    *at = (*at).min(frames - 1);
                    *length = frames;
                }
                // Past the end only the late part of the old response still counts.
                if at != length {
                    n = n.min(*length - *at);
                }
            }
            let input = &self.input[offset..offset + n];
            let mut wet = [[0.; 2]; BLOCK];
            unit.listen(listener, rate);
            let dest = &mut output[offset..offset + n];
            let mut rising = [0.; BLOCK];
            if let Change::Cross { at, length, follows } = &mut self.change {
                let mut new = [[0.; 2]; BLOCK];
                if let Some(next) = &mut self.next {
                    next.listen(listener, rate);
                    let input = rise(&mut self.next_fed, input, &mut rising);
                    if let (true, Unit::Response(old), Unit::Response(next)) = (*follows, &mut **unit, &mut **next) {
                        next.process_with(old, input, &mut new[..n], &mut wet[..n]);
                    } else {
                        next.process(input, &mut new[..n]);
                    }
                }
                if !*follows {
                    unit.process(rise(&mut self.fed, input, &mut rising), &mut wet[..n]);
                }
                for ((out, old), new) in dest.iter_mut().zip(&wet).zip(&new) {
                    let part = *at as f32 / *length as f32;
                    let gain = self.pan.next();
                    let before = self.gain.value[0] * (1. - part);
                    for i in 0..2 {
                        out[i] += (old[i] * before + new[i] * part) * gain[i];
                    }
                    *at = (*at + 1).min(*length);
                }
                let late = matches!(self.next.as_deref(), Some(Unit::Response(next)) if next.needs_old());
                if at == length && !late {
                    self.finish(returned, true);
                }
            } else {
                unit.process(rise(&mut self.fed, input, &mut rising), &mut wet[..n]);
                if self.pan.left == 0 && self.pan.value == [1.; 2] {
                    // Keep the original loop when the room has no direction.
                    for (out, wet) in dest.iter_mut().zip(&wet) {
                        let gain = self.gain.next()[0];
                        out[0] += wet[0] * gain;
                        out[1] += wet[1] * gain;
                    }
                } else {
                    for (out, wet) in dest.iter_mut().zip(&wet) {
                        let gain = self.gain.next()[0];
                        let pan = self.pan.next();
                        out[0] += wet[0] * gain * pan[0];
                        out[1] += wet[1] * gain * pan[1];
                    }
                }
                if matches!(self.change, Change::Leave) && self.gain.left == 0 {
                    self.finish(returned, false);
                }
            }
            offset += n;
        }
    }

    fn finish(&mut self, returned: &mut Producer<Spent>, heard: bool) {
        let old = self.unit.take().expect("only a sounding room fades");
        assert!(returned.push(Spent::Room(old)).is_ok());
        self.change = Change::Steady;
        self.gain = unity();
        self.unit = self.next.take();
        // An effect that was already sounding keeps its history and full feed.
        if heard {
            self.fed = std::mem::take(&mut self.next_fed);
        } else {
            self.fed = Ramp::default();
            self.fed.to([1.; 2]);
            self.forget = false;
        }
        if let Some(unit) = self.pending.take() {
            let spent = self.enter(unit);
            debug_assert!(spent.is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Air, Bounce, Clip, Controller, Energy, Mixer, Place, Player, Response, Reverb, reverb::tests::energy};
    use agentengine_core::Basis;

    const RATE: u32 = 48000;

    fn response(frame: Frame) -> Place {
        Place::Response(Response::from_samples(&[frame], RATE).unwrap())
    }

    fn steady() -> (Controller, Mixer) {
        let (mut c, m) = Mixer::new(RATE);
        let clip = Clip::generated(RATE, vec![[0.125; 2]; 64000]).unwrap();
        let air = Air { rooms: [1., 0.], ..Default::default() };
        c.play(Player { air, ..Default::default() }, clip).unwrap();
        (c, m)
    }

    #[test]
    fn spatial_sends_keep_both_filters_and_ramps_in_step_when_rooms_fade() {
        use crate::{Attenuation, Spatial, allocation::no_heap};

        let data = (0..4096).map(|i| [(i % 37) as f32 / 130., (i % 17) as f32 / -80.]).collect::<Vec<_>>();
        let clip = Clip::generated(RATE, data).unwrap();
        let render = |spatial: bool, rooms: bool| {
            let (mut c, mut mixer) = Mixer::new(RATE);
            // At either extreme of the pan the two gains have exactly the
            // original magnitude, so a non-spatial play sends the same amount.
            let spatial =
                spatial.then_some(Spatial { model: Attenuation::Disabled, panning_strength: 2., ..Spatial::default() });
            let player = Player { spatial, volume_db: -6., ..Player::default() };
            let play = c.play(player, clip.clone()).unwrap();
            let (mut direct, mut sends) = (Vec::new(), Vec::new());
            let mut out = [[0.; 2]; BLOCK];
            for (n, wall, part) in [
                (83, 0.4, 0.),
                (337, 0.8, 1.),
                (173, 0., 0.5),
                (512, 0.2, 0.),
                (288, 0., 0.),
                (91, 0.4, 0.),
                (441, 0.7, 0.75),
                (288, 0., 0.33),
            ] {
                let from = Some(if n % 2 == 0 { Vec3::LEFT } else { Vec3::RIGHT });
                let rooms = if rooms { [part, part * 0.37] } else { [0.; 2] };
                play.set_air(Air { from, rooms, ..Air::behind(wall) });
                no_heap(|| mixer.mix(&mut out[..n]));
                direct.extend(out[..n].iter().map(|frame| frame.map(f32::to_bits)));
                for room in mixer.rooms.iter() {
                    sends.extend(room.input[..n].iter().map(|x| x.to_bits()));
                }
            }
            (direct, sends)
        };
        let (direct, sends) = render(true, true);
        assert!(sends.iter().any(|&bits| f32::from_bits(bits) != 0.));
        for (i, (actual, expected)) in direct.into_iter().zip(render(true, false).0).enumerate() {
            assert_eq!(actual, expected, "dry frame {i}");
        }
        for (i, (actual, expected)) in sends.into_iter().zip(render(false, true).1).enumerate() {
            assert_eq!(actual, expected, "room input {i}");
        }
    }

    #[test]
    fn a_room_turns_with_the_listener_without_moving_the_dry_sound() {
        let (mut c, mut m) = steady();
        c.room(0, Some(response([1., 1.]))).unwrap();
        c.turn_room(0, Vec3::RIGHT).unwrap();
        let mut out = [[0.; 2]; 1500];
        m.mix(&mut out);
        let right = out[1499];
        assert_eq!(right[0], 0.125);
        assert!((right[1] - 0.1875).abs() < 1e-6);

        c.listener(Listener { basis: Basis::FLIP_X, ..Default::default() }).unwrap();
        for part in out.chunks_mut(71) {
            m.mix(part);
        }
        assert_eq!(out[0], right);
        assert!((out[256][0] - out[256][1]).abs() < 1e-6);
        assert_eq!(out[512][1], 0.125);
        assert!((out[512][0] - right[1]).abs() < 1e-6);
        assert!(out.windows(2).all(|pair| (pair[1][0] - pair[0][0]).abs() < 0.00013));
        assert!(c.turn_room(0, Vec3::RIGHT * 2.).is_err());
        assert!(c.turn_room(0, Vec3::new(f32::NAN, 0., 1.)).is_err());
        assert!(c.turn_room(2, Vec3::ZERO).is_err());
        c.turn_room(0, Vec3::ZERO).unwrap();
        m.mix(&mut out);
        assert!((out[512][0] - out[512][1]).abs() < 1e-6);
        assert!(out[512][1] > 0.16);
    }

    #[test]
    fn a_new_response_takes_over_the_input_ramp() {
        for elapsed in [0, 83, 257] {
            let (mut c, mut m) = steady();
            c.room(0, Some(response([1., 0.]))).unwrap();
            m.mix(&mut [[0.; 2]; BLOCK][..elapsed]);
            c.room(0, Some(response([0., 1.]))).unwrap();
            let mut out = [[0.; 2]; 2 * BLOCK];
            for block in out.chunks_mut(73) {
                m.mix(block);
            }
            // One block of latency, then both answer to the one ramp that
            // began with the first. Each has its share of the 150 ms crossfade.
            for i in 2..BLOCK {
                let part = (i + BLOCK) as f32 / 7200.;
                let fed = (elapsed + i).min(BLOCK) as f32 / BLOCK as f32;
                let [left, right] = out[BLOCK + i];
                assert!((left - (0.125 + 0.0625 * fed * (1. - part))).abs() < 1e-6);
                assert!((right - (0.125 + 0.0625 * fed * part)).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn both_responses_sound_for_exactly_150_ms_across_callback_splits() {
        for split in [29, 441, 8192] {
            let (mut c, mut m) = steady();
            c.room(0, Some(response([1., 0.]))).unwrap();
            m.mix(&mut [[0.; 2]; 1600]);
            c.room(0, Some(response([0., 1.]))).unwrap();
            let mut out = vec![[0.; 2]; 7201];
            for part in out.chunks_mut(split) {
                m.mix(part);
            }
            assert!((out[0][0] - 0.1875).abs() < 1e-6);
            assert!(out[3600].iter().all(|&x| (x - 0.15625).abs() < 1e-6));
            assert!(out[7199][0] > 0.125 && out[7200][0] == 0.125);
            assert!((out[7200][1] - 0.1875).abs() < 1e-6);
            c.collect();
            assert_eq!(c.responses, 1);
        }
    }

    #[test]
    fn interrupted_fades_keep_only_the_latest_request_and_reclaim_every_unit() {
        let (mut c, mut m) = steady();
        c.room(0, Some(response([1., 0.]))).unwrap();
        m.mix(&mut [[0.; 2]; 2000]);
        c.room(0, Some(response([0., 1.]))).unwrap();
        let mut out = vec![[0.; 2]; 18000];
        m.mix(&mut out[..1800]);
        // Supersede a waiting removal and a network while both responses sound.
        c.room(0, None).unwrap();
        c.room(0, Some(Place::Network(Reverb::CAVE))).unwrap();
        c.room(0, Some(response([1., 0.]))).unwrap();
        m.mix(&mut out[1800..7200]);
        c.collect();
        assert_eq!(c.responses, 2);
        assert_eq!(c.outstanding, 3);
        assert!((out[7199][1] - 0.1875).abs() < 0.00001);
        m.mix(&mut out[7200..]);
        assert!(out.windows(2).all(|pair| (0..2).all(|i| (pair[1][i] - pair[0][i]).abs() < 0.0002)));
        assert!((out[17999][0] - 0.1875).abs() < 1e-6 && out[17999][1] == 0.125);
        c.room(0, None).unwrap();
        c.stop(0).unwrap();
        m.mix(&mut out);
        c.collect();
        assert_eq!((c.responses, c.outstanding), (0, 0));
        assert_eq!(out.last(), Some(&[0.; 2]));
    }

    #[test]
    fn rejected_requests_leave_the_key_and_accepted_length_intact() {
        let (mut c, mut m) = Mixer::new(RATE);
        assert_eq!(c.response_stats(2), None);
        for n in 1..=super::super::RESPONSES {
            let place = Place::Response(Response::from_samples(&vec![[1., 0.]; n], RATE).unwrap());
            c.room(n % 2, Some(place)).unwrap();
        }
        let next = response([0., 1.]);
        let stats = c.response_stats(0);
        assert_eq!(stats, Some((8. / RATE as f32, false)));
        assert!(!c.room(0, Some(next.clone())).unwrap_err().fix.is_empty());
        assert_eq!(c.response_stats(0), stats);
        m.mix(&mut [[0.; 2]; 512]);
        c.room(0, Some(next)).unwrap();
        assert_eq!(c.response_stats(0), Some((1. / RATE as f32, false)));
        c.room(0, None).unwrap();
        c.room(1, None).unwrap();
        m.mix(&mut vec![[0.; 2]; 20000]);
        c.collect();
        assert_eq!((c.responses, c.outstanding), (0, 0));
        assert_eq!(c.response_stats(0), None);
    }

    #[test]
    fn a_full_command_queue_preserves_the_previous_response_until_retry() {
        let (mut c, mut m) = Mixer::new(RATE);
        c.room(0, Some(response([1., 0.]))).unwrap();
        m.mix(&mut [[0.; 2]; 1]);
        for _ in 0..super::super::COMMANDS {
            c.listener(Listener::default()).unwrap();
        }
        assert!(c.room(0, None).is_err());
        assert_eq!(c.response_stats(0), Some((1. / RATE as f32, false)));
        m.mix(&mut [[0.; 2]; 1]);
        c.room(0, None).unwrap();
        assert_eq!(c.response_stats(0), None);
        m.mix(&mut [[0.; 2]; 7200]);
        c.collect();
        assert_eq!(c.outstanding, 0);
    }

    #[test]
    fn another_room_reusing_the_recording_gets_its_own_load_limit() {
        let (mut c, mut m) = Mixer::new(RATE);
        let mut samples = vec![[0.; 2]; 144000];
        samples[0] = [0.5; 2];
        samples[134400] = [0.25; 2];
        let full = Response::from_samples(&samples, RATE).unwrap();
        let first = full.for_room();
        assert_ne!(first, full);
        assert_eq!(first.with_level(1.).unwrap(), first);
        c.monitor.measure(48000, 0.75);
        assert!((c.load() - 0.6).abs() < 1e-6);
        c.room(0, Some(Place::Response(first.clone()))).unwrap();
        m.mix(&mut vec![[0.; 2]; 72000]);
        assert_eq!(c.response_stats(0), Some((2., true)));
        c.monitor.measure(48000, 0.);
        assert!(c.load() < 0.5);
        c.room(0, Some(Place::Response(first.with_level(0.75).unwrap()))).unwrap();
        assert_eq!(c.response_stats(0), Some((2., true)));
        assert_eq!(c.responses, 1);

        let next = full.for_room().with_level(0.5).unwrap();
        c.room(0, Some(Place::Response(next))).unwrap();
        assert_eq!(c.response_stats(0), Some((3., false)));
        m.mix(&mut vec![[0.; 2]; 9600]);
        let air = Air { rooms: [1., 0.], ..Default::default() };
        let mut data = vec![[0.; 2]; 240];
        data[10] = [0.25; 2];
        c.play(Player { air, ..Default::default() }, Clip::generated(RATE, data).unwrap()).unwrap();
        let mut out = vec![[0.; 2]; 144000];
        m.mix(&mut out);
        assert!(out[134400..136000].iter().flatten().any(|x| x.abs() > 1e-4));
    }

    #[test]
    fn load_at_acceptance_caps_the_response_until_the_place_or_device_changes() {
        let (mut c, mut m) = Mixer::new(RATE);
        let long = Place::Response(Response::from_samples(&vec![[0.1; 2]; 144000], RATE).unwrap());
        assert_eq!(c.load(), 0.);
        c.monitor.measure(48000, 1.);
        assert!(c.load() > 0.5);
        c.room(0, Some(long.clone())).unwrap();
        assert_eq!(c.response_stats(0), Some((2., true)));
        c.monitor.measure(48000, 0.);
        assert!(c.load() < 0.5);
        c.room(0, Some(long.clone())).unwrap();
        assert_eq!(c.response_stats(0), Some((2., true)));
        assert_eq!(c.responses, 1);
        m.rate = 44100;
        m.mix(&mut [[0.; 2]; 512]);
        c.room(0, Some(long)).unwrap();
        assert_eq!(c.response_stats(0), Some((3., false)));
        c.room(0, Some(Place::Network(Reverb::HALL))).unwrap();
        assert_eq!(c.response_stats(0), None);
    }

    /// A knock and what a room answers while its response is replaced.
    fn answers(first: &Response, changes: &[(usize, &Response)], device: u32, frames: usize) -> Vec<Frame> {
        let (mut c, mut m) = Mixer::new(device);
        let mut knock = vec![[0.; 2]; 700];
        for (i, frame) in knock.iter_mut().enumerate() {
            *frame = [((i * 7919 % 997) as f32 / 498.5 - 1.) * 0.125; 2];
        }
        let air = Air { rooms: [1., 0.], ..Default::default() };
        let mut out = vec![[0.; 2]; frames];
        c.room(0, Some(Place::Response(first.clone()))).unwrap();
        m.mix(&mut out[..600]);
        c.play(Player { air, ..Default::default() }, Clip::generated(device, knock).unwrap()).unwrap();
        let mut done = 600;
        for &(at, response) in changes {
            crate::allocation::no_heap(|| out[done..at].chunks_mut(441).for_each(|part| m.mix(part)));
            c.room(0, Some(Place::Response(response.clone()))).unwrap();
            done = at;
        }
        crate::allocation::no_heap(|| out[done..].chunks_mut(441).for_each(|part| m.mix(part)));
        out
    }

    fn decibels(out: &[Frame], reference: &[Frame]) -> f64 {
        let difference: Vec<_> = out.iter().zip(reference).map(|(a, b)| [a[0] - b[0], a[1] - b[1]]).collect();
        assert!(energy(reference) > 1e-6);
        10. * (energy(&difference) / energy(reference)).max(1e-30).log10()
    }

    fn scene(seconds: f32) -> Response {
        let table = Energy { early: [[[200; 4]; 20]; 4], late: [[190; 92]; 4], from: [40, 0, -70] };
        let taps: [Bounce; 5] = std::array::from_fn(|i| Bounce {
            delay: 0.01 + i as f32 * 0.047,
            gain: [0.3, 0.2, 0.15, 0.1],
            from: if i % 2 == 0 { Vec3::RIGHT } else { Vec3::LEFT },
        });
        Response::from_energy(&table, &taps, RATE, seconds).unwrap()
    }

    /// A few returns, some of them in the late part.
    fn recording(times: &[(usize, Frame)]) -> Response {
        let mut samples = vec![[0.; 2]; times.last().unwrap().0 + 1];
        for &(time, frame) in times {
            samples[time] = frame;
        }
        Response::from_samples(&samples, RATE).unwrap()
    }

    #[test]
    fn an_equal_response_in_the_middle_of_a_tail_changes_nothing() {
        let response = scene(3.);
        for device in [48000, 44100, 96000, 8000] {
            let frames = device as usize * 2;
            let kept = answers(&response, &[], device, frames);
            // Every phase of the late part and places inside a block.
            for at in (0..9).map(|i| 1500 + i * 557) {
                let out = answers(&response, &[(at, &response.for_room())], device, frames);
                let db = decibels(&out[at..], &kept[at..]);
                assert!(db < -90., "replaced at {at}, {device} Hz: {db:.1} dB");
            }
        }
    }

    #[test]
    fn a_knock_just_before_a_replacement_rings_in_the_new_room() {
        let old = recording(&[(0, [1., 0.]), (15000, [0.5, 0.3])]);
        let new = recording(&[(0, [0.2, 0.6]), (9000, [0.3, 0.3]), (30000, [0.8, -0.4]), (100000, [0.5, 1.])]);
        let wanted = answers(&new, &[], RATE, 110000);
        for at in [1301, 1536, 2100, 3333, 4096, 5000] {
            let out = answers(&old, &[(at, &new)], RATE, 110000);
            // 150 ms for the beginning. At most two long blocks until the late
            // part is there and one in which it fades.
            let settled = at + 3 * 4096;
            let db = decibels(&out[settled..], &wanted[settled..]);
            assert!(db < -90., "replaced at {at}: {db:.1} dB");
        }
    }

    #[test]
    fn two_replacements_within_a_fade_keep_the_tail_for_the_last() {
        let first = recording(&[(0, [1., 0.]), (40000, [0.5, 0.3])]);
        let last = scene(2.5);
        let wanted = answers(&last, &[], RATE, 100000);
        for between in [0, 200, 3000, 7000] {
            let changes = [(1700, &scene(1.2)), (1700 + between, &first), (1900 + between, &last)];
            let out = answers(&first, &changes, RATE, 100000);
            let settled = 1900 + between + 6 * 4096;
            let db = decibels(&out[settled..], &wanted[settled..]);
            assert!(db < -90., "{between} frames between: {db:.1} dB");
        }
    }

    /// Moments in every phase of the late part. The last one needs the old response for longer than the fade.
    const MOMENTS: [usize; 5] = [30000, 30700, 32100, 33500, 33800];

    /// Replace one response by another on a steady send.
    fn replaced(old: &Response, new: &Response, at: usize) -> Vec<Frame> {
        let (mut c, mut m) = steady();
        c.room(0, Some(Place::Response(old.clone()))).unwrap();
        let mut out = vec![[0.; 2]; 60000];
        m.mix(&mut out[..at]);
        c.room(0, Some(Place::Response(new.clone()))).unwrap();
        // The old response goes back as soon as the late part has moved over.
        let (soon, rest) = out[at..].split_at_mut(16 * BLOCK);
        m.mix(soon);
        c.collect();
        assert_eq!(c.responses, 1);
        m.mix(rest);
        out
    }

    fn largest_step(out: &[Frame]) -> f32 {
        out.windows(2).flat_map(|p| [0, 1].map(|ear| (p[1][ear] - p[0][ear]).abs())).fold(0., f32::max)
    }

    #[test]
    fn a_long_tail_changes_without_a_hole_or_a_step() {
        // Left and right share a steady send. What one loses the other gains.
        let old = recording(&[(0, [1., 0.]), (20000, [1., 0.])]);
        let new = recording(&[(0, [0., 1.]), (20000, [0., 1.])]);
        for at in MOMENTS {
            let out = replaced(&old, &new, at);
            let full = out[at - 1][0] - 0.125;
            assert!(full > 0.08);
            for (i, frame) in out[at..].iter().enumerate() {
                let sum = frame[0] + frame[1] - 0.25;
                assert!((sum - full).abs() < 1e-5, "{sum} instead of {full}, {i} frames after {at}");
            }
            assert!(largest_step(&out[at - 1..]) < 4e-5, "replaced at {at}");
            assert!(out[59999][0] == 0.125);
        }
    }

    #[test]
    fn a_late_part_comes_and_goes_without_a_step() {
        let long = |frame| recording(&[(0, frame), (20000, frame)]);
        let short = |frame| recording(&[(0, frame)]);
        for (old, new, level) in
            [(long([1., 0.]), short([0., 1.]), 0.0625), (short([1., 0.]), long([0., 1.]), 0.125 * 0.5f32.sqrt())]
        {
            for at in MOMENTS {
                let out = replaced(&old, &new, at);
                let step = largest_step(&out[at - 1..]);
                assert!(step < 4e-5, "replaced at {at}, step {step}");
                let [left, right] = out[59999];
                assert!(left == 0.125 && (right - 0.125 - level).abs() < 1e-6, "{left} {right}");
            }
        }
    }

    #[test]
    fn a_late_part_keeps_the_level_of_the_response_that_made_it() {
        let dry = recording(&[(0, [0., 1.])]);
        // Nothing sounded in the old room, so nothing may come from it.
        for at in MOMENTS.map(|at| at - 25000) {
            let out = answers(&scene(3.).with_level(0.).unwrap(), &[(at, &dry)], RATE, 40000);
            let peak = out[at..].iter().flatten().fold(0f32, |peak, x| peak.max(x.abs()));
            assert!(peak < 1e-6, "{peak} from a silent room replaced at {at}");
        }
        let long = recording(&[(0, [1., 0.]), (20000, [1., 0.])]);
        let place = |response: &Response, level| Some(Place::Response(response.with_level(level).unwrap()));
        for at in MOMENTS {
            // A level that still glides reaches its end in the late part too.
            let (mut c, mut m) = steady();
            c.room(0, place(&long, 1.)).unwrap();
            let mut out = vec![[0.; 2]; 60000];
            m.mix(&mut out[..at]);
            c.room(0, place(&long, 0.)).unwrap();
            c.room(0, place(&dry, 1.)).unwrap();
            m.mix(&mut out[at..]);
            assert!(largest_step(&out[at - 1..]) < 2.5e-4);
            let left = out[at + 512..].iter().fold(0f32, |peak, x| peak.max((x[0] - 0.125).abs()));
            assert!(left < 1e-6, "{left} after the level went to zero at {at}");

            // The new level holds for what the new response makes, at any time.
            for after in [100, 3000, 9000, 13000] {
                let (mut c, mut m) = steady();
                c.room(0, place(&long, 0.5)).unwrap();
                let mut out = vec![[0.; 2]; 60000];
                m.mix(&mut out[..at]);
                assert!((out[at - 1][0] - 0.125 - 0.0625 * 0.5f32.sqrt()).abs() < 1e-6);
                let next = long.for_room();
                c.room(0, place(&next, 1.)).unwrap();
                m.mix(&mut out[at..at + after]);
                c.room(0, place(&next, 0.)).unwrap();
                m.mix(&mut out[at + after..]);
                let step = largest_step(&out[at - 1..]);
                assert!(step < 2.5e-4, "level {after} frames after {at}, step {step}");
                assert_eq!(out[at + 13000 + 600], [0.125; 2]);
            }
        }
    }

    #[test]
    fn a_slot_forgets_what_it_heard_only_after_none() {
        // The knock comes back after 1.5 s, long after each change.
        let old = recording(&[(0, [1., 0.]), (70000, [1., 0.])]);
        let new = recording(&[(0, [0., 1.]), (72000, [0., 1.])]);
        let other = recording(&[(0, [1., 1.])]);
        let (old, new, other) = (Some(&old), Some(&new), Some(&other));
        // Requests with the frames to mix before each of them.
        type Request<'a> = (usize, Option<&'a Response>);
        let cases: [(&[Request], bool); 9] = [
            (&[(0, new)], true),
            (&[(0, other), (0, new)], true),
            (&[(0, other), (1000, new)], true),
            (&[(0, None), (0, new)], false),
            (&[(0, None), (0, other), (0, new)], false),
            (&[(0, None), (1000, new)], false),
            (&[(0, None), (9000, new)], false),
            (&[(0, other), (1000, None), (0, new)], false),
            (&[(0, other), (1000, None), (0, other), (500, new)], false),
        ];
        for (which, (requests, kept)) in cases.into_iter().enumerate() {
            let (mut c, mut m) = Mixer::new(RATE);
            let air = Air { rooms: [1., 0.], ..Default::default() };
            let clip = Clip::generated(RATE, vec![[0.125; 2]; 700]).unwrap();
            let mut out = vec![[0.; 2]; 100000];
            let place = |response: Option<&Response>| response.map(|r| Place::Response(r.for_room()));
            c.room(0, place(old)).unwrap();
            c.play(Player { air, ..Default::default() }, clip.clone()).unwrap();
            m.mix(&mut out[..5000]);
            for &(frames, response) in requests {
                crate::allocation::no_heap(|| m.mix(&mut out[..frames]));
                c.room(0, place(response)).unwrap();
            }
            crate::allocation::no_heap(|| m.mix(&mut out[..30000]));
            crate::allocation::no_heap(|| m.mix(&mut out));
            let peak = out.iter().flatten().fold(0f32, |peak, x| peak.max(x.abs()));
            assert_eq!(peak > 0.01, kept, "case {which}, peak {peak}");
            assert!(kept || peak < 1e-7, "case {which}, peak {peak}");

            // It is forgotten once. The next direct change keeps the tail again.
            c.play(Player { air, ..Default::default() }, clip).unwrap();
            m.mix(&mut out[..5000]);
            c.room(0, place(new)).unwrap();
            m.mix(&mut out[..30000]);
            m.mix(&mut out);
            assert!(out.iter().any(|frame| frame[1] > 0.01), "case {which}");
        }
    }
}
