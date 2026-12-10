//! OS, architecture, Rosetta, chip, and platform summary detection.
//!
//! Centralizes platform checks so other modules avoid scattered OS conditionals.

use crate::gpu::GpuBackendKind;
use std::process::Command;
use std::sync::OnceLock;
use sysinfo::System;

/// Static hardware and OS information for the current host.
#[derive(Debug, Clone, PartialEq)]
pub struct PlatformInfo {
    /// Operating system name such as `"Darwin"` or `"Linux"`.
    pub system: String,
    /// CPU architecture such as `"arm64"` or `"x86_64"`.
    pub machine: String,
    /// Human-readable platform label.
    pub platform_label: String,
    /// True when running on macOS.
    pub is_macos: bool,
    /// True when running on macOS arm64 / aarch64.
    pub is_apple_silicon: bool,
    /// True when translated under Rosetta 2 on macOS.
    pub is_rosetta: bool,
    /// Chip brand name on macOS when available.
    pub chip: Option<String>,
    /// Hardware model identifier on macOS when available.
    pub model: Option<String>,
    /// Logical CPU count reported by `sysctl` on macOS.
    pub cpu_count: Option<String>,
    /// Total physical RAM in GiB rounded to one decimal place.
    pub mem_total_gb: Option<f64>,
}

/// Build the platform label from OS, architecture, and Rosetta state.
pub fn build_platform_label(os: &str, arch: &str, rosetta: bool) -> String {
    let is_mac = os.eq_ignore_ascii_case("macos") || os.eq_ignore_ascii_case("darwin");
    let is_arm = matches!(arch.to_ascii_lowercase().as_str(), "arm64" | "aarch64");
    if is_mac && is_arm {
        if rosetta {
            "macOS (Apple Silicon, Rosetta-translated x86_64 process)".to_string()
        } else {
            "macOS (Apple Silicon, native arm64)".to_string()
        }
    } else if is_mac {
        "macOS (Intel)".to_string()
    } else if os.eq_ignore_ascii_case("linux") {
        format!("Linux ({arch})")
    } else if os.eq_ignore_ascii_case("windows") {
        format!("Windows ({arch})")
    } else {
        format!("{os} ({arch})")
    }
}

/// Return true when the compile target is macOS on arm64/aarch64.
pub fn is_apple_silicon() -> bool {
    cfg!(target_os = "macos") && matches!(std::env::consts::ARCH, "aarch64" | "arm64")
}

/// Query a `sysctl` value on macOS.
pub fn sysctl(key: &str) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.is_empty() {
        None
    } else {
        Some(val)
    }
}

/// Return true when running under Rosetta 2 on macOS.
pub fn is_rosetta() -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    sysctl("sysctl.proc_translated").as_deref() == Some("1")
}

/// Return the Apple Silicon or Intel chip name on macOS.
pub fn get_chip_name() -> Option<String> {
    if let Some(name) = sysctl("machdep.cpu.brand_string") {
        return Some(name);
    }
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = Command::new("system_profiler")
        .arg("SPDisplaysDataType")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Chipset Model:") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

/// Return the cached host platform metadata.
pub fn get_platform_info() -> &'static PlatformInfo {
    static INFO: OnceLock<PlatformInfo> = OnceLock::new();
    INFO.get_or_init(|| {
        let mut sys = System::new();
        sys.refresh_memory();
        let total_bytes = sys.total_memory();
        let mem_total_gb = if total_bytes > 0 {
            Some(((total_bytes as f64 / 1024_f64.powi(3)) * 10.0).round_ties_even() / 10.0)
        } else {
            None
        };

        let system = match std::env::consts::OS {
            "macos" => "Darwin".to_string(),
            "linux" => "Linux".to_string(),
            "windows" => "Windows".to_string(),
            other => other.to_string(),
        };
        let machine = match std::env::consts::ARCH {
            "aarch64" if cfg!(target_os = "macos") => "arm64".to_string(),
            other => other.to_string(),
        };
        let apple_silicon = is_apple_silicon();
        let rosetta = is_rosetta();
        let platform_label = build_platform_label(&system, &machine, rosetta);
        let is_macos = cfg!(target_os = "macos");

        PlatformInfo {
            system,
            machine,
            platform_label,
            is_macos,
            is_apple_silicon: apple_silicon,
            is_rosetta: rosetta,
            chip: if is_macos { get_chip_name() } else { None },
            model: if is_macos { sysctl("hw.model") } else { None },
            cpu_count: if is_macos {
                sysctl("hw.ncpu")
            } else {
                Some(num_cpus_fallback().to_string())
            },
            mem_total_gb,
        }
    })
}

