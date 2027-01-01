//! The scene in the window of a person gets fewer rows while the card is too slow, see [`Sky::render_least`]. What decides
//! is the card's own time for whole pictures and no clock, so the same times give the same steps.
use std::time::Duration;

/// Of the full height. Each step is about a third less work than the one before.
const STEPS: [f64; 4] = [1., 5. / 6., 2. / 3., 0.5];
/// Seconds that the card may take, a little less than a sixtieth. A faster display does not ask for more. Not less: macOS
/// slows a card down until its work just fits, and then it takes 14.3 of 16.7 milliseconds, with little to do too.
const MOST: f64 = 0.95 / 60.;
/// Up again when the card would need less than this by what it takes now.
const ROOM: f64 = 0.7 / 60.;
/// Pictures whose times count. The middle one decides, so a few slow ones change nothing.
const SEEN: usize = 20;
/// Pictures after a step that do not count: their times come late, and the first of them makes its textures.
const SETTLE: u32 = 10;
/// Pictures with room before a step up.
const CALM: u32 = 120;
/// Pictures before a step up is tried although the times say that there is no room: a card that has little to do runs
/// slower, and then everything seems to take long. After each try that was wrong it waits twice as long.
const TRY: u32 = 600;

/// How the height of the scene changes. One for the whole window, however many views it shows.
#[derive(Debug)]
pub(crate) struct Steering {
    step: usize,
    times: Vec<Duration>,
    last: Duration,
    /// Since the last step.
    pictures: u32,
    calm: u32,
    patience: u32,
    /// The last step was a try.
    tries: bool,
}

impl Default for Steering {
    fn default() -> Self {
        Self { step: 0, times: Vec::new(), last: Duration::ZERO, pictures: 0, calm: 0, patience: TRY, tries: false }
    }
}

impl Steering {
    /// Of the full height, for [`Shot::steered`](super::Shot::steered).
    pub fn part(&self) -> f64 {
        STEPS[self.step]
    }

    /// The card has finished a picture in this time. It never goes below `lowest` of the full height.
    pub fn saw(&mut self, whole: Duration, lowest: f64) {
        // While no new picture is finished, the last time is told again.
        if std::mem::replace(&mut self.last, whole) == whole {
            return;
        }
        self.pictures = self.pictures.saturating_add(1);
        if self.pictures <= SETTLE {
            return;
        }
        if self.times.len() == SEEN {
            self.times.remove(0);
        }
        self.times.push(whole);
        if self.times.len() < SEEN {
            return;
        }
        let mut times = self.times.clone();
        times.sort_unstable();
        let now = times[SEEN / 2].as_secs_f64();
        if self.pictures > TRY && std::mem::take(&mut self.tries) {
            // It was right.
            self.patience = TRY;
        }
        if now > MOST {
            self.calm = 0;
            if STEPS[self.step] > lowest && self.step + 1 < STEPS.len() {
                if self.tries {
                    self.patience = self.patience.saturating_mul(2);
                }
                self.go(self.step + 1, false);
            }
            return;
        }
        if self.step == 0 {
            return;
        }
        // As if all of the work were in the pixels, so it is rather too much.
        let more = STEPS[self.step - 1].min(1.) / self.part().max(lowest);
        self.calm = if now * more * more < ROOM { self.calm + 1 } else { 0 };
        if self.calm >= CALM {
            self.patience = TRY;
            self.go(self.step - 1, false);
        } else if self.pictures >= self.patience {
            self.go(self.step - 1, true);
        }
    }

