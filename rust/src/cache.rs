//! Time-based memoization caches with an injectable clock.
//!
//! Caches keep live loops fast by throttling expensive OS and subprocess reads.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Instant;

/// Monotonic time source in seconds.
pub trait Clock: Send + Sync {
    /// Return current monotonic timestamp in seconds.
    fn now_secs(&self) -> f64;
}

/// System monotonic clock backed by `std::time::Instant`.
#[derive(Debug, Clone)]
pub struct MonotonicClock {
    origin: Instant,
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MonotonicClock {
    /// Create a clock anchored at the current instant.
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Clock for MonotonicClock {
    fn now_secs(&self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }
}

/// Single-value cache that expires after `ttl_secs`.
///
/// ```
/// use procmon_rs::cache::TtlCache;
///
/// let mut cache = TtlCache::new(2.0);
/// let mut calls = 0;
/// let v1 = *cache.get_or_update(|| { calls += 1; 42 });
/// let v2 = *cache.get_or_update(|| { calls += 1; 99 });
/// assert_eq!(v1, 42);
/// assert_eq!(v2, 42);
/// assert_eq!(calls, 1);
/// ```
#[derive(Debug)]
pub struct TtlCache<T, C: Clock = MonotonicClock> {
    ttl_secs: f64,
    clock: C,
    value: Option<T>,
    last_ts: Option<f64>,
}

impl<T> TtlCache<T, MonotonicClock> {
    /// Create a TTL cache using the system monotonic clock.
    pub fn new(ttl_secs: f64) -> Self {
        Self::with_clock(ttl_secs, MonotonicClock::new())
    }
}

impl<T, C: Clock> TtlCache<T, C> {
    /// Create a TTL cache using a custom clock.
    pub fn with_clock(ttl_secs: f64, clock: C) -> Self {
        Self {
            ttl_secs,
            clock,
            value: None,
            last_ts: None,
        }
    }

    /// Return the cached value or compute a fresh value when expired.
    pub fn get_or_update<F: FnOnce() -> T>(&mut self, compute: F) -> &T {
        let now = self.clock.now_secs();
        let expired = match self.last_ts {
            None => true,
            Some(ts) => now - ts >= self.ttl_secs,
        };
        if expired || self.value.is_none() {
            self.value = Some(compute());
            self.last_ts = Some(now);
        }
        self.value
            .as_ref()
            .expect("cache value populated immediately above")
    }

    /// Clear the stored timestamp so the next read recomputes.
    pub fn invalidate(&mut self) {
        self.last_ts = None;
    }
}

#[derive(Debug)]
struct CacheEntry<V> {
    value: V,
    ts: f64,
}

/// Per-key TTL cache for throttled per-process lookups.
#[derive(Debug)]
pub struct KeyedTtlCache<K, V, C: Clock = MonotonicClock> {
    ttl_secs: f64,
    clock: C,
    entries: HashMap<K, CacheEntry<V>>,
}

impl<K: Eq + Hash + Clone, V> KeyedTtlCache<K, V, MonotonicClock> {
    /// Create a keyed TTL cache using the system monotonic clock.
    pub fn new(ttl_secs: f64) -> Self {
        Self::with_clock(ttl_secs, MonotonicClock::new())
    }
}

impl<K: Eq + Hash + Clone, V, C: Clock> KeyedTtlCache<K, V, C> {
    /// Create a keyed TTL cache using a custom clock.
    pub fn with_clock(ttl_secs: f64, clock: C) -> Self {
        Self {
            ttl_secs,
            clock,
            entries: HashMap::new(),
        }
    }

    /// Return the cached value for `key` or compute it when expired.
    pub fn get_or_update<F: FnOnce() -> V>(&mut self, key: K, compute: F) -> &V {
        let now = self.clock.now_secs();
        let needs_refresh = match self.entries.get(&key) {
            None => true,
            Some(entry) => now - entry.ts >= self.ttl_secs,
        };
        if needs_refresh {
            let val = compute();
            self.entries.insert(
                key.clone(),
                CacheEntry {
                    value: val,
                    ts: now,
                },
            );
        }
        &self
            .entries
            .get(&key)
            .expect("key exists after insert")
            .value
    }

    /// Remove expired entries to keep memory bounded.
    pub fn prune_expired(&mut self) {
        let now = self.clock.now_secs();
        let ttl = self.ttl_secs;
        self.entries.retain(|_, entry| now - entry.ts < ttl);
    }

    /// Remove all cached entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    #[derive(Clone, Default)]
    struct FakeClock {
        millis: Arc<AtomicU64>,
    }

    impl FakeClock {
        fn advance_ms(&self, ms: u64) {
            self.millis.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now_secs(&self) -> f64 {
            self.millis.load(Ordering::SeqCst) as f64 / 1000.0
        }
    }

    #[test]
    fn ttl_cache_respects_ttl_and_invalidate() {
        let clock = FakeClock::default();
        let mut cache = TtlCache::with_clock(2.0, clock.clone());
        let mut calls = 0;

        assert_eq!(
            *cache.get_or_update(|| {
                calls += 1;
                10
            }),
            10
        );
        clock.advance_ms(1000);
        assert_eq!(
            *cache.get_or_update(|| {
                calls += 1;
                20
            }),
            10
        );
        assert_eq!(calls, 1);

        clock.advance_ms(1000);
        assert_eq!(
            *cache.get_or_update(|| {
                calls += 1;
                30
            }),
            30
        );
        assert_eq!(calls, 2);

        cache.invalidate();
        assert_eq!(
            *cache.get_or_update(|| {
                calls += 1;
                40
            }),
            40
        );
        assert_eq!(calls, 3);
    }

    #[test]
    fn keyed_ttl_cache_isolates_and_prunes_keys() {
        let clock = FakeClock::default();
        let mut cache = KeyedTtlCache::with_clock(2.0, clock.clone());

        assert_eq!(*cache.get_or_update(1_u32, || "a"), "a");
        clock.advance_ms(1500);
        assert_eq!(*cache.get_or_update(2_u32, || "b"), "b");
        assert_eq!(*cache.get_or_update(1_u32, || "a2"), "a");

        clock.advance_ms(600); // t=2.1s -> key 1 expired, key 2 still valid
        cache.prune_expired();
        assert_eq!(*cache.get_or_update(1_u32, || "a3"), "a3");
        assert_eq!(*cache.get_or_update(2_u32, || "b2"), "b");
    }
}
