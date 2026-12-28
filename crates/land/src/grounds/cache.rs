//! One computation per input across all clones. A burst of work in a single
//! tick has the same bounds as a long walk, even with no calls to grounds().
use super::{Cover, Field, Thing};
use agentengine_core::Result;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const ENTRIES: usize = 128;
const BYTES: usize = 48 << 20;

pub(super) trait Cost {
    fn bytes(&self) -> usize;
}

impl Cost for Result<Arc<Field>> {
    fn bytes(&self) -> usize {
        match self {
            Ok(field) => {
                let edge = field.tile.as_ref().map_or(0, |_| 8 * (field.columns + field.rows + 2) as usize);
                4 * (field.heights.capacity() + field.paint.capacity()) + edge
            }
            // A diagnostic may name an owner in a different snapshot.
            // Only keep successfully prepared data.
            Err(_) => usize::MAX,
        }
    }
}

impl Cost for Arc<Vec<Thing>> {
    fn bytes(&self) -> usize {
        self.capacity() * size_of::<Thing>()
    }
}

impl Cost for Arc<Cover> {
    fn bytes(&self) -> usize {
        self.bytes.capacity() + self.moisture.capacity()
    }
}

type List<T> = VecDeque<(u64, Arc<OnceLock<T>>)>;

#[derive(Clone)]
pub(super) struct Kept<T>(Arc<Mutex<List<T>>>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T: Clone + Cost> Kept<T> {
    pub(super) fn get(&self, hash: u64, make: impl FnOnce() -> T) -> T {
        let slot = {
            let mut list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let known = list.iter().position(|(key, _)| *key == hash).and_then(|i| list.remove(i));
            let (_, slot) = known.unwrap_or_default();
            list.push_front((hash, slot.clone()));
            list.truncate(ENTRIES);
            slot
        };
        // Release the list before computing a field or waiting for the same input.
        if let Some(value) = slot.get() {
            return value.clone();
        }
        let value = slot.get_or_init(make).clone();
        let mut list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut left = BYTES;
        list.retain(|(_, slot)| {
            let cost = slot.get().map_or(0, Cost::bytes);
            if cost > left {
                return false;
            }
            left -= cost;
            true
        });
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone)]
    struct Item(Arc<usize>);

    impl Cost for Item {
        fn bytes(&self) -> usize {
            *self.0
        }
    }

    #[test]
    fn clones_requesting_one_input_get_one_allocation() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let count = AtomicUsize::new(0);
        let cache = Kept::default();
        let items = agentengine_core::jobs::map(&[(); 24], |_| {
            cache.clone().get(7, || {
                count.fetch_add(1, Ordering::Relaxed);
                Item(Arc::new(12))
            })
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(items.iter().all(|item| Arc::ptr_eq(&items[0].0, &item.0)));
    }

    #[test]
    fn the_byte_limit_drops_the_least_recent_input_even_with_only_three_entries() {
        let cache = Kept::default();
        let load = |key| cache.get(key, || Item(Arc::new(BYTES / 2)));
        let first = load(1);
        let second = Arc::downgrade(&load(2).0);
        assert!(Arc::ptr_eq(&first.0, &cache.clone().get(1, || unreachable!()).0));
        let third = load(3);
        assert!(second.upgrade().is_none());
        assert!(Arc::ptr_eq(&first.0, &load(1).0));
        assert!(Arc::ptr_eq(&third.0, &load(3).0));
    }
}
