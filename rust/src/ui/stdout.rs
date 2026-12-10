//! One-shot Unicode and ANSI text renderers for `doctor`, `top`, and `stat`.
//!
//! Functions return plain or ANSI-styled `String` values so output can be
//! verified cleanly in unit tests without capturing terminal stdout.

use crate::config::SortKey;
use crate::gpu::{GpuBackendKind, GpuDevice};
use crate::graphs::{
    bar_single, cores_bars, pct_style, styled_to_plain, temp_style, History, ProcessHistory,
    StyleLevel, StyledChar, SystemHistory, DOWN_ARROW, FLAT_ARROW, UP_ARROW,
};
use crate::platform::PlatformInfo;
use crate::sampler::SystemSnapshot;
use crate::ui::state::{sort_and_filter, UiState};
use std::path::Path;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

fn style_ansi(level: StyleLevel) -> &'static str {
    match level {
        StyleLevel::Dim => DIM,
        StyleLevel::Green => "\x1b[32m",
        StyleLevel::Yellow => "\x1b[33m",
        StyleLevel::Red => "\x1b[31m",
    }
}

fn colorize(text: &str, code: &str, color: bool) -> String {
    if color && !code.is_empty() {
        format!("{code}{text}{RESET}")
    } else {
        text.to_string()
    }
}

/// Convert `StyledChar` slices into ANSI-colored or plain text.
pub fn styled_chars_to_ansi(chars: &[StyledChar], color: bool) -> String {
    if !color {
        return styled_to_plain(chars);
    }
    let mut out = String::new();
    for c in chars {
        if let Some(rgb) = c.color {
            out.push_str(&format!(
                "\x1b[38;2;{};{};{}m{}{}",
                rgb.0, rgb.1, rgb.2, c.ch, RESET
            ));
        } else if c.dim {
            out.push_str(&format!("{DIM}{}{RESET}", c.ch));
        } else {
            out.push(c.ch);
        }
    }
    out
}

fn arrow_ansi(arrow: &str, color: bool) -> String {
    if !color {
        return arrow.to_string();
    }
    if arrow == UP_ARROW {
        format!("\x1b[1;32m{arrow}{RESET}")
    } else if arrow == DOWN_ARROW {
        format!("\x1b[1;31m{arrow}{RESET}")
    } else {
        format!("{DIM}{FLAT_ARROW}{RESET}")
    }
}

/// Render a Unicode box panel around `body` lines.
pub fn render_panel(
    title: &str,
    body_lines: &[String],
    width: usize,
    border_ansi: &str,
    color: bool,
) -> String {
    let inner_w = width.saturating_sub(2).max(20);
    let mut out = Vec::with_capacity(body_lines.len() + 2);
    let title_part = if title.is_empty() {
        "─".repeat(inner_w)
    } else {
        let label = format!(" {title} ");
        let label_len = label.chars().count();
        let rem = inner_w.saturating_sub(label_len + 1);
        format!("─{label}{}", "─".repeat(rem))
    };
    let top = format!("┌{title_part}┐");
    out.push(colorize(&top, border_ansi, color));
    for line in body_lines {
        let visible = visible_len(line);
        let pad = inner_w.saturating_sub(visible + 1);
        let left_b = colorize("│", border_ansi, color);
        let right_b = colorize("│", border_ansi, color);
        out.push(format!("{left_b} {line}{}{right_b}", " ".repeat(pad)));
    }
    let bottom = format!("└{}┘", "─".repeat(inner_w));
    out.push(colorize(&bottom, border_ansi, color));
    out.join("\n")
}

fn visible_len(s: &str) -> usize {
    let mut len = 0usize;
    let mut in_esc = false;
    for ch in s.chars() {
        if in_esc {
            if ch == 'm' {
                in_esc = false;
            }
            continue;
        }
        if ch == '\x1b' {
            in_esc = true;
            continue;
        }
        len += 1;
    }
    len
}

fn pad_visible(s: &str, width: usize, align_right: bool) -> String {
    let vlen = visible_len(s);
    if vlen >= width {
        return s.to_string();
    }
    let pad = " ".repeat(width - vlen);
    if align_right {
        format!("{pad}{s}")
    } else {
        format!("{s}{pad}")
    }
}

