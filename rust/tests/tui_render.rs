#![forbid(unsafe_code)]

use procmon_rs::config::SortKey;
use procmon_rs::gpu::{GpuBackendKind, GpuDevice};
use procmon_rs::graphs::{History, ProcessHistory, SystemHistory};
use procmon_rs::sampler::{ProcessDetail, ProcessInfo, SystemSnapshot, WatchSample};
use procmon_rs::ui::state::UiState;
use procmon_rs::ui::tui::{render_live, render_watch, LiveRenderContext, WatchRenderContext};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use std::collections::HashMap;

fn buffer_text(buf: &Buffer) -> String {
    let area = buf.area;
    let mut lines = Vec::with_capacity(area.height as usize);
    for y in 0..area.height {
        let mut line = String::with_capacity(area.width as usize);
        for x in 0..area.width {
            line.push_str(buf[(x, y)].symbol());
        }
        lines.push(line);
    }
    lines.join("\n")
}

fn sample_snapshot() -> SystemSnapshot {
    SystemSnapshot {
        cpu: 31.5,
        cores: vec![20.0, 45.0, 12.0, 80.0],
        mem_pct: 52.0,
        mem_used: 8 * 1024_u64.pow(3),
        mem_total: 16 * 1024_u64.pow(3),
        swap_pct: 10.0,
        swap_used: 1024_u64.pow(3),
        swap_total: 4 * 1024_u64.pow(3),
        loadavg: Some((1.2, 1.5, 1.3)),
        uptime: "3h 15m".to_string(),
        disk: None,
        net: None,
        gpu_rows: vec![("Apple GPU".to_string(), Some(22.0))],
        gpu_temps: Vec::new(),
        gpu_backend: GpuBackendKind::Apple,
        gpu_devices: vec![GpuDevice {
            index: 0,
            name: "Apple M5 (8-core)".to_string(),
            backend: GpuBackendKind::Apple,
            util_gpu: Some(22.0),
            util_mem: None,
            temp: None,
            fan: None,
            power: None,
            renderer_util: Some(18.0),
            tiler_util: Some(9.0),
            cores: Some(8),
            mem_used_bytes: Some(512 * 1024_u64.pow(2)),
            mem_alloc_bytes: Some(1024_u64.pow(3)),
        }],
        cpu_temp: Some(49.0),
        infos: vec![
            ProcessInfo {
                pid: 100,
                name: "worker".to_string(),
                cpu: 28.4,
                mem: 4.1,
            },
            ProcessInfo {
                pid: 42,
                name: "procmon-rs".to_string(),
                cpu: 1.2,
                mem: 0.4,
            },
        ],
        nprocs: 2,
    }
}

fn sample_histories() -> (SystemHistory, ProcessHistory, History) {
    let mut sh = SystemHistory::new(20);
    sh.push(
        Some(25.0),
        Some(50.0),
        &[("Apple GPU".to_string(), Some(20.0))],
        Some(48.0),
        &[],
    );
    sh.push(
        Some(31.5),
        Some(52.0),
        &[("Apple GPU".to_string(), Some(22.0))],
        Some(49.0),
        &[],
    );

    let mut ph = ProcessHistory::new(20, 30);
    ph.push(&[
        (100, "worker".to_string(), 20.0),
        (42, "procmon-rs".to_string(), 1.0),
    ]);
    ph.push(&[
        (100, "worker".to_string(), 28.4),
        (42, "procmon-rs".to_string(), 1.2),
    ]);

    let mut fh = History::new(20);
    fh.push(Some(20.0));
    fh.push(Some(28.4));
    (sh, ph, fh)
}

#[test]
fn live_wide_renders_overview_history_gpu_and_process_table() {
    let snap = sample_snapshot();
    let (sh, ph, fh) = sample_histories();
    let mut ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);
    let mut io_map = HashMap::new();
    io_map.insert(100, Some((12.3, 4.5)));

    let backend = TestBackend::new(130, 40);
    let mut terminal = Terminal::new(backend).expect("terminal");
    terminal
        .draw(|frame| {
            let mut ctx = LiveRenderContext {
                platform_summary:
                    "macOS (Apple Silicon, native arm64) · 10 vCPU · 16.0G · Apple GPU",
                snapshot: &snap,
                sys_hist: &sh,
                proc_hist: &ph,
                focus_hist: Some(&fh),
                focus_label: Some("PID 100"),
                detail: None,
                io_map: &io_map,
                self_pid: 42,
                ui: &mut ui,
            };
            render_live(frame, &mut ctx);
        })
        .expect("draw");

    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("ProcMon"));
    assert!(text.contains("Overview"));
    assert!(text.contains("History  (ups / downs)"));
    assert!(text.contains("Apple M5 (8-core)"));
    assert!(text.contains("Render%"));
    assert!(text.contains("Processes · 2 · sorted by CPU"));
    assert!(text.contains("● procmon-rs"));
    assert!(text.contains("R MB"));
    assert!(text.contains("12.3"));
}

