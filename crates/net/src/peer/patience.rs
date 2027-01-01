//! How long to wait for the other side. A computer that stands still itself, because a disk does not answer or because
//! others have the processors, hears nobody. That says nothing about the others, so this time does not count.
use std::{
    future::Future,
    pin::pin,
    time::{Duration, Instant},
};

/// The most that counts between two looks.
const LOOK: Duration = Duration::from_millis(250);

/// The time since it was made, of which each pause between two calls of `spent` counts for a quarter of a second at most.
pub struct Patience {
    last: Instant,
    spent: Duration,
}
impl Default for Patience {
    fn default() -> Self {
        Self { last: Instant::now(), spent: Duration::ZERO }
    }
}
impl Patience {
    /// Call it at every step of whatever waits.
    pub fn spent(&mut self) -> Duration {
        self.at(Instant::now())
    }
    fn at(&mut self, now: Instant) -> Duration {
        self.spent += now.saturating_duration_since(self.last).min(LOOK);
        self.last = now;
        self.spent
    }
}

/// What `work` gives, or nothing if it takes longer than `limit`. If this thread stood still, the rest of the limit is
/// still there, in which it can take what has come meanwhile.
pub(super) async fn within<T>(limit: Duration, work: impl Future<Output = T>) -> Option<T> {
    const LOOKS: u32 = 20;
    let mut work = pin!(work);
    for _ in 0..LOOKS {
        if let Ok(done) = tokio::time::timeout(limit / LOOKS, &mut work).await {
            return Some(done);
        }
    }
    None
}

#[test]
fn a_pause_of_this_computer_is_not_the_silence_of_another() {
    let start = Instant::now();
    let mut patience = Patience { last: start, spent: Duration::ZERO };
    let at = |ms| start + Duration::from_millis(ms);
    assert_eq!(patience.at(at(16)), Duration::from_millis(16));
    assert_eq!(patience.at(at(11_016)), Duration::from_millis(266));
    assert_eq!(patience.at(at(11_016)), Duration::from_millis(266));
    for tick in 1..=600 {
        patience.at(at(11_016 + tick * 16));
    }
    assert_eq!(patience.at(at(20_616)), Duration::from_millis(9866));
}

#[tokio::test]
async fn a_limit_outlasts_a_thread_that_stood_still() {
    let limit = Duration::from_millis(500);
    // What is there only after another thread and another turn of the runtime, as the answer of a file or a socket is.
    let work = async {
        std::thread::sleep(limit * 2);
        tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(1))).await.is_ok()
    };
    assert_eq!(within(limit, work).await, Some(true));
    assert_eq!(within(limit, std::future::pending::<()>()).await, None);
}