/// Render the `procmon-rs doctor` diagnostic report.
pub fn render_doctor(
    info: &PlatformInfo,
    backend: GpuBackendKind,
    devices: &[GpuDevice],
    cfg_path: &Path,
    rust_ver: &str,
    exe_path: &str,
    color: bool,
) -> String {
    let rosetta_val = if info.is_rosetta {
        colorize(
            "translated (x86_64) -- use native arm64 Rust for best results",
            "\x1b[33m",
            color,
        )
    } else {
        "no (native)".to_string()
    };

    let gpu_val = match backend {
        GpuBackendKind::Apple => {
            let detail = devices
                .first()
                .map_or("Apple Silicon GPU", |d| d.name.as_str());
            format!(
                "{} ({detail}, via ioreg, no sudo needed)",
                colorize("apple", "\x1b[32m", color)
            )
        }
        GpuBackendKind::Nvidia => {
            let names = if devices.is_empty() {
                "NVIDIA GPU".to_string()
            } else {
                devices
                    .iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "{} ({names}, via nvidia-smi)",
                colorize("nvidia", "\x1b[32m", color)
            )
        }
        GpuBackendKind::None => format!(
            "{} (live view runs CPU-only)",
            colorize("none", "\x1b[33m", color)
        ),
    };

    let rows = [
        ("Platform", info.platform_label.clone()),
        (
            "Chip",
            info.chip.clone().unwrap_or_else(|| "n/a".to_string()),
        ),
        (
            "Model",
            info.model.clone().unwrap_or_else(|| "n/a".to_string()),
        ),
        ("Rosetta", rosetta_val),
        ("GPU backend", gpu_val),
        (
            "Storage",
            format!(
                "{} (no database; graphs reset on exit)",
                colorize("in-memory", "\x1b[32m", color)
            ),
        ),
        ("Config", cfg_path.display().to_string()),
        ("Rust", format!("{rust_ver} ({exe_path})")),
    ];

    let lines: Vec<String> = rows
        .iter()
        .map(|(k, v)| format!("{}  {v}", colorize(&format!("{k:<12}"), "\x1b[36m", color)))
        .collect();
    let max_line = lines.iter().map(|l| visible_len(l)).max().unwrap_or(60);
    let mut out = render_panel(
        "ProcMon Doctor (autodetect)",
        &lines,
        max_line + 4,
        "\x1b[36m",
        color,
    );
    if backend == GpuBackendKind::Apple {
        out.push('\n');
        out.push_str(&colorize(
            "Note: Apple GPU temp/fan/power need sudo powermetrics; util% + renderer/tiler work without sudo.",
            DIM,
            color,
        ));
    }
    out
}

