//! Counts the rounds of loops that a file can make long, so that a test sees how they grow.
#[cfg(test)]
thread_local!(static COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

#[inline(always)]
pub(crate) fn step() {
    #[cfg(test)]
    COUNT.set(COUNT.get() + 1);
}

/// How many steps this takes.
#[cfg(test)]
pub(crate) fn of(work: impl FnOnce()) -> usize {
    let before = COUNT.get();
    work();
    COUNT.get() - before
}