fn num_cpus_fallback() -> usize {
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
}

/// Format an uptime duration in seconds as `Xd Yh`, `Xh Ym`, or `Xm`.
///
/// ```
/// use procmon_rs::platform::format_uptime;
///
/// assert_eq!(format_uptime(300), "5m");
/// assert_eq!(format_uptime(3660), "1h 1m");
/// assert_eq!(format_uptime(90000), "1d 1h");
/// ```
pub fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let rem = seconds % 86_400;
    let hours = rem / 3_600;
    let mins = (rem % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{mins}m")
    }
}

/// Format the one-line header summary string for TUI status bars.
pub fn platform_summary(info: &PlatformInfo, backend: GpuBackendKind) -> String {
    let mut parts = vec![info.platform_label.clone()];
    if let Some(cpus) = &info.cpu_count {
        parts.push(format!("{cpus} vCPU"));
    }
    if let Some(mem) = info.mem_total_gb {
        parts.push(format!("{mem:.1}G"));
    }
    match backend {
        GpuBackendKind::Apple => parts.push("Apple GPU".to_string()),
        GpuBackendKind::Nvidia => parts.push("NVIDIA GPU".to_string()),
        GpuBackendKind::None => {}
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_labels_cover_all_targets() {
        assert_eq!(
            build_platform_label("Darwin", "arm64", false),
            "macOS (Apple Silicon, native arm64)"
        );
        assert_eq!(
            build_platform_label("Darwin", "arm64", true),
            "macOS (Apple Silicon, Rosetta-translated x86_64 process)"
        );
        assert_eq!(
            build_platform_label("Darwin", "x86_64", false),
            "macOS (Intel)"
        );
        assert_eq!(
            build_platform_label("Linux", "x86_64", false),
            "Linux (x86_64)"
        );
        assert_eq!(
            build_platform_label("Windows", "x86_64", false),
            "Windows (x86_64)"
        );
    }

    #[test]
    fn uptime_formatting_matches_python() {
        assert_eq!(format_uptime(0), "0m");
        assert_eq!(format_uptime(59), "0m");
        assert_eq!(format_uptime(120), "2m");
        assert_eq!(format_uptime(3_600 + 180), "1h 3m");
        assert_eq!(format_uptime(2 * 86_400 + 5 * 3_600 + 120), "2d 5h");
    }

    #[test]
    fn platform_summary_formats_gpu_suffix() {
        let info = PlatformInfo {
            system: "Darwin".to_string(),
            machine: "arm64".to_string(),
            platform_label: "macOS (Apple Silicon, native arm64)".to_string(),
            is_macos: true,
            is_apple_silicon: true,
            is_rosetta: false,
            chip: Some("Apple M5".to_string()),
            model: Some("Mac17,3".to_string()),
            cpu_count: Some("10".to_string()),
            mem_total_gb: Some(24.0),
        };
        assert_eq!(
            platform_summary(&info, GpuBackendKind::Apple),
            "macOS (Apple Silicon, native arm64) · 10 vCPU · 24.0G · Apple GPU"
        );
        assert_eq!(
            platform_summary(&info, GpuBackendKind::None),
            "macOS (Apple Silicon, native arm64) · 10 vCPU · 24.0G"
        );
    }
}