/// Render the `procmon-rs top` system snapshot and process table.
pub fn render_top(
    snapshot: &SystemSnapshot,
    ui: &UiState,
    pid_filter: Option<u32>,
    limit: usize,
    term_w: usize,
    self_pid: u32,
    io_lookup: &mut dyn FnMut(u32) -> Option<(f64, f64)>,
) -> String {
    let w = term_w.max(80);
    let mut snap_lines = vec![
        format!(
            "{:<6} {}",
            "CPU",
            colorize(&format!("{:.1}%", snapshot.cpu), "\x1b[32m", ui.color)
        ),
        format!(
            "{:<6} {}",
            "MEM",
            colorize(
                &format!(
                    "{:.1}G/{:.1}G",
                    snapshot.mem_used as f64 / 1024_f64.powi(3),
                    snapshot.mem_total as f64 / 1024_f64.powi(3)
                ),
                "\x1b[33m",
                ui.color
            )
        ),
    ];
    if !snapshot.cores.is_empty() {
        snap_lines.push(format!(
            "{:<6} {}",
            "CORES",
            styled_chars_to_ansi(&cores_bars(&snapshot.cores, ui.color), ui.color)
        ));
    }
    if let Some(temp) = snapshot.cpu_temp {
        snap_lines.push(format!(
            "{:<6} {}",
            "TEMP",
            colorize(
                &format!("{temp:.1}°C"),
                style_ansi(temp_style(Some(temp), 55.0, 80.0)),
                ui.color
            )
        ));
    }
    let snap_panel = render_panel("System Snapshot", &snap_lines, w, "\x1b[32m", ui.color);

    let filtered_input: Vec<_> = if let Some(target_pid) = pid_filter {
        snapshot
            .infos
            .iter()
            .filter(|i| i.pid == target_pid)
            .cloned()
            .collect()
    } else {
        snapshot.infos.clone()
    };

    let rows = sort_and_filter(&filtered_input, ui);
    let show_io = w >= 112;
    let header = if show_io {
        format!(
            "{}  {}  {}  {}  {}  {}  {}",
            pad_visible("PID", 7, true),
            pad_visible("Process", 22, false),
            pad_visible("CPU%", 6, true),
            pad_visible("MEM%", 6, true),
            pad_visible("Graph", 14, false),
            pad_visible("R MB", 8, true),
            pad_visible("W MB", 8, true),
        )
    } else {
        format!(
            "{}  {}  {}  {}  {}",
            pad_visible("PID", 7, true),
            pad_visible("Process", 22, false),
            pad_visible("CPU%", 6, true),
            pad_visible("MEM%", 6, true),
            pad_visible("Graph", 14, false),
        )
    };

    let mut tbl_lines = vec![colorize(&header, "\x1b[1;36m", ui.color)];
    let window: Vec<_> = rows.iter().take(limit).collect();
    if window.is_empty() {
        tbl_lines.push("      —  no match                   —       —  …".to_string());
    } else {
        for info in window {
            let is_self = info.pid == self_pid;
            let prefix = if is_self { "● " } else { "" };
            let name_disp = format!("{prefix}{}", info.name);
            let bar = styled_chars_to_ansi(
                &bar_single(
                    Some(info.cpu),
                    13,
                    0.0,
                    100.0,
                    ui.color && info.cpu >= ui.th_lo,
                ),
                ui.color,
            );
            let mut line = format!(
                "{}  {}  {}  {}  {}",
                colorize(
                    &pad_visible(&info.pid.to_string(), 7, true),
                    "\x1b[36m",
                    ui.color
                ),
                colorize(&pad_visible(&name_disp, 22, false), "\x1b[35m", ui.color),
                colorize(
                    &pad_visible(&format!("{:.1}", info.cpu), 6, true),
                    "\x1b[32m",
                    ui.color
                ),
                colorize(
                    &pad_visible(&format!("{:.1}", info.mem), 6, true),
                    "\x1b[33m",
                    ui.color
                ),
                bar,
            );
            if show_io {
                let (r_str, w_str) = match io_lookup(info.pid) {
                    Some((r, w_mb)) => (format!("{r:.1}"), format!("{w_mb:.1}")),
                    None => ("—".to_string(), "—".to_string()),
                };
                line.push_str(&format!(
                    "  {}  {}",
                    colorize(&pad_visible(&r_str, 8, true), "\x1b[34m", ui.color),
                    colorize(&pad_visible(&w_str, 8, true), "\x1b[31m", ui.color),
                ));
            }
            tbl_lines.push(line);
        }
    }

    let rev = if ui.reverse { " rev" } else { "" };
    let mut title = format!(
        "Processes · {} · sorted by {}{rev}",
        rows.len(),
        sort_label(ui.sort)
    );
    if !ui.filter_text.is_empty() {
        title.push_str(&format!(" · filter \"{}\"", ui.filter_text));
    }
    let tbl_panel = render_panel(&title, &tbl_lines, w, "\x1b[34m", ui.color);
    format!("{snap_panel}\n{tbl_panel}")
}

fn sort_label(sort: SortKey) -> &'static str {
    sort.as_label()
}

