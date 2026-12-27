//! Downloaded preview images, kept so moving back to one (or opening it)
//! needs no second download. Bounded: the oldest go first.

use std::collections::VecDeque;

/// The most image data kept in memory.
const CACHE_CAP_BYTES: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct PreviewCache {
    /// Oldest first.
    entries: VecDeque<(String, Vec<u8>)>,
}

impl PreviewCache {
    pub(crate) fn get(&self, key: &str) -> Option<&Vec<u8>> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, bytes)| bytes)
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub(crate) fn insert(&mut self, key: String, bytes: Vec<u8>) {
        self.remove(&key);
        self.entries.push_back((key, bytes));
        while self.total_bytes() > CACHE_CAP_BYTES {
            self.entries.pop_front();
        }
    }

    pub(crate) fn remove(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    fn total_bytes(&self) -> usize {
        self.entries.iter().map(|(_, bytes)| bytes.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_images_are_dropped_past_the_cap() {
        let mut cache = PreviewCache::default();
        for i in 0..5 {
            cache.insert(format!("a{i}"), vec![0; 10 * 1024 * 1024]);
        }
        assert!(cache.total_bytes() <= CACHE_CAP_BYTES);
        assert!(!cache.contains_key("a1") && cache.contains_key("a2"));
        assert!(cache.contains_key("a4"));

        cache.insert("a4".to_string(), vec![1]);
        assert_eq!(cache.get("a4"), Some(&vec![1]));
        cache.remove("a4");
        assert!(!cache.contains_key("a4"));
    }
}
