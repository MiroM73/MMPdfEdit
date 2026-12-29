//! A cache with a byte budget that drops the least recently used entries first. The document view
//! keeps the textures of the rendered tiles here, so the memory stays bounded however long the
//! user scrolls through a big document.

use std::collections::HashMap;
use std::hash::Hash;

struct Entry<V> {
    value: V,
    bytes: usize,
    /// Value of the cache clock when the entry was last used.
    used: u64,
}

pub struct TileCache<K, V> {
    map: HashMap<K, Entry<V>>,
    bytes: usize,
    budget: usize,
    /// How many windows show the document (#130): each has the budget.
    shares: usize,
    clock: u64,
}

impl<K: Hash + Eq + Copy, V> TileCache<K, V> {
    pub fn new(budget: usize) -> Self {
        Self {
            map: HashMap::new(),
            bytes: 0,
            budget,
            shares: 1,
            clock: 0,
        }
    }

    /// `windows` use the cache at once. With the budget of one they could drop each other's entries
    /// for ever.
    pub fn share(&mut self, windows: usize) {
        self.shares = windows.max(1);
    }

    /// Returns the entry and marks it as just used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.clock += 1;
        let clock = self.clock;
        self.map.get_mut(key).map(|e| {
            e.used = clock;
            &e.value
        })
    }

    /// The keys of all entries (does not count as a use).
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }

    /// Gives the entries other keys (`None` drops one); the order of use stays. Several entries
    /// must not get the same key.
    pub fn rekey(&mut self, mut key: impl FnMut(&K) -> Option<K>) {
        let old = std::mem::take(&mut self.map);
        self.bytes = 0;
        for (was, entry) in old {
            if let Some(now) = key(&was) {
                self.bytes += entry.bytes;
                self.map.insert(now, entry);
            }
        }
    }

    /// Whether the entry is there (does not count as a use).
    pub fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// Adds an entry of `bytes` size and drops the least recently used ones while the budget is
    /// exceeded (the new entry itself is never dropped).
    pub fn insert(&mut self, key: K, value: V, bytes: usize) {
        self.clock += 1;
        if let Some(old) = self.map.insert(
            key,
            Entry {
                value,
                bytes,
                used: self.clock,
            },
        ) {
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        while self.bytes > self.budget * self.shares && self.map.len() > 1 {
            let Some(oldest) = self
                .map
                .iter()
                .filter(|(k, _)| **k != key)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(e) = self.map.remove(&oldest) {
                self.bytes -= e.bytes;
            }
        }
    }

    /// Drops the entries `keep` rejects (e.g. tiles of another zoom).
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.map.retain(|k, _| keep(k));
        self.bytes = self.map.values().map(|e| e.bytes).sum();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_the_least_recently_used() {
        let mut c = TileCache::new(100);
        c.insert(1, "a", 40);
        c.insert(2, "b", 40);
        assert_eq!(c.get(&1), Some(&"a"), "touch 1, so 2 is the oldest");
        c.insert(3, "c", 40);
        assert!(c.contains(&1) && c.contains(&3) && !c.contains(&2));
        assert_eq!(c.bytes(), 80);
    }

    #[test]
    fn each_window_has_the_budget() {
        let mut c = TileCache::new(100);
        c.share(2);
        for key in 1..=5 {
            c.insert(key, "a", 40);
        }
        assert_eq!(c.bytes(), 200);
        c.share(1);
        c.insert(6, "b", 40);
        assert!(c.bytes() == 80 && c.contains(&6));
    }

    #[test]
    fn the_new_entry_stays_even_when_over_budget() {
        let mut c = TileCache::new(10);
        c.insert(1, "a", 5);
        c.insert(2, "huge", 50);
        assert!(c.contains(&2) && !c.contains(&1));
        assert_eq!((c.len(), c.bytes()), (1, 50));
    }

    #[test]
    fn rekeying_moves_entries_and_drops_those_without_a_new_key() {
        let mut cache = TileCache::new(100);
        cache.insert(1, "one", 10);
        cache.insert(2, "two", 10);
        cache.insert(3, "three", 10);
        // 2 is used last, so 1 goes first when the budget is short.
        cache.get(&2);
        cache.rekey(|&k| (k != 3).then_some(k + 10));
        assert_eq!((cache.len(), cache.bytes()), (2, 20));
        assert!(cache.contains(&11) && cache.contains(&12) && !cache.contains(&3));
        cache.budget = 25;
        cache.insert(20, "new", 10);
        assert!(!cache.contains(&11), "the least recently used goes first");
        assert!(cache.contains(&12));
    }

    #[test]
    fn keys_lists_every_entry_without_touching_the_order() {
        let mut c = TileCache::new(100);
        c.insert(1, "a", 40);
        c.insert(2, "b", 40);
        let mut keys: Vec<i32> = c.keys().copied().collect();
        keys.sort();
        assert_eq!(keys, vec![1, 2]);
        c.insert(3, "c", 40);
        assert!(
            !c.contains(&1),
            "1 is still the oldest, listing the keys did not touch it"
        );
    }

    #[test]
    fn replacing_and_retain_keep_the_byte_count_right() {
        let mut c = TileCache::new(1000);
        c.insert(1, "a", 10);
        c.insert(1, "a2", 30);
        assert_eq!((c.len(), c.bytes()), (1, 30));
        c.insert(2, "b", 5);
        c.retain(|k| *k == 2);
        assert_eq!((c.len(), c.bytes()), (1, 5));
    }
}