fn history_line_ansi(
    label: &str,
    hist: &History,
    width: usize,
    ui: &UiState,
    unit: &str,
    is_temp: bool,
) -> String {
    let label_w = 9usize;
    let stats_w = 24usize;
    let graph_w = width.saturating_sub(label_w + stats_w).max(8);
    let (lo, hi, last) = hist.stats();
    let bars = styled_chars_to_ansi(&hist.bars(graph_w, Some(0.0), None, ui.color), ui.color);
    let lbl = colorize(&format!("{label:<label_w$}"), BOLD, ui.color);

    match last {
        None => format!("{lbl}{bars}  {}", colorize("—", DIM, ui.color)),
        Some(v) => {
            let lvl = if is_temp {
                temp_style(Some(v), 55.0, 80.0)
            } else {
                pct_style(Some(v), ui.th_lo, ui.th_hi)
            };
            let val_str = colorize(
                &format!("{v:>5.1}{unit}"),
                &format!("{BOLD}{}", style_ansi(lvl)),
                ui.color,
            );
            let range_str = colorize(
                &format!("  lo {:.0} hi {:.0}", lo.unwrap_or(0.0), hi.unwrap_or(0.0)),
                DIM,
                ui.color,
            );
            let arr = arrow_ansi(hist.trend(), ui.color);
            format!("{lbl}{bars}  {val_str}{range_str}  {arr}")
        }
    }
}

/// Render the `procmon-rs stat` summary with history block charts and overview.
pub fn render_stat(
    sys_hist: &SystemHistory,
    snapshot: &SystemSnapshot,
    sample_count: usize,
    ui: &UiState,
    term_w: usize,
) -> String {
    let w = term_w.max(80);
    let inner_w = w.saturating_sub(4);
    let mut lines = vec![
        history_line_ansi("CPU", &sys_hist.cpu, inner_w, ui, "%", false),
        history_line_ansi("MEM", &sys_hist.mem, inner_w, ui, "%", false),
    ];
    for (idx, (_, hist)) in sys_hist.gpu.iter().enumerate() {
        lines.push(history_line_ansi(
            &format!("GPU{idx}"),
            hist,
            inner_w,
            ui,
            "%",
            false,
        ));
    }
    lines.push(history_line_ansi(
        "TEMP",
        &sys_hist.cpu_temp,
        inner_w,
        ui,
        "°C",
        true,
    ));
    for (idx, (_, hist)) in sys_hist.gpu_temp.iter().enumerate() {
        if hist.values().into_iter().any(|v| v.is_some()) {
            lines.push(history_line_ansi(
                &format!("GPU{idx}°"),
                hist,
                inner_w,
                ui,
                "°C",
                true,
            ));
        }
    }
    let charts_panel = render_panel(
        &format!("Block charts · {sample_count}s sample"),
        &lines,
        w,
        "\x1b[35m",
        ui.color,
    );

    let bar_w = (w / 3).clamp(10, 26);
    let mut ov = Vec::new();
    let cpu_lvl = pct_style(Some(snapshot.cpu), ui.th_lo, ui.th_hi);
    ov.push(format!(
        "{:<6} {}  {}",
        "CPU",
        colorize(
            &format!("{:.1}%", snapshot.cpu),
            style_ansi(cpu_lvl),
            ui.color
        ),
        styled_chars_to_ansi(
            &bar_single(Some(snapshot.cpu), bar_w, 0.0, 100.0, ui.color),
            ui.color
        )
    ));
    let mem_lvl = pct_style(Some(snapshot.mem_pct), ui.th_lo, ui.th_hi);
    ov.push(format!(
        "{:<6} {}  {}",
        "MEM",
        colorize(
            &format!(
                "{:.1}G/{:.1}G",
                snapshot.mem_used as f64 / 1024_f64.powi(3),
                snapshot.mem_total as f64 / 1024_f64.powi(3)
            ),
            style_ansi(mem_lvl),
            ui.color
        ),
        styled_chars_to_ansi(
            &bar_single(Some(snapshot.mem_pct), bar_w, 0.0, 100.0, ui.color),
            ui.color
        )
    ));
    if !snapshot.cores.is_empty() {
        ov.push(format!(
            "{:<6} {}",
            "CORES",
            styled_chars_to_ansi(&cores_bars(&snapshot.cores, ui.color), ui.color)
        ));
    }
    if let Some(temp) = snapshot.cpu_temp {
        ov.push(format!(
            "{:<6} {}",
            "TEMP",
            colorize(
                &format!("{temp:.1}°C"),
                style_ansi(temp_style(Some(temp), 55.0, 80.0)),
                ui.color
            )
        ));
    }
    if snapshot.swap_total > 0 {
        ov.push(format!(
            "{:<6} {:.1}/{:.1}G",
            "SWAP",
            snapshot.swap_used as f64 / 1024_f64.powi(3),
            snapshot.swap_total as f64 / 1024_f64.powi(3)
        ));
    }
    if let Some((l1, l5, l15)) = snapshot.loadavg {
        ov.push(format!("{:<6} {l1:.1} {l5:.1} {l15:.1}", "LOAD"));
    }
    if !snapshot.uptime.is_empty() {
        ov.push(format!(
            "{:<6} {}",
            "UP",
            colorize(&snapshot.uptime, DIM, ui.color)
        ));
    }
    let ov_panel = render_panel("Overview", &ov, w, "\x1b[32m", ui.color);
    format!("{charts_panel}\n{ov_panel}")
}

