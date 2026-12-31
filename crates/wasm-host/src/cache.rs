//! What the instances of a module share.

use std::{
    collections::HashMap,
    mem,
    sync::{Arc, PoisonError, RwLock},
};

/// How many bytes each half of a cache may have. For the hills, that's about 2,000 height maps.
const HALF_BYTES: usize = 32 << 20;
/// About what storing a value costs besides its own bytes, so that tiny ones are limited too.
const ENTRY_BYTES: usize = 100;

type Values = HashMap<Box<[u8]>, Arc<[u8]>>;

/// Values under keys, both only bytes. A value never changes once it's there, but may be dropped.
///
/// It has two halves. New values go in the first one. When that's full, it replaces the second one,
/// whose values are dropped. So at least the most recent half is always there.
#[derive(Default)]
pub struct SharedCache(RwLock<Halves>);

#[derive(Default)]
struct Halves {
    new: Values,
    new_bytes: usize,
    old: Values,
}

impl SharedCache {
    pub fn get(&self, key: &[u8]) -> Option<Arc<[u8]>> {
        // Nothing here is half done after a panic, so carry on.
        let halves = self.0.read().unwrap_or_else(PoisonError::into_inner);
        halves.new.get(key).or_else(|| halves.old.get(key)).cloned()
    }

    /// Stores a value, unless there is one or it's too large.
    pub fn put(&self, key: &[u8], value: &[u8]) {
        let bytes = key.len() + value.len() + ENTRY_BYTES;
        if bytes > HALF_BYTES {
            return;
        }

        // Before locking, as copying takes a while.
        let (key, value) = (Box::from(key), Arc::from(value));
        let mut halves = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if halves.new.contains_key(&key) || halves.old.contains_key(&key) {
            return;
        }

        if halves.new_bytes + bytes > HALF_BYTES {
            halves.old = mem::take(&mut halves.new);
            halves.new_bytes = 0;
        }
        halves.new.insert(key, value);
        halves.new_bytes += bytes;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_never_change() {
        let cache = SharedCache::default();
        assert_eq!(cache.get(b"key"), None);
        cache.put(b"key", b"first");
        cache.put(b"key", b"second");
        assert_eq!(cache.get(b"key").as_deref(), Some(&b"first"[..]));

        // Nor once it's in the older half.
        cache.put(b"large", &vec![0; HALF_BYTES - 200]);
        cache.put(b"key", b"second");
        assert_eq!(cache.get(b"key").as_deref(), Some(&b"first"[..]));
    }

    #[test]
    fn old_values_make_room() {
        let cache = SharedCache::default();
        let value = vec![0; HALF_BYTES / 10];
        let count_after = |puts: u32| {
            for i in 0..puts {
                cache.put(&i.to_le_bytes(), &value);
            }
            let kept = (0..puts).filter(|i| cache.get(&i.to_le_bytes()).is_some());
            let kept: Vec<u32> = kept.collect();
            // Only the oldest ones are gone.
            assert_eq!(kept.last(), Some(&(puts - 1)));
            assert_eq!(kept.len() as u32, puts - kept[0]);
            kept.len()
        };
        assert_eq!(count_after(9), 9);
        assert!((9..=18).contains(&count_after(100)));

        cache.put(b"huge", &vec![0; HALF_BYTES]);
        assert_eq!(cache.get(b"huge"), None);
    }
}
