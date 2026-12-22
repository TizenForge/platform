use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

/// The open callbacks of a TV library. The callbacks run on the main thread and can overlap with the drop of their owner
/// on the app thread. Thus the user data of a callback is a key of this map and not a pointer.
pub struct Listeners<T>(Mutex<Open<T>>);

struct Open<T> {
    last: usize,
    entries: BTreeMap<usize, T>,
}

impl<T> Default for Listeners<T> {
    fn default() -> Listeners<T> {
        Listeners::new()
    }
}

impl<T> Listeners<T> {
    pub const fn new() -> Listeners<T> {
        Listeners(Mutex::new(Open { last: 0, entries: BTreeMap::new() }))
    }

    fn lock(&self) -> MutexGuard<'_, Open<T>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, entry: T) -> usize {
        self.add_unless(entry, |_| false).unwrap_or_default()
    }

    // Gives `None` and adds nothing if an entry conflicts.
    pub fn add_unless(&self, entry: T, conflicts: impl Fn(&T) -> bool) -> Option<usize> {
        let mut open = self.lock();
        if open.entries.values().any(conflicts) {
            return None;
        }
        open.last += 1;
        let key = open.last;
        open.entries.insert(key, entry);
        Some(key)
    }

    pub fn remove(&self, key: usize) -> Option<T> {
        self.lock().entries.remove(&key)
    }

    pub fn with<R>(&self, key: *mut c_void, call: impl FnOnce(&mut T) -> R) -> Option<R> {
        self.lock().entries.get_mut(&(key as usize)).map(call)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removed_key_calls_nothing_and_does_not_come_back() {
        let listeners = Listeners::new();
        let first = listeners.add("a");
        assert_eq!(listeners.add_unless("a", |open| *open == "a"), None);
        assert_eq!(listeners.with(first as *mut c_void, |entry| entry.len()), Some(1));
        assert_eq!(listeners.remove(first), Some("a"));
        assert_eq!(listeners.with(first as *mut c_void, |entry| entry.len()), None);
        assert_ne!(listeners.add("b"), first);
    }
}
