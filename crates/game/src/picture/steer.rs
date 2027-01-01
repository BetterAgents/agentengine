//! The scene in the window of a person gets fewer rows while the card is too slow, see [`Sky::render_least`]. What decides
//! is the card's own time for whole pictures and no clock, so the same times give the same steps.
use std::time::Duration;

/// Of the full height. Each step is about a third less work than the one before.
const STEPS: [f64; 4] = [1., 5. / 6., 2. / 3., 0.5];
/// Seconds between two pictures. A faster display does not ask for more, and a slower one cannot show them.
const PERIOD: f64 = 1. / 60.;
/// The part of them that the card may take. Not less: macOS slows a card down until its work just fits, and then it takes
/// 14.3 of 16.7 milliseconds, with little to do too.
const MOST: f64 = 0.95;
/// Up again when the card would need less than this part, by what it takes now.
const ROOM: f64 = 0.7;
/// A step down has helped if it saves this part of what it would save with all of the work in the pixels. Else shadows,
/// triangles or another program are slow, and the picture gets its rows back.
const HELPED: f64 = 0.2;
/// Pictures whose times count. The middle one decides, so a few slow ones change nothing.
const SEEN: usize = 20;
/// Pictures after a step that do not count: the first of them makes its textures.
const SETTLE: u32 = 10;
/// Pictures before something is tried that the times do not promise: a step up, because a card that has little to do runs
/// slower and then everything seems to take long, or a step down that has not helped before. After each try that was
/// wrong it waits twice as long, up to `LONGEST`, which is two minutes.
const TRY: u32 = 600;
const LONGEST: u32 = 7200;

/// How the height of the scene changes. One for the whole window, however many views it shows.
#[derive(Debug)]
pub(crate) struct Steering {
    step: usize,
    times: Vec<Duration>,
    /// Since the last step.
    pictures: u32,
    /// In a row, with room for a step up.
    calm: u32,
    /// How long it waits before a step up is tried.
    up: u32,
    /// The same for a step down, once one has not helped. 0 is at once.
    down: u32,
    last: Last,
}

/// What the last step was, as long as nobody knows whether it was right.
#[derive(Debug, PartialEq)]
enum Last {
    Settled,
    Up,
    /// With the seconds that the card took before.
    Down(f64),
    /// A step down that seemed to be of no use was taken back. With the seconds that the card took there: if the scene
    /// became heavier just then, it was of use after all.
    Back(f64),
}

impl Default for Steering {
    fn default() -> Self {
        Self { step: 0, times: Vec::new(), pictures: 0, calm: 0, up: TRY, down: 0, last: Last::Settled }
    }
}

impl Steering {
    /// Of the full height, for [`Shot::steered`](super::Shot::steered).
    pub fn part(&self) -> f64 {
        STEPS[self.step]
    }

    /// The card has finished a picture of the window in this time. It never goes below `lowest` of the full height.
    /// `refresh` is how many seconds the display shows a picture. `busy` puts a step off.
    pub fn saw(&mut self, whole: Duration, lowest: f64, refresh: f64, busy: bool) {
        self.pictures = self.pictures.saturating_add(1);
        if self.pictures <= SETTLE {
            return;
        }
        if self.times.len() == SEEN {
            self.times.remove(0);
        }
        self.times.push(whole);
        if self.times.len() < SEEN || busy {
            return;
        }
        let mut times = self.times.clone();
        times.sort_unstable();
        let now = times[SEEN / 2].as_secs_f64();
        let period = refresh.max(PERIOD);
        let is_slow = now > MOST * period;
        let helped = |step: usize, before: f64, after: f64| {
            let rows = STEPS[step + 1].max(lowest) / STEPS[step];
            after < before * (1. - HELPED * (1. - rows * rows))
        };
        match self.last {
            Last::Down(before) if !helped(self.step - 1, before, now) => {
                self.down = longer(self.down);
                return self.go(self.step - 1, Last::Back(now));
            }
            Last::Down(_) => (self.last, self.down) = (Last::Settled, 0),
            Last::Back(less) => {
                self.last = Last::Settled;
                if is_slow && helped(self.step, now, less) {
                    self.down = 0;
                }
            }
            Last::Up if is_slow => (self.last, self.up) = (Last::Settled, longer(self.up)),
            Last::Up if self.pictures > TRY => (self.last, self.up) = (Last::Settled, TRY),
            _ => {}
        }
        if is_slow {
            self.calm = 0;
            if STEPS[self.step] > lowest && self.step + 1 < STEPS.len() && self.pictures >= self.down {
                self.go(self.step + 1, Last::Down(now));
            }
        } else if self.step > 0 {
            // As if all of the work were in the pixels, so it is rather too much.
            let more = STEPS[self.step - 1] / self.part().max(lowest);
            self.calm = if now * more * more < ROOM * period { self.calm + 1 } else { 0 };
            // With room it waits a fifth as long.
            if self.calm >= self.up / 5 || self.pictures >= self.up {
                self.go(self.step - 1, Last::Up);
            }
        }
    }

