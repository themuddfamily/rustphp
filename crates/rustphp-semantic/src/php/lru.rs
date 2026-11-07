//! A weight-bounded map with least-recently-used eviction for the PHP
//! database's caches.
//!
//! Lookups take `&self` (the caches sit behind read locks), so recency is an
//! atomic tick per entry. When an insert would exceed the weight bound, the
//! least recently used entries are dropped until the map is down to three
//! quarters of the bound, so the sort that finds them is amortised over many
//! inserts. Hot entries (a framework base class, the file being edited)
//! survive cache turnover instead of being cleared with everything else.

use rustc_hash::FxHashMap;
use std::borrow::Borrow;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};

struct Entry<V> {
    value: V,
    weight: usize,
    used: AtomicU64,
}

pub(crate) struct LruMap<K, V> {
    map: FxHashMap<K, Entry<V>>,
    clock: AtomicU64,
    weight: usize,
    max_weight: usize,
}

impl<K: Hash + Eq + Clone, V> LruMap<K, V> {
    pub(crate) fn new(max_weight: usize) -> Self {
        LruMap {
            map: FxHashMap::default(),
            clock: AtomicU64::new(0),
            weight: 0,
            max_weight: max_weight.max(1),
        }
    }

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }

    /// The value for `key`, marking it as recently used.
    pub(crate) fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let entry = self.map.get(key)?;
        entry.used.store(self.tick(), Ordering::Relaxed);
        Some(&entry.value)
    }

    /// Inserts (or replaces) `key` with the given weight, evicting the least
    /// recently used entries first when the bound would be exceeded.
    pub(crate) fn insert(&mut self, key: K, value: V, weight: usize) {
        let weight = weight.max(1);
        if let Some(old) = self.map.remove(&key) {
            self.weight -= old.weight;
        }
        if self.weight + weight > self.max_weight {
            self.evict(
                self.max_weight
                    .saturating_sub(weight)
                    .min(self.max_weight / 4 * 3),
            );
        }
        let used = AtomicU64::new(self.tick());
        self.weight += weight;
        self.map.insert(
            key,
            Entry {
                value,
                weight,
                used,
            },
        );
    }

    /// Drops least recently used entries until the total weight is at most
    /// `target`.
    fn evict(&mut self, target: usize) {
        let mut order: Vec<(u64, K)> = self
            .map
            .iter()
            .map(|(k, e)| (e.used.load(Ordering::Relaxed), k.clone()))
            .collect();
        order.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in order {
            if self.weight <= target {
                break;
            }
            if let Some(entry) = self.map.remove(&key) {
                self.weight -= entry.weight;
            }
        }
    }

    pub(crate) fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let entry = self.map.remove(key)?;
        self.weight -= entry.weight;
        Some(entry.value)
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.weight = 0;
    }

    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    #[cfg(test)]
    pub(crate) fn weight(&self) -> usize {
        self.weight
    }

    #[cfg(test)]
    pub(crate) fn contains_key<Q>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.contains_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::LruMap;

    #[test]
    fn evicts_least_recently_used_entries_and_keeps_hot_ones() {
        let mut map = LruMap::new(8);
        for i in 0..8 {
            map.insert(i, i * 10, 1);
        }
        // Key 0 is hot: used after every other entry was inserted.
        assert_eq!(map.get(&0), Some(&0));
        map.insert(8, 80, 1);
        assert!(map.contains_key(&0), "recently used entry survives");
        assert!(map.contains_key(&8));
        assert!(!map.contains_key(&1), "least recently used entry evicted");
        assert!(map.weight() <= 8);
        assert!(map.len() < 9);
    }

    #[test]
    fn respects_weights_and_replacements() {
        let mut map = LruMap::new(10);
        map.insert("a", 1, 6);
        map.insert("a", 2, 3);
        assert_eq!(map.weight(), 3);
        map.insert("b", 3, 6);
        assert_eq!(map.weight(), 9);
        map.insert("c", 4, 5);
        assert!(map.weight() <= 10);
        assert!(map.contains_key("c"));
        assert!(!map.contains_key("a"));
        assert_eq!(map.remove("c"), Some(4));
        map.clear();
        assert_eq!((map.len(), map.weight()), (0, 0));
    }

    #[test]
    fn an_entry_heavier_than_the_bound_is_still_stored_alone() {
        let mut map = LruMap::new(4);
        map.insert(1, (), 1);
        map.insert(2, (), 9);
        assert!(map.contains_key(&2));
        assert!(!map.contains_key(&1));
    }
}