#[test]
fn live_narrow_and_short_terminals_hide_gpu_band() {
    let snap = sample_snapshot();
    let (sh, ph, _) = sample_histories();
    let io_map = HashMap::new();

    for (w, h) in [(80_u16, 24_u16), (120_u16, 16_u16)] {
        let mut ui = UiState::new(SortKey::Cpu, false, 50.0, 80.0);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                let mut ctx = LiveRenderContext {
                    platform_summary: "Linux (x86_64)",
                    snapshot: &snap,
                    sys_hist: &sh,
                    proc_hist: &ph,
                    focus_hist: None,
                    focus_label: None,
                    detail: None,
                    io_map: &io_map,
                    self_pid: 42,
                    ui: &mut ui,
                };
                render_live(frame, &mut ctx);
            })
            .expect("draw");
        let text = buffer_text(terminal.backend().buffer());
        assert!(text.contains("Processes"));
        assert!(!text.contains("Render%"));
    }
}

#[test]
fn live_overlays_help_detail_filter_and_paused() {
    let snap = sample_snapshot();
    let (sh, ph, _) = sample_histories();
    let io_map = HashMap::new();

    // Help overlay
    let mut ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);
    ui.show_help = true;
    let mut terminal = Terminal::new(TestBackend::new(110, 32)).expect("terminal");
    terminal
        .draw(|frame| {
            let mut ctx = LiveRenderContext {
                platform_summary: "Test",
                snapshot: &snap,
                sys_hist: &sh,
                proc_hist: &ph,
                focus_hist: None,
                focus_label: None,
                detail: None,
                io_map: &io_map,
                self_pid: 42,
                ui: &mut ui,
            };
            render_live(frame, &mut ctx);
        })
        .expect("draw");
    let help_text = buffer_text(terminal.backend().buffer());
    assert!(help_text.contains("Keybindings"));
    assert!(help_text.contains("esc to close"));

    // Detail + Filter + Paused
    ui.show_help = false;
    ui.detail_pid = Some(100);
    ui.inputting = true;
    ui.input_buf = "work".to_string();
    ui.paused = true;
    let detail_ok = Ok(ProcessDetail {
        pid: 100,
        name: "worker".to_string(),
        status: "run".to_string(),
        threads: Some(4),
        rss_bytes: 50 * 1024_u64.pow(2),
        parent_name: "init".to_string(),
        children_count: 1,
        start_time_secs: 1_700_000_000,
        fds: None,
    });
    terminal
        .draw(|frame| {
            let mut ctx = LiveRenderContext {
                platform_summary: "Test",
                snapshot: &snap,
                sys_hist: &sh,
                proc_hist: &ph,
                focus_hist: None,
                focus_label: None,
                detail: Some(&detail_ok),
                io_map: &io_map,
                self_pid: 42,
                ui: &mut ui,
            };
            render_live(frame, &mut ctx);
        })
        .expect("draw");
    let detail_text = buffer_text(terminal.backend().buffer());
    assert!(detail_text.contains("Details · worker (100)"));
    assert!(detail_text.contains("sampling paused"));
    assert!(detail_text.contains("filter: work█"));
}

#[test]
fn watch_renders_active_and_gone_states() {
    let mut cpu_hist = History::new(20);
    cpu_hist.push(Some(14.0));
    cpu_hist.push(Some(18.5));
    let mut mem_hist = History::new(20);
    mem_hist.push(Some(3.2));
    let ui = UiState::new(SortKey::Cpu, true, 50.0, 80.0);
    let sample = WatchSample {
        cpu: 18.5,
        mem: 3.2,
        rss_bytes: 256 * 1024_u64.pow(2),
        status: "run".to_string(),
        threads: Some(2),
    };

    let mut terminal = Terminal::new(TestBackend::new(100, 25)).expect("terminal");
    terminal
        .draw(|frame| {
            let ctx = WatchRenderContext {
                platform_summary: "macOS",
                pid: 1234,
                name: "my_worker",
                sample: Some(&sample),
                gone_error: None,
                cpu_hist: &cpu_hist,
                mem_hist: &mem_hist,
                ui: &ui,
            };
            render_watch(frame, &ctx);
        })
        .expect("draw");
    let active = buffer_text(terminal.backend().buffer());
    assert!(active.contains("Process Details"));
    assert!(active.contains("my_worker"));
    assert!(active.contains("Ups / Downs (last 2 samples)"));
    assert!(active.contains("q quit  ·  p pause (off)"));

    terminal
        .draw(|frame| {
            let ctx = WatchRenderContext {
                platform_summary: "macOS",
                pid: 1234,
                name: "my_worker",
                sample: None,
                gone_error: Some("process 1234 exited"),
                cpu_hist: &cpu_hist,
                mem_hist: &mem_hist,
                ui: &ui,
            };
            render_watch(frame, &ctx);
        })
        .expect("draw");
    let gone = buffer_text(terminal.backend().buffer());
    assert!(gone.contains("Process 1234 unavailable"));
    assert!(gone.contains("process 1234 exited"));
}
