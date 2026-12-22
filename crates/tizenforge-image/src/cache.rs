use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;

struct Entry<V> {
    value: V,
    weight: usize,
    stamp: u64,
}

/// A least recently used cache with a budget in bytes, or in another unit of weight.
///
/// The loader keeps decoded images in it, and the GLES texture lists use it for textures.
pub struct Cache<K, V> {
    entries: HashMap<K, Entry<V>>,
    order: BTreeMap<u64, K>,
    weight: usize,
    budget: usize,
    clock: u64,
}

impl<K: Clone + Eq + Hash, V> Cache<K, V> {
    /// Makes an empty cache with the budget.
    pub fn new(budget: usize) -> Cache<K, V> {
        Cache { entries: HashMap::new(), order: BTreeMap::new(), weight: 0, budget, clock: 0 }
    }

    /// Gives the value of the key and marks it as the most recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let entry = self.entries.get_mut(key)?;
        self.order.remove(&entry.stamp);
        self.clock += 1;
        entry.stamp = self.clock;
        self.order.insert(self.clock, key.clone());
        Some(&entry.value)
    }

    /// Gives the value of the key and does not change the order.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|e| &e.value)
    }

    /// Tells if the cache has the key.
    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Adds the value as the most recently used, and removes the least recently used values
    /// until the cache is in its budget. `keep` tells which values must stay, for example the
    /// textures that the screen shows. The cache can go over the budget for them.
    ///
    /// Gives the values that left the cache, with the old value of the key.
    pub fn insert(&mut self, key: K, value: V, weight: usize, keep: impl Fn(&K, &V) -> bool) -> Vec<(K, V)> {
        let mut removed: Vec<(K, V)> = self.remove(&key).map(|v| (key.clone(), v)).into_iter().collect();
        let mut stamps = self.order.iter();
        let mut drop = Vec::new();
        let mut weight_after = self.weight + weight;
        while weight_after > self.budget {
            let Some((&stamp, k)) = stamps.next() else { break };
            let entry = &self.entries[k];
            if !keep(k, &entry.value) {
                weight_after -= entry.weight;
                drop.push(stamp);
            }
        }
        for stamp in drop {
            let k = self.order.remove(&stamp).unwrap();
            let entry = self.entries.remove(&k).unwrap();
            self.weight -= entry.weight;
            removed.push((k, entry.value));
        }
        self.clock += 1;
        self.order.insert(self.clock, key.clone());
        self.entries.insert(key, Entry { value, weight, stamp: self.clock });
        self.weight += weight;
        removed
    }

    /// Removes the key and gives its value.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let entry = self.entries.remove(key)?;
        self.order.remove(&entry.stamp);
        self.weight -= entry.weight;
        Some(entry.value)
    }

    /// Removes all values and gives them.
    pub fn clear(&mut self) -> Vec<(K, V)> {
        self.order.clear();
        self.weight = 0;
        self.entries.drain().map(|(k, e)| (k, e.value)).collect()
    }

    /// Changes the budget. The next insert removes values until the cache is in it.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
    }

    /// Gives the sum of the weights.
    pub fn weight(&self) -> usize {
        self.weight
    }

    /// Gives the number of values.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Tells if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn least_recently_used_values_leave_first() {
        let mut cache = Cache::new(10);
        assert!(cache.insert("a", 1, 4, |_, _| false).is_empty());
        assert!(cache.insert("b", 2, 4, |_, _| false).is_empty());
        assert_eq!(cache.get(&"a"), Some(&1));
        assert_eq!(cache.insert("c", 3, 4, |_, _| false), vec![("b", 2)]);
        assert_eq!(cache.weight(), 8);
        assert_eq!(cache.insert("a", 5, 2, |_, _| false), vec![("a", 1)]);
        assert_eq!(cache.weight(), 6);
    }

    #[test]
    fn kept_values_stay_over_the_budget() {
        let mut cache = Cache::new(4);
        cache.insert(1, (), 4, |_, _| false);
        assert!(cache.insert(2, (), 4, |&k, _| k == 1).is_empty());
        assert_eq!((cache.len(), cache.weight()), (2, 8));
        assert_eq!(cache.insert(3, (), 1, |_, _| false), vec![(1, ()), (2, ())]);
        assert_eq!(cache.weight(), 1);
    }
}
