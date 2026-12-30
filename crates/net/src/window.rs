//! How much of the control stream may be on its way to a guest. What is on its way stands before every later event, so
//! it should be no more than the link carries in two round trips. Only numbers go in: no clock and no connection.

/// On a thin link this is what one event waits for. It is enough for 8 kB in every tick at 60 ms.
pub const LEAST: u32 = 32 * 1024;
/// A megabyte in a second needs this at 125 ms.
pub const MOST: u32 = 256 * 1024;

/// `P` tells one path from another. Times are in seconds.
pub struct Window<P> {
    path: Option<P>,
    /// The shortest round trip on this path. While the link is full, the present one also counts what waits in it.
    trip: f64,
    /// The largest number of bytes in a second lately. It fades to about a third in a second.
    rate: f64,
}
impl<P: PartialEq> Window<P> {
    pub fn new() -> Self {
        Self { path: None, trip: 0., rate: 0. }
    }
    /// The time until the next measurement. A shorter one would not see what a whole window brings.
    pub fn pause(&self) -> f64 {
        self.trip.clamp(0.05, 1.)
    }
    /// The next size, after `bytes` came in `took`.
    pub fn next(&mut self, path: P, trip: f64, bytes: u64, took: f64) -> u32 {
        // Another path has its own round trip, which can be longer.
        if self.path.as_ref() != Some(&path) {
            (self.path, self.trip) = (Some(path), trip);
        }
        self.trip = self.trip.min(trip);
        let left = self.rate * (1. - took).max(0.);
        self.rate = left.max(bytes as f64 / took.max(0.001));
        (2. * self.rate * self.trip).clamp(LEAST.into(), MOST.into()) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guest on a link that carries `rate` bytes in a second, with a host that wants to send `wish`.
    struct Line {
        window: Window<u8>,
        size: u32,
    }
    impl Line {
        fn new() -> Self {
            Self { window: Window::new(), size: LEAST }
        }
        fn run(&mut self, path: u8, trip: f64, rate: f64, wish: f64, seconds: f64) -> u32 {
            // The first packets on a path find the link empty.
            self.size = self.window.next(path, trip, 0, 0.05);
            let mut time = 0.;
            while time < seconds {
                let took = self.window.pause();
                // What waits in the link makes the round trip longer.
                let now = trip.max(f64::from(self.size) / rate);
                let bytes = wish.min(rate).min(0.9 * f64::from(self.size) / now) * took;
                self.size = self.window.next(path, now, bytes as u64, took);
                time += took;
            }
            self.size
        }
    }
    const FAST: f64 = 5e6;

    #[test]
    fn a_good_link_gets_what_two_round_trips_carry() {
        // 1.3, 5 and 20 kB in a tick.
        for (trip, wish) in [(0.06, 78e3), (0.06, 1.2e6), (0.15, 3e5), (0.15, 1.2e6)] {
            let size = Line::new().run(0, trip, FAST, wish, 1.);
            assert!(f64::from(size) >= 1.3 * wish * trip, "{trip} {wish}: {size}");
        }
        assert_eq!(Line::new().run(0, 0.001, FAST, 5e6, 1.), LEAST);
    }

    #[test]
    fn a_thin_link_keeps_the_least() {
        for kbit in [300., 600., 1300.] {
            let size = Line::new().run(0, 0.06, kbit * 125., FAST, 20.);
            assert_eq!(size, LEAST, "{kbit}");
        }
    }

    #[test]
    fn it_comes_down_when_the_link_becomes_thin() {
        let mut line = Line::new();
        assert_eq!(line.run(0, 0.06, FAST, FAST, 1.), MOST);
        assert_eq!(line.run(0, 0.06, 75e3, FAST, 3.), LEAST);
        assert_eq!(line.run(0, 0.06, FAST, FAST, 1.), MOST);
    }

    #[test]
    fn a_longer_way_starts_its_own_round_trip() {
        let mut line = Line::new();
        for (path, trip) in [(0, 0.02), (1, 0.15), (0, 0.02)] {
            let size = line.run(path, trip, FAST, 6e5, 3.);
            assert_eq!(size, (1.2e6 * trip).max(LEAST.into()) as u32, "{path}");
        }
    }

    #[test]
    fn after_a_pause_a_burst_soon_has_the_whole_window() {
        let mut line = Line::new();
        assert_eq!(line.run(0, 0.15, FAST, 1.2e6, 1.), MOST);
        assert_eq!(line.run(0, 0.15, FAST, 0., 5.), LEAST);
        assert_eq!(line.run(0, 0.15, FAST, 1.2e6, 0.7), MOST);
    }
}
