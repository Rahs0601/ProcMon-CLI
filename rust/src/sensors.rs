//! CPU and platform thermal zone temperature sensors.
//!
//! Reads kernel thermal zones via `sysinfo::Components` with a 3-second TTL
//! cache and falls back cleanly to `None` when unavailable.

use crate::cache::{Clock, MonotonicClock, TtlCache};
use sysinfo::Components;

const CPU_TTL_SECS: f64 = 3.0;

const CPU_HINTS: [(&str, u8); 11] = [
    ("package", 4),
    ("pkg_temp", 4),
    ("x86_pkg", 4),
    ("cpu-thermal", 3),
    ("cpu_thermal", 3),
    ("k10temp", 3),
    ("coretemp", 3),
    ("soc_dram", 1),
    ("tctl", 3),
    ("tdie", 3),
    ("cpu", 2),
];

/// Score a thermal zone name by how strongly it matches a CPU sensor.
pub fn score_zone(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    let mut best = 0_u8;
    for (hint, score) in CPU_HINTS {
        if lower.contains(hint) && score > best {
            best = score;
        }
    }
    best
}

/// Select the hottest valid CPU thermal zone reading in degrees Celsius.
pub fn pick_cpu_temp(readings: &[(String, f64)]) -> Option<f64> {
    let mut best_score = 0_u8;
    let mut best_max: Option<f64> = None;
    let mut all_max: Option<f64> = None;

    for (name, val) in readings {
        if !val.is_finite() || *val <= 0.0 || *val > 150.0 {
            continue;
        }
        all_max = Some(all_max.map_or(*val, |m| m.max(*val)));
        let score = score_zone(name);
        if score > best_score {
            best_score = score;
            best_max = Some(*val);
        } else if score == best_score && score > 0 {
            best_max = Some(best_max.map_or(*val, |m| m.max(*val)));
        }
    }

    if best_score > 0 {
        best_max
    } else {
        all_max
    }
}

/// Strategy trait for reading CPU temperature.
pub trait TempSensor: Send {
    /// Read the current hottest CPU temperature in degrees Celsius.
    fn read_cpu_temp(&mut self) -> Option<f64>;
}

/// Null Object sensor returning `None` on unsupported systems or tests.
#[derive(Debug, Default)]
pub struct NullTempSensor;

impl TempSensor for NullTempSensor {
    fn read_cpu_temp(&mut self) -> Option<f64> {
        None
    }
}

/// System thermal zone sensor backed by `sysinfo::Components`.
pub struct SysinfoTempSensor {
    components: Components,
}

impl Default for SysinfoTempSensor {
    fn default() -> Self {
        Self::new()
    }
}

impl SysinfoTempSensor {
    /// Create a sensor initialized from host thermal components.
    pub fn new() -> Self {
        Self {
            components: Components::new_with_refreshed_list(),
        }
    }
}

impl TempSensor for SysinfoTempSensor {
    fn read_cpu_temp(&mut self) -> Option<f64> {
        if cfg!(target_os = "macos") {
            return None;
        }
        self.components.refresh(true);
        let readings: Vec<(String, f64)> = self
            .components
            .iter()
            .filter_map(|c| {
                c.temperature()
                    .map(|t| (c.label().to_string(), f64::from(t)))
            })
            .collect();
        pick_cpu_temp(&readings)
    }
}

/// Cached CPU temperature reader with a 3-second TTL.
pub struct CachedTempSensor<S: TempSensor = SysinfoTempSensor, C: Clock = MonotonicClock> {
    inner: S,
    cache: TtlCache<Option<f64>, C>,
}

impl CachedTempSensor<SysinfoTempSensor, MonotonicClock> {
    /// Create a cached reader backed by `SysinfoTempSensor`.
    pub fn new() -> Self {
        Self::with_sensor(SysinfoTempSensor::new(), MonotonicClock::new())
    }
}

impl Default for CachedTempSensor<SysinfoTempSensor, MonotonicClock> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: TempSensor, C: Clock> CachedTempSensor<S, C> {
    /// Create a cached reader with a custom sensor strategy and clock.
    pub fn with_sensor(sensor: S, clock: C) -> Self {
        Self {
            inner: sensor,
            cache: TtlCache::with_clock(CPU_TTL_SECS, clock),
        }
    }

    /// Return cached CPU temperature or sample fresh when expired.
    pub fn get_cpu_temp(&mut self) -> Option<f64> {
        let inner = &mut self.inner;
        *self.cache.get_or_update(|| inner.read_cpu_temp())
    }

    /// Drop the cached reading so the next call queries the sensor.
    pub fn invalidate(&mut self) {
        self.cache.invalidate();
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

    impl Clock for FakeClock {
        fn now_secs(&self) -> f64 {
            self.millis.load(Ordering::SeqCst) as f64 / 1000.0
        }
    }

    struct CountingSensor {
        readings: Vec<Option<f64>>,
        calls: usize,
    }

    impl TempSensor for CountingSensor {
        fn read_cpu_temp(&mut self) -> Option<f64> {
            let val = self.readings.get(self.calls).copied().flatten();
            self.calls += 1;
            val
        }
    }

    #[test]
    fn picks_hottest_cpu_zone_like_python() {
        let zones = vec![
            ("coretemp".to_string(), 38.0),
            ("coretemp".to_string(), 42.0),
            ("pkg_temp".to_string(), 47.0),
            ("acpitz".to_string(), 28.0),
            ("bat".to_string(), 30.0),
            ("disabled".to_string(), -42.0),
            ("bogus_hot".to_string(), 190.0),
        ];
        assert_eq!(pick_cpu_temp(&zones), Some(47.0));
    }

    #[test]
    fn falls_back_to_hottest_any_when_no_cpu_hint() {
        let zones = vec![("acpitz".to_string(), 30.0), ("bat".to_string(), 31.0)];
        assert_eq!(pick_cpu_temp(&zones), Some(31.0));
    }

    #[test]
    fn returns_none_when_all_invalid_or_empty() {
        assert_eq!(pick_cpu_temp(&[]), None);
        let invalid = vec![
            ("cpu".to_string(), 0.0),
            ("cpu".to_string(), -5.0),
            ("cpu".to_string(), 155.0),
            ("cpu".to_string(), f64::NAN),
        ];
        assert_eq!(pick_cpu_temp(&invalid), None);
    }

    #[test]
    fn null_sensor_returns_none() {
        let mut s = NullTempSensor;
        assert_eq!(s.read_cpu_temp(), None);
    }

    #[test]
    fn cached_sensor_honors_ttl_and_invalidate() {
        let clock = FakeClock::default();
        let sensor = CountingSensor {
            readings: vec![Some(41.0), Some(52.0)],
            calls: 0,
        };
        let mut reader = CachedTempSensor::with_sensor(sensor, clock.clone());
        assert_eq!(reader.get_cpu_temp(), Some(41.0));
        clock.millis.fetch_add(1500, Ordering::SeqCst);
        assert_eq!(reader.get_cpu_temp(), Some(41.0));
        reader.invalidate();
        assert_eq!(reader.get_cpu_temp(), Some(52.0));
    }
}
