//! `keycache.go`: a size-bounded, least-recently-used cache of acquired content keys.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// One entry is about a hundred bytes, so this is well under a megabyte.
pub const MAX_CACHED_KEYS: usize = 4096;

/// `KeyAndIV`: the decryption key and initialization vector.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct KeyAndIv {
    pub key: Vec<u8>,
    pub iv: Vec<u8>,
}

// Key bytes never reach a log through `{:?}`.
impl std::fmt::Debug for KeyAndIv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "KeyAndIv {{ key: <{} bytes>, iv: <{} bytes> }}",
            self.key.len(),
            self.iv.len()
        )
    }
}

#[derive(Default)]
struct Inner {
    /// key -> (value, stamp); a higher stamp is more recently used.
    items: HashMap<String, (KeyAndIv, u64)>,
    /// stamp -> key, so the least recently used is the first entry.
    order: BTreeMap<u64, String>,
    next: u64,
}

impl Inner {
    fn touch(&mut self, key: &str) {
        if let Some((_, stamp)) = self.items.get_mut(key) {
            self.order.remove(stamp);
            self.next += 1;
            *stamp = self.next;
            self.order.insert(self.next, key.to_owned());
        }
    }
}

/// `keyLRU`.
pub struct KeyLru {
    max: usize,
    inner: Mutex<Inner>,
}

impl KeyLru {
    pub fn new(max: usize) -> KeyLru {
        KeyLru {
            max,
            inner: Mutex::new(Inner::default()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn load(&self, key: &str) -> Option<KeyAndIv> {
        let mut g = self.lock();
        let v = g.items.get(key)?.0.clone();
        g.touch(key);
        Some(v)
    }

    pub fn store(&self, key: &str, val: KeyAndIv) {
        let mut g = self.lock();
        if let Some(e) = g.items.get_mut(key) {
            e.0 = val;
            g.touch(key);
            return;
        }
        g.next += 1;
        let stamp = g.next;
        g.items.insert(key.to_owned(), (val, stamp));
        g.order.insert(stamp, key.to_owned());
        while g.items.len() > self.max {
            let Some((_, oldest)) = g.order.pop_first() else { break };
            g.items.remove(&oldest);
        }
    }

    pub fn delete(&self, key: &str) {
        let mut g = self.lock();
        if let Some((_, stamp)) = g.items.remove(key) {
            g.order.remove(&stamp);
        }
    }

    pub fn len(&self) -> usize {
        self.lock().items.len()
    }

    /// Forgets every key (tests start from an empty cache).
    pub fn clear(&self) {
        *self.lock() = Inner::default();
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