/// Render `ProcessHistory` sparkline for tests without TUI coupling.
pub fn format_proc_spark(ph: &ProcessHistory, pid: u32, color: bool) -> String {
    styled_chars_to_ansi(&ph.spark(pid, 12, Some(0.0), Some(100.0), color), color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::ProcessInfo;
    use std::path::PathBuf;

    fn sample_platform() -> PlatformInfo {
        PlatformInfo {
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
        }
    }

    #[test]
    fn render_doctor_contains_all_diagnostic_fields() {
        let out = render_doctor(
            &sample_platform(),
            GpuBackendKind::Apple,
            &[GpuDevice {
                index: 0,
                name: "Apple M5 (8-core)".to_string(),
                backend: GpuBackendKind::Apple,
                util_gpu: Some(12.0),
                util_mem: None,
                temp: None,
                fan: None,
                power: None,
                renderer_util: Some(10.0),
                tiler_util: Some(5.0),
                cores: Some(8),
                mem_used_bytes: None,
                mem_alloc_bytes: None,
            }],
            &PathBuf::from("/Users/test/.config/procmon/config.toml"),
            "1.100.1",
            "/usr/local/bin/procmon-rs",
            false,
        );
        assert!(out.contains("ProcMon Doctor (autodetect)"));
        assert!(out.contains("macOS (Apple Silicon, native arm64)"));
        assert!(out.contains("Apple M5 (8-core)"));
        assert!(out.contains("in-memory"));
        assert!(out.contains("Note: Apple GPU temp/fan/power"));
    }

    #[test]
    fn render_top_formats_snapshot_and_empty_match() {
        let snap = SystemSnapshot {
            cpu: 22.5,
            mem_used: 8 * 1024_u64.pow(3),
            mem_total: 16 * 1024_u64.pow(3),
            cores: vec![10.0, 50.0],
            infos: vec![ProcessInfo {
                pid: 42,
                name: "worker".to_string(),
                cpu: 12.0,
                mem: 3.4,
            }],
            ..Default::default()
        };
        let mut ui = UiState::new(SortKey::Cpu, false, 50.0, 80.0);
        let out = render_top(&snap, &ui, None, 10, 100, 42, &mut |_| None);
        assert!(out.contains("System Snapshot"));
        assert!(out.contains("● worker"));

        ui.filter_text = "missing_proc".to_string();
        let empty = render_top(&snap, &ui, None, 10, 100, 42, &mut |_| None);
        assert!(empty.contains("no match"));
    }

    #[test]
    fn render_stat_includes_charts_and_overview() {
        let mut sh = SystemHistory::new(10);
        sh.push(
            Some(25.0),
            Some(50.0),
            &[("Apple GPU".to_string(), Some(15.0))],
            None,
            &[],
        );
        let snap = SystemSnapshot {
            cpu: 25.0,
            mem_pct: 50.0,
            mem_used: 8 * 1024_u64.pow(3),
            mem_total: 16 * 1024_u64.pow(3),
            uptime: "2h 10m".to_string(),
            ..Default::default()
        };
        let ui = UiState::new(SortKey::Cpu, false, 50.0, 80.0);
        let out = render_stat(&sh, &snap, 2, &ui, 90);
        assert!(out.contains("Block charts · 2s sample"));
        assert!(out.contains("Overview"));
        assert!(out.contains("GPU0"));
    }
}
