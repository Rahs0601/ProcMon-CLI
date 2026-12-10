//! Unified GPU backend with autodetection and TTL caching.
//!
//! Backends:
//! - `nvidia`: NVIDIA GPUs queried via `nvidia-smi` CSV output.
//! - `apple`: Apple Silicon integrated GPU queried via `ioreg -c AGXAccelerator`.
//! - `none`: No supported GPU found.

use crate::cache::TtlCache;
use crate::platform::{get_chip_name, is_apple_silicon};
use plist::Value;
use std::io::Cursor;
use std::process::Command;

const BACKEND_TTL_SECS: f64 = 30.0;
const DEVICE_TTL_SECS: f64 = 2.0;

/// Supported GPU backend kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuBackendKind {
    /// NVIDIA GPU via `nvidia-smi`.
    Nvidia,
    /// Apple Silicon integrated GPU via `ioreg`.
    Apple,
    /// No supported GPU present.
    #[default]
    None,
}

impl GpuBackendKind {
    /// Return lowercase backend identifier matching Python output.
    pub fn as_str(self) -> &'static str {
        match self {
            GpuBackendKind::Nvidia => "nvidia",
            GpuBackendKind::Apple => "apple",
            GpuBackendKind::None => "none",
        }
    }
}

/// Normalized metrics for one GPU device.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuDevice {
    /// Zero-based device index.
    pub index: usize,
    /// Display name including core count on Apple Silicon.
    pub name: String,
    /// Backend that produced this reading.
    pub backend: GpuBackendKind,
    /// Overall GPU utilization percentage.
    pub util_gpu: Option<f64>,
    /// Memory controller utilization percentage (NVIDIA).
    pub util_mem: Option<f64>,
    /// Temperature in degrees Celsius (NVIDIA).
    pub temp: Option<f64>,
    /// Fan speed percentage (NVIDIA).
    pub fan: Option<f64>,
    /// Board power draw in Watts (NVIDIA).
    pub power: Option<f64>,
    /// Renderer pipeline utilization percentage (Apple).
    pub renderer_util: Option<f64>,
    /// Tiler pipeline utilization percentage (Apple).
    pub tiler_util: Option<f64>,
    /// GPU core count (Apple).
    pub cores: Option<u64>,
    /// Unified memory in use in bytes (Apple).
    pub mem_used_bytes: Option<u64>,
    /// Allocated GPU system memory in bytes (Apple).
    pub mem_alloc_bytes: Option<u64>,
}

/// Parsed fields from an Apple `ioreg -a -c AGXAccelerator` XML plist.
#[derive(Debug, Clone, PartialEq)]
pub struct AppleIoregStats {
    /// Model or matched IO name.
    pub model: String,
    /// Number of GPU shader cores.
    pub cores: Option<u64>,
    /// Overall device utilization percentage.
    pub util_gpu: Option<f64>,
    /// Renderer utilization percentage.
    pub renderer_util: Option<f64>,
    /// Tiler utilization percentage.
    pub tiler_util: Option<f64>,
    /// Allocated GPU memory in bytes.
    pub alloc_mem: Option<u64>,
    /// In-use GPU memory in bytes.
    pub used_mem: Option<u64>,
}

fn value_as_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Integer(i) => i.as_unsigned(),
        Value::Real(f) if *f >= 0.0 => Some(*f as u64),
        _ => None,
    }
}

fn value_as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Integer(i) => i
            .as_signed()
            .map(|n| n as f64)
            .or_else(|| i.as_unsigned().map(|u| u as f64)),
        Value::Real(f) => Some(*f),
        _ => None,
    }
}

