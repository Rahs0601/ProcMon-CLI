//! User configuration via `~/.config/procmon/config.toml`.
//!
//! CLI flags override file settings, and file settings override defaults.

use clap::ValueEnum;
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

const CONFIG_DIR_NAME: &str = "procmon";
const CONFIG_FILE_NAME: &str = "config.toml";

/// Supported process sort columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lowercase")]
pub enum SortKey {
    /// Sort by CPU percentage.
    Cpu,
    /// Sort by memory percentage.
    Mem,
    /// Sort by process ID.
    Pid,
    /// Sort by process name.
    Name,
}

impl SortKey {
    /// Return all sort keys in cycle order.
    pub const ALL: [SortKey; 4] = [SortKey::Cpu, SortKey::Mem, SortKey::Pid, SortKey::Name];

    /// Return the uppercase column label for display headers.
    pub fn as_label(self) -> &'static str {
        match self {
            SortKey::Cpu => "CPU",
            SortKey::Mem => "MEM",
            SortKey::Pid => "PID",
            SortKey::Name => "NAME",
        }
    }

    /// Return the next sort key in cycle order.
    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&k| k == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    /// Return the previous sort key in cycle order.
    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&k| k == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

impl FromStr for SortKey {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cpu" => Ok(SortKey::Cpu),
            "mem" => Ok(SortKey::Mem),
            "pid" => Ok(SortKey::Pid),
            "name" => Ok(SortKey::Name),
            other => Err(format!("unknown sort key: {other}")),
        }
    }
}

/// Percentage color ramp thresholds.
#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    /// Upper bound for green load color.
    pub low: f64,
    /// Upper bound for yellow load color.
    pub high: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            low: 50.0,
            high: 80.0,
        }
    }
}

/// Runtime configuration merged from defaults and TOML files.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Seconds between metric samples.
    pub interval: f64,
    /// Live history buffer capacity.
    pub samples: usize,
    /// Watch history buffer capacity.
    pub watch_samples: usize,
    /// Initial sort column for the process table.
    pub default_sort: SortKey,
    /// Enable color output when true.
    pub color: bool,
    /// Load percentage color thresholds.
    pub thresholds: Thresholds,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            interval: 1.0,
            samples: 60,
            watch_samples: 120,
            default_sort: SortKey::Cpu,
            color: true,
            thresholds: Thresholds::default(),
        }
    }
}

#[derive(Debug, Deserialize, Default)]
struct RawThresholds {
    low: Option<f64>,
    high: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
struct RawConfig {
    interval: Option<f64>,
    samples: Option<usize>,
    watch_samples: Option<usize>,
    default_sort: Option<String>,
    color: Option<bool>,
    thresholds: Option<RawThresholds>,
}

/// Resolve the active configuration file path.
///
/// Check `PROCMON_CONFIG` first, then `XDG_CONFIG_HOME`, then `$HOME/.config`.
pub fn config_path() -> PathBuf {
    if let Ok(over) = env::var("PROCMON_CONFIG") {
        if !over.is_empty() {
            return PathBuf::from(over);
        }
    }
    let root = env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".config")
        });
    root.join(CONFIG_DIR_NAME).join(CONFIG_FILE_NAME)
}

fn merge_raw(raw: RawConfig) -> Config {
    let mut cfg = Config::default();
    if let Some(interval) = raw.interval {
        cfg.interval = interval;
    }
    if let Some(samples) = raw.samples {
        cfg.samples = samples;
    }
    if let Some(watch_samples) = raw.watch_samples {
        cfg.watch_samples = watch_samples;
    }
    if let Some(sort_str) = raw.default_sort {
        if let Ok(sort) = sort_str.parse::<SortKey>() {
            cfg.default_sort = sort;
        }
    }
    if let Some(color) = raw.color {
        cfg.color = color;
    }
    if let Some(th) = raw.thresholds {
        if let Some(low) = th.low {
            cfg.thresholds.low = low;
        }
        if let Some(high) = th.high {
            cfg.thresholds.high = high;
        }
    }
    cfg
}

/// Parse configuration from TOML text and merge over defaults.
///
/// ```
/// use procmon_rs::config::{load_from_text, SortKey};
///
/// let cfg = load_from_text("interval = 2.5\ndefault_sort = \"mem\"\n").unwrap();
/// assert_eq!(cfg.interval, 2.5);
/// assert_eq!(cfg.default_sort, SortKey::Mem);
/// assert_eq!(cfg.samples, 60);
/// ```
pub fn load_from_text(text: &str) -> Result<Config, toml::de::Error> {
    let raw: RawConfig = toml::from_str(text)?;
    Ok(merge_raw(raw))
}

/// Load configuration from disk and fall back to defaults on errors.
pub fn load(path: Option<&Path>) -> Config {
    let target = path.map(PathBuf::from).unwrap_or_else(config_path);
    let Ok(text) = fs::read_to_string(target) else {
        return Config::default();
    };
    load_from_text(&text).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn defaults_match_python() {
        let cfg = Config::default();
        assert_eq!(cfg.interval, 1.0);
        assert_eq!(cfg.samples, 60);
        assert_eq!(cfg.watch_samples, 120);
        assert_eq!(cfg.default_sort, SortKey::Cpu);
        assert!(cfg.color);
        assert_eq!(cfg.thresholds.low, 50.0);
        assert_eq!(cfg.thresholds.high, 80.0);
    }

    #[test]
    fn partial_toml_merges_only_given_fields() {
        let cfg = load_from_text(
            r#"
            interval = 2.0
            [thresholds]
            low = 40.0
            "#,
        )
        .expect("valid toml");
        assert_eq!(cfg.interval, 2.0);
        assert_eq!(cfg.samples, 60);
        assert_eq!(cfg.thresholds.low, 40.0);
        assert_eq!(cfg.thresholds.high, 80.0);
    }

    #[test]
    fn invalid_sort_key_keeps_default() {
        let cfg = load_from_text("default_sort = \"bogus\"").expect("valid toml");
        assert_eq!(cfg.default_sort, SortKey::Cpu);
    }

    #[test]
    fn load_missing_or_corrupt_file_returns_defaults() {
        let missing = PathBuf::from("/nonexistent/procmon/does_not_exist.toml");
        assert_eq!(load(Some(&missing)), Config::default());

        let mut tmp = NamedTempFile::new().expect("temp file");
        writeln!(tmp, "not = [valid = toml").expect("write");
        assert_eq!(load(Some(tmp.path())), Config::default());
    }

    #[test]
    fn load_valid_file_from_disk() {
        let mut tmp = NamedTempFile::new().expect("temp file");
        writeln!(tmp, "color = false\nwatch_samples = 240").expect("write");
        let cfg = load(Some(tmp.path()));
        assert!(!cfg.color);
        assert_eq!(cfg.watch_samples, 240);
        assert_eq!(cfg.samples, 60);
    }

    #[test]
    fn sort_key_cycles_forward_and_backward() {
        assert_eq!(SortKey::Cpu.next(), SortKey::Mem);
        assert_eq!(SortKey::Name.next(), SortKey::Cpu);
        assert_eq!(SortKey::Cpu.prev(), SortKey::Name);
        assert_eq!(SortKey::Mem.prev(), SortKey::Cpu);
    }
}