    fn go(&mut self, step: usize, tries: bool) {
        (self.step, self.tries) = (step, tries);
        self.times.clear();
        (self.pictures, self.calm) = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card that needs so many seconds for the full height, and a part of them whatever the height is.
    struct Card {
        full: f64,
        fixed: f64,
        /// Below this load it runs at half its speed.
        lazy: f64,
        number: u32,
    }
    impl Card {
        fn time(&mut self, part: f64) -> Duration {
            self.number += 1;
            let time = self.full * (self.fixed + (1. - self.fixed) * part * part);
            let time = if time * 60. < self.lazy { time * 2. } else { time };
            // No two times are alike.
            Duration::from_secs_f64(time * (1. + f64::from(self.number * 7 % 13) * 0.002))
        }
    }
    fn card(full: f64) -> Card {
        Card { full, fixed: 0.2, lazy: 0., number: 0 }
    }
    /// The steps that it takes in so many pictures, each with the number of its picture.
    fn play(steering: &mut Steering, card: &mut Card, pictures: u32, lowest: f64) -> Vec<(u32, usize)> {
        let mut steps = Vec::new();
        for i in 0..pictures {
            let before = steering.step;
            steering.saw(card.time(steering.part().max(lowest)), lowest);
            if steering.step != before {
                steps.push((i, steering.step));
            }
        }
        steps
    }

    #[test]
    fn a_fast_card_is_left_alone_and_a_slow_one_gets_fewer_rows_at_once() {
        let mut steering = Steering::default();
        assert_eq!(play(&mut steering, &mut card(0.012), 10_000, 0.5), []);
        // Half a second later it fits: 20 ms at full height, 15.1 at the first step, 11.1 at the second.
        let steps = play(&mut steering, &mut card(0.02), 100, 0.5);
        assert_eq!(steps.iter().map(|(_, step)| *step).collect::<Vec<_>>(), [1, 2]);
        assert!(steps[0].0 < 30, "{steps:?}");
        // One that is hopelessly slow ends at the last one and stays there.
        play(&mut steering, &mut card(0.1), 200, 0.5);
        assert_eq!(play(&mut steering, &mut card(0.1), 10_000, 0.5), []);
        assert_eq!(steering.part(), 0.5);
    }

    #[test]
    fn it_does_not_go_up_and_down_for_ever() {
        let mut steering = Steering::default();
        let steps = play(&mut steering, &mut card(0.02), 60 * 60 * 30, 0.5);
        // Each try is twice as long after the one before: a handful in half an hour.
        assert!(steps.len() < 20, "{steps:?}");
        let ups: Vec<u32> = steps.iter().filter(|(_, step)| *step == 1).map(|(i, _)| *i).skip(1).collect();
        assert!(ups.windows(3).all(|three| three[2] - three[1] > (three[1] - three[0]) * 3 / 2), "{ups:?}");
    }

    #[test]
    fn what_was_slow_for_a_while_gets_sharp_again() {
        for lazy in [0., 0.9] {
            let mut steering = Steering::default();
            play(&mut steering, &mut card(0.03), 300, 0.5);
            assert!(steering.step > 1);
            // Also on a card that runs slowly because it has little to do: there only a try can tell.
            let mut card = Card { lazy, ..card(0.007) };
            play(&mut steering, &mut card, 3000, 0.5);
            assert_eq!(steering.step, 0, "{lazy}");
            assert_eq!(play(&mut steering, &mut card, 10_000, 0.5), []);
        }
    }

    #[test]
    fn a_single_slow_picture_and_a_time_that_is_told_again_change_nothing() {
        let mut steering = Steering::default();
        let mut card = card(0.01);
        for i in 0..1000 {
            let time = if i % 5 == 0 { Duration::from_millis(50 + i) } else { card.time(1.) };
            steering.saw(time, 0.5);
        }
        (0..1000).for_each(|_| steering.saw(Duration::from_millis(40), 0.5));
        assert_eq!(steering.step, 0);
    }

    #[test]
    fn it_stops_where_the_floor_is_reached() {
        let mut steering = Steering::default();
        play(&mut steering, &mut card(0.1), 1000, 0.8);
        assert_eq!(steering.part(), STEPS[2], "the first step below 0.8 and no further");
    }
}