/// Parse XML plist bytes emitted by `ioreg -a -r -d 1 -w 0 -c AGXAccelerator`.
pub fn parse_apple_ioreg_plist(bytes: &[u8]) -> Option<AppleIoregStats> {
    let val = Value::from_reader(Cursor::new(bytes)).ok()?;
    let arr = val.as_array()?;
    let entry = arr.first()?.as_dictionary()?;

    let model = entry
        .get("model")
        .and_then(Value::as_string)
        .or_else(|| entry.get("IONameMatched").and_then(Value::as_string))
        .unwrap_or("Apple Silicon GPU")
        .to_string();

    let cores = entry.get("gpu-core-count").and_then(value_as_u64);
    let stats = entry
        .get("PerformanceStatistics")
        .and_then(Value::as_dictionary);

    let util_gpu = stats
        .and_then(|s| s.get("Device Utilization %"))
        .and_then(value_as_f64);
    let renderer_util = stats
        .and_then(|s| s.get("Renderer Utilization %"))
        .and_then(value_as_f64);
    let tiler_util = stats
        .and_then(|s| s.get("Tiler Utilization %"))
        .and_then(value_as_f64);
    let alloc_mem = stats
        .and_then(|s| s.get("Alloc system memory"))
        .and_then(value_as_u64);
    let used_mem = stats
        .and_then(|s| s.get("In use system memory"))
        .and_then(value_as_u64);

    Some(AppleIoregStats {
        model,
        cores,
        util_gpu,
        renderer_util,
        tiler_util,
        alloc_mem,
        used_mem,
    })
}

