//! Values that all copies of a module can use.

use bytemuck::{NoUninit, Pod};
use std::{cell::RefCell, rc::Rc};

/// How many values each copy of the module keeps for itself.
const RECENT: usize = 16;

/// Values that took long to work out, for every copy of the module to use.
///
/// The game keeps them, and throws away those that weren't used lately when there are too many. So
/// a value may have to be worked out again at any time, and must be the same then. It may only depend
/// on its key and on what [`Terrain::new`](crate::Terrain::new) got. Once stored, it never changes.
///
/// Reading a value copies it out of the game. The last few are kept in the module too, so asking for
/// the same ones over and over is fast.
///
/// Keys and values are plain data without any pointers, such as numbers, arrays, or a struct that
/// derives [`Pod`]. For that, add `bytemuck` to your mod, with its `derive` feature:
///
/// ```
/// use bytemuck::{Pod, Zeroable};
/// use nice_voxels_wasm_guest::Cache;
///
/// #[derive(Clone, Copy, Pod, Zeroable)]
/// #[repr(C)]
/// struct Heights([i32; 100]);
///
/// let cache: Cache<[i32; 2], Heights> = Cache::new("heights");
/// let heights = cache.get_or_make([3, -5], || Heights([7; 100]));
/// assert_eq!(heights.0[0], 7);
/// ```
pub struct Cache<K, V> {
    name: &'static str,
    /// The values used last, newest first.
    recent: RefCell<Vec<(K, Rc<V>)>>,
}

impl<K: NoUninit + Eq, V: Pod> Cache<K, V> {
    /// Each cache of a mod needs a name of its own.
    pub fn new(name: &'static str) -> Self {
        Self {
            name,
            recent: RefCell::default(),
        }
    }

    /// The value for `key`. If there is none yet, `make` works it out.
    pub fn get_or_make(&self, key: K, make: impl FnOnce() -> V) -> Rc<V> {
        if let Some(value) = self.recent(key) {
            return value;
        }

        let full_key = [self.name.as_bytes(), &[0], bytemuck::bytes_of(&key)].concat();
        let mut value = Rc::new(V::zeroed());
        let bytes = Rc::get_mut(&mut value).expect("nobody else has it yet");
        if !game::get(&full_key, bytemuck::bytes_of_mut(bytes)) {
            value = Rc::new(make());
            game::put(&full_key, bytemuck::bytes_of(&*value));
        }

        let mut recent = self.recent.borrow_mut();
        recent.truncate(RECENT - 1);
        recent.insert(0, (key, value.clone()));
        value
    }

    fn recent(&self, key: K) -> Option<Rc<V>> {
        let mut recent = self.recent.borrow_mut();
        let i = recent.iter().position(|(other, _)| *other == key)?;
        recent[..=i].rotate_right(1);
        Some(recent[0].1.clone())
    }
}

/// The game's side of the cache.
#[cfg(target_family = "wasm")]
mod game {
    #[link(wasm_import_module = "nice_voxels")]
    unsafe extern "C" {
        fn cache_get(key: *const u8, key_len: usize, value: *mut u8, value_len: usize) -> u32;
        fn cache_put(key: *const u8, key_len: usize, value: *const u8, value_len: usize);
    }

    /// Copies a value of exactly this size to `value`, if there is one.
    pub fn get(key: &[u8], value: &mut [u8]) -> bool {
        // SAFETY: the game only reads and writes within these slices.
        unsafe { cache_get(key.as_ptr(), key.len(), value.as_mut_ptr(), value.len()) != 0 }
    }

    pub fn put(key: &[u8], value: &[u8]) {
        // SAFETY: the game only reads these slices.
        unsafe { cache_put(key.as_ptr(), key.len(), value.as_ptr(), value.len()) }
    }
}

/// Keeps nothing, so that a mod's own tests can run without the game.
#[cfg(not(target_family = "wasm"))]
mod game {
    pub fn get(_key: &[u8], _value: &mut [u8]) -> bool {
        false
    }

    pub fn put(_key: &[u8], _value: &[u8]) {}
}