    fn go(&mut self, step: usize, last: Last) {
        (self.step, self.last) = (step, last);
        self.times.clear();
        (self.pictures, self.calm) = (0, 0);
    }
}

fn longer(wait: u32) -> u32 {
    (wait * 2).clamp(TRY, LONGEST)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that needs so many seconds for the full height, and a part of them whatever the height is.
    #[derive(Clone, Copy)]
    struct Card {
        full: f64,
        fixed: f64,
        /// How long a display shows a picture.
        refresh: f64,
        /// It slows down until its work takes this part of that time, if it can. 0 is never.
        rests: f64,
        number: u32,
    }
    impl Card {
        fn time(&mut self, part: f64) -> Duration {
            self.number += 1;
            let time = self.full * (self.fixed + (1. - self.fixed) * part * part);
            // At the slowest it takes two and a half times as long.
            let time = time.max((self.rests * self.refresh).min(time * 2.5));
            Duration::from_secs_f64(time * (1. + f64::from(self.number * 7 % 13) * 0.002))
        }
    }
    fn card(full: f64) -> Card {
        Card { full, fixed: 0.2, refresh: 1. / 60., rests: 0., number: 0 }
    }
    /// As macOS does it.
    fn mac(full: f64) -> Card {
        Card { rests: 0.85, ..card(full) }
    }
    /// The steps that it takes in so many pictures, each with the number of its picture.
    fn play(steering: &mut Steering, mut card: Card, pictures: u32, lowest: f64) -> Vec<(u32, usize)> {
        let mut steps = Vec::new();
        for i in 0..pictures {
            let before = steering.step;
            steering.saw(card.time(steering.part().max(lowest)), lowest, card.refresh, false);
            if steering.step != before {
                steps.push((i, steering.step));
            }
        }
        steps
    }
    fn which(steps: &[(u32, usize)]) -> Vec<usize> {
        steps.iter().map(|(_, step)| *step).collect()
    }
    /// How many of so many pictures were not at this step.
    fn elsewhere(steps: &[(u32, usize)], step: usize, pictures: u32) -> u32 {
        let ends = steps.iter().skip(1).map(|(i, _)| *i).chain([pictures]);
        steps.iter().zip(ends).filter(|((_, now), _)| *now != step).map(|((from, _), to)| to - from).sum()
    }

    const HOUR: u32 = 60 * 60 * 60;

    #[test]
    fn a_fast_card_is_left_alone_and_a_slow_one_gets_fewer_rows_at_once() {
        for card in [card(0.012), mac(0.002), mac(0.012), mac(0.0155)] {
            assert_eq!(play(&mut Steering::default(), card, HOUR, 0.5), []);
        }
        for card in [card(0.0225), mac(0.0225)] {
            let mut steering = Steering::default();
            play(&mut steering, mac(0.01), 1000, 0.5);
            // 22.5 ms at the full height, 17 at the first step, 12.5 at the second.
            let steps = play(&mut steering, card, 100, 0.5);
            assert_eq!(which(&steps), [1, 2]);
            assert!(steps[0].0 < 15 && steps[1].0 < 50, "{steps:?}");
        }
        // One that is hopelessly slow ends at the last one and stays there.
        let mut steering = Steering::default();
        play(&mut steering, card(0.1), 200, 0.5);
        assert_eq!(play(&mut steering, card(0.1), HOUR, 0.5), []);
        assert_eq!(steering.part(), 0.5);
    }

    #[test]
    fn it_does_not_go_up_and_down_for_ever() {
        for card in [card(0.0225), mac(0.0225), mac(0.018)] {
            let mut steering = Steering::default();
            let steps = play(&mut steering, card, HOUR, 0.5);
            let ups: Vec<u32> = steps.windows(2).filter(|two| two[1].1 < two[0].1).map(|two| two[1].0).collect();
            // Each try is later after the one before, and then there is one in two minutes, which takes half a second.
            assert!((5..36).contains(&ups.len()), "{ups:?}");
            assert!(ups.last().unwrap() - ups[ups.len() - 2] >= LONGEST, "{ups:?}");
            assert!(elsewhere(&steps, steering.step, HOUR) < HOUR / 150, "{steps:?}");
        }
    }

    #[test]
    fn what_was_slow_gets_sharp_again() {
        // After five seconds and after an hour, also on a card that rests, where only a try can tell.
        for (slow, most) in [(300, 2500), (HOUR, LONGEST + 2500)] {
            for fast in [card(0.007), mac(0.007), mac(0.002)] {
                let mut steering = Steering::default();
                play(&mut steering, mac(0.03), slow, 0.5);
                assert!(steering.step > 1);
                play(&mut steering, fast, most, 0.5);
                assert_eq!(steering.step, 0, "{slow}");
                assert_eq!(play(&mut steering, fast, 10_000, 0.5), []);
            }
        }
    }

    #[test]
    fn rows_are_not_given_away_for_nothing() {
        // Nearly all of it is in shadows, or the processor makes 30 pictures in a second and lets the card rest.
        let shadows = Card { fixed: 0.9, ..card(0.03) };
        let rests = Card { rests: 1.7, ..card(0.016) };
        for card in [shadows, rests] {
            let mut steering = Steering::default();
            let steps = play(&mut steering, card, HOUR, 0.5);
            assert!(steps.iter().all(|(_, step)| *step < 2), "{steps:?}");
            assert!(elsewhere(&steps, 0, HOUR) < HOUR / 100, "{steps:?}");
        }
    }

    #[test]
    fn a_step_while_the_scene_gets_heavier_is_not_taken_for_useless() {
        let mut steering = Steering::default();
        play(&mut steering, card(0.012), 100, 0.5);
        for i in 0..90 {
            play(&mut steering, card(0.012 + 0.0004 * f64::from(i)), 1, 0.5);
        }
        play(&mut steering, card(0.048), 200, 0.5);
        assert_eq!(steering.part(), 0.5);
    }

    #[test]
    fn a_slower_display_gives_the_card_more_time() {
        for refresh in [1. / 50., 1. / 30.] {
            let card = Card { refresh, ..mac(0.9 * refresh) };
            assert_eq!(play(&mut Steering::default(), card, HOUR, 0.5), []);
        }
    }

    #[test]
    fn single_slow_pictures_change_nothing_and_a_busy_renderer_is_not_disturbed() {
        let mut steering = Steering::default();
        let mut card = card(0.01);
        for i in 0..1000 {
            let time = if i % 5 == 0 { Duration::from_millis(50 + i) } else { card.time(1.) };
            steering.saw(time, 0.5, PERIOD, false);
        }
        (0..1000).for_each(|_| steering.saw(Duration::from_millis(40), 0.5, PERIOD, true));
        assert_eq!(steering.step, 0);
        steering.saw(Duration::from_millis(40), 0.5, PERIOD, false);
        assert_eq!(steering.step, 1);
    }

    #[test]
    fn it_stops_where_the_floor_is_reached() {
        let mut steering = Steering::default();
        play(&mut steering, card(0.1), 1000, 0.8);
        assert_eq!(steering.part(), STEPS[2], "the first step below 0.8 and no further");
    }
}