fn parse_optional_f64(field: &str) -> Option<f64> {
    let trimmed = field.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("N/A")
        || trimmed.eq_ignore_ascii_case("[N/A]")
        || trimmed.eq_ignore_ascii_case("[Not Supported]")
    {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

/// Parse CSV lines from `nvidia-smi --format=csv,noheader,nounits`.
pub fn parse_nvidia_smi_csv(text: &str) -> Vec<GpuDevice> {
    let mut devices = Vec::new();
    for (fallback_idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').collect();
        if cols.len() < 7 {
            continue;
        }
        let index = cols[0].trim().parse::<usize>().unwrap_or(fallback_idx);
        let name_raw = cols[1].trim();
        let name = if name_raw.is_empty() {
            "Unknown".to_string()
        } else {
            name_raw.to_string()
        };
        devices.push(GpuDevice {
            index,
            name,
            backend: GpuBackendKind::Nvidia,
            util_gpu: parse_optional_f64(cols[2]),
            util_mem: parse_optional_f64(cols[3]),
            temp: parse_optional_f64(cols[4]),
            fan: parse_optional_f64(cols[5]),
            power: parse_optional_f64(cols[6]),
            renderer_util: None,
            tiler_util: None,
            cores: None,
            mem_used_bytes: None,
            mem_alloc_bytes: None,
        });
    }
    devices
}

/// Strategy trait for querying GPU devices.
pub trait GpuBackend: Send {
    /// Return the backend kind.
    fn kind(&self) -> GpuBackendKind;
    /// Return current GPU device metrics.
    fn devices(&mut self) -> Vec<GpuDevice>;
}

/// Null Object backend for hosts without a supported GPU.
#[derive(Debug, Default)]
pub struct NullGpuBackend;

impl GpuBackend for NullGpuBackend {
    fn kind(&self) -> GpuBackendKind {
        GpuBackendKind::None
    }

    fn devices(&mut self) -> Vec<GpuDevice> {
        Vec::new()
    }
}

/// Apple Silicon `ioreg` backend with cached static metadata and 2s live TTL.
pub struct AppleGpuBackend {
    static_model: String,
    static_cores: Option<u64>,
    live_cache: TtlCache<Option<AppleIoregStats>>,
}

impl AppleGpuBackend {
    /// Probe static GPU metadata on Apple Silicon.
    pub fn probe() -> Option<Self> {
        if !is_apple_silicon() {
            return None;
        }
        let initial = query_apple_ioreg();
        let (model, cores) = match initial {
            Some(ref stats) => (stats.model.clone(), stats.cores),
            None => {
                let chip = get_chip_name().unwrap_or_else(|| "Apple Silicon".to_string());
                (format!("{chip} GPU"), None)
            }
        };
        Some(Self {
            static_model: model,
            static_cores: cores,
            live_cache: TtlCache::new(DEVICE_TTL_SECS),
        })
    }
}

impl GpuBackend for AppleGpuBackend {
    fn kind(&self) -> GpuBackendKind {
        GpuBackendKind::Apple
    }

    fn devices(&mut self) -> Vec<GpuDevice> {
        let live = self.live_cache.get_or_update(query_apple_ioreg).clone();
        let display_name = match self.static_cores {
            Some(c) if c > 0 => format!("{} ({c}-core)", self.static_model),
            _ => self.static_model.clone(),
        };
        vec![GpuDevice {
            index: 0,
            name: display_name,
            backend: GpuBackendKind::Apple,
            util_gpu: live.as_ref().and_then(|s| s.util_gpu),
            util_mem: None,
            temp: None,
            fan: None,
            power: None,
            renderer_util: live.as_ref().and_then(|s| s.renderer_util),
            tiler_util: live.as_ref().and_then(|s| s.tiler_util),
            cores: self.static_cores,
            mem_used_bytes: live.as_ref().and_then(|s| s.used_mem),
            mem_alloc_bytes: live.as_ref().and_then(|s| s.alloc_mem),
        }]
    }
}

fn query_apple_ioreg() -> Option<AppleIoregStats> {
    let out = Command::new("ioreg")
        .args(["-a", "-r", "-d", "1", "-w", "0", "-c", "AGXAccelerator"])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    parse_apple_ioreg_plist(&out.stdout)
}

/// NVIDIA `nvidia-smi` backend with 2s TTL cache.
pub struct NvidiaGpuBackend {
    cache: TtlCache<Vec<GpuDevice>>,
}

impl NvidiaGpuBackend {
    /// Probe `nvidia-smi` and return a backend if at least one NVIDIA GPU exists.
    pub fn probe() -> Option<Self> {
        let devs = query_nvidia_smi();
        if devs.is_empty() {
            return None;
        }
        Some(Self {
            cache: TtlCache::new(DEVICE_TTL_SECS),
        })
    }
}

impl GpuBackend for NvidiaGpuBackend {
    fn kind(&self) -> GpuBackendKind {
        GpuBackendKind::Nvidia
    }

    fn devices(&mut self) -> Vec<GpuDevice> {
        self.cache.get_or_update(query_nvidia_smi).clone()
    }
}

fn query_nvidia_smi() -> Vec<GpuDevice> {
    let Ok(out) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=index,name,utilization.gpu,utilization.memory,temperature.gpu,fan.speed,power.draw",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_nvidia_smi_csv(&text)
}

/// Factory and cached facade for GPU autodetection and queries.
pub struct GpuManager {
    backend_cache: TtlCache<GpuBackendKind>,
    apple: Option<AppleGpuBackend>,
    nvidia: Option<NvidiaGpuBackend>,
}

impl Default for GpuManager {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuManager {
    /// Create a GPU manager with a 30-second backend probe cache.
    pub fn new() -> Self {
        Self {
            backend_cache: TtlCache::new(BACKEND_TTL_SECS),
            apple: None,
            nvidia: None,
        }
    }

    /// Detect and cache the active GPU backend kind.
    pub fn detect_backend(&mut self) -> GpuBackendKind {
        let apple_slot = &mut self.apple;
        let nvidia_slot = &mut self.nvidia;
        *self.backend_cache.get_or_update(|| {
            if let Some(nv) = NvidiaGpuBackend::probe() {
                *nvidia_slot = Some(nv);
                return GpuBackendKind::Nvidia;
            }
            if let Some(ap) = AppleGpuBackend::probe() {
                *apple_slot = Some(ap);
                return GpuBackendKind::Apple;
            }
            GpuBackendKind::None
        })
    }

    /// Return true when a supported GPU backend is active.
    pub fn has_gpu(&mut self) -> bool {
        self.detect_backend() != GpuBackendKind::None
    }

    /// Return current devices from the detected GPU backend.
    pub fn devices(&mut self) -> Vec<GpuDevice> {
        match self.detect_backend() {
            GpuBackendKind::Nvidia => self
                .nvidia
                .as_mut()
                .map_or_else(Vec::new, GpuBackend::devices),
            GpuBackendKind::Apple => self
                .apple
                .as_mut()
                .map_or_else(Vec::new, GpuBackend::devices),
            GpuBackendKind::None => Vec::new(),
        }
    }

    /// Return compact `(label, util_pct)` pairs for overview and history panels.
    pub fn summary(&mut self) -> Vec<(String, Option<f64>)> {
        self.devices()
            .into_iter()
            .map(|dev| {
                let label = if dev.backend == GpuBackendKind::Apple {
                    format!("Apple GPU ({})", dev.name)
                } else {
                    format!("GPU {}", dev.index)
                };
                (label, dev.util_gpu)
            })
            .collect()
    }

    /// Return compact `(label, temp_c)` pairs for NVIDIA GPUs.
    pub fn temp_summary(&mut self) -> Vec<(String, Option<f64>)> {
        self.devices()
            .into_iter()
            .filter(|dev| dev.backend != GpuBackendKind::Apple)
            .map(|dev| (format!("GPU {}", dev.index), dev.temp))
            .collect()
    }
}

/// Convert `GpuManager::summary` labels to short chart labels (matching Python `_short_gpu`).
pub fn short_gpu_labels(rows: &[(String, Option<f64>)]) -> Vec<(String, Option<f64>)> {
    rows.iter()
        .map(|(label, pct)| {
            let head = label.split('(').next().unwrap_or("").trim();
            let short: String = head.chars().take(14).collect();
            let final_label = if short.is_empty() {
                "GPU".to_string()
            } else {
                short
            };
            (final_label, *pct)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_APPLE_PLIST: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
    <dict>
        <key>model</key>
        <string>Apple M5</string>
        <key>gpu-core-count</key>
        <integer>8</integer>
        <key>PerformanceStatistics</key>
        <dict>
            <key>Device Utilization %</key>
            <integer>24</integer>
            <key>Renderer Utilization %</key>
            <integer>18</integer>
            <key>Tiler Utilization %</key>
            <integer>9</integer>
            <key>Alloc system memory</key>
            <integer>536870912</integer>
            <key>In use system memory</key>
            <integer>268435456</integer>
        </dict>
    </dict>
</array>
</plist>"#;

    #[test]
    fn parses_apple_ioreg_plist_fields() {
        let stats = parse_apple_ioreg_plist(SAMPLE_APPLE_PLIST).expect("valid plist");
        assert_eq!(stats.model, "Apple M5");
        assert_eq!(stats.cores, Some(8));
        assert_eq!(stats.util_gpu, Some(24.0));
        assert_eq!(stats.renderer_util, Some(18.0));
        assert_eq!(stats.tiler_util, Some(9.0));
        assert_eq!(stats.alloc_mem, Some(536_870_912));
        assert_eq!(stats.used_mem, Some(268_435_456));
    }

    #[test]
    fn parses_empty_or_invalid_apple_plist_as_none() {
        assert_eq!(parse_apple_ioreg_plist(b"not xml"), None);
        let empty = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array/></plist>"#;
        assert_eq!(parse_apple_ioreg_plist(empty), None);
    }

    #[test]
    fn parses_nvidia_smi_csv_with_na_fields() {
        let csv = "0, NVIDIA RTX 4090, 62, 40, 58, 35, 220.5\n1, NVIDIA T4, [N/A], 10, 44, [Not Supported], 45.0\nbadline\n";
        let devs = parse_nvidia_smi_csv(csv);
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[0].name, "NVIDIA RTX 4090");
        assert_eq!(devs[0].util_gpu, Some(62.0));
        assert_eq!(devs[0].power, Some(220.5));
        assert_eq!(devs[1].index, 1);
        assert_eq!(devs[1].util_gpu, None);
        assert_eq!(devs[1].fan, None);
    }

    #[test]
    fn null_gpu_backend_returns_none_and_empty() {
        let mut null_be = NullGpuBackend;
        assert_eq!(null_be.kind(), GpuBackendKind::None);
        assert!(null_be.devices().is_empty());
    }

    #[test]
    fn short_gpu_labels_trims_parentheses() {
        let rows = vec![("Apple GPU (Apple M5 (8-core))".to_string(), Some(12.0))];
        let short = short_gpu_labels(&rows);
        assert_eq!(short, vec![("Apple GPU".to_string(), Some(12.0))]);
    }

    #[test]
    fn parses_missing_performance_stats_cleanly() {
        let plist = br#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<array>
    <dict>
        <key>IONameMatched</key>
        <string>agx</string>
    </dict>
</array>
</plist>"#;
        let stats = parse_apple_ioreg_plist(plist).expect("valid minimal plist");
        assert_eq!(stats.model, "agx");
        assert_eq!(stats.cores, None);
        assert_eq!(stats.util_gpu, None);
    }
}
