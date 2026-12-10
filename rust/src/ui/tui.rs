//! Interactive `ratatui` terminal UI for `live` and `watch` commands.
//!
//! Pure frame builders (`render_live` and `render_watch`) accept `&mut Frame`
//! so `TestBackend` tests can assert layouts without a live TTY.

use crate::graphs::{
    bar_single, cores_bars, pct_style, temp_style, History, ProcessHistory, StyleLevel, StyledChar,
    SystemHistory, DOWN_ARROW, FLAT_ARROW, UP_ARROW,
};
use crate::sampler::{MetricsSource, ProcessDetail, Sampler, SystemSnapshot, WatchSample};
use crate::ui::state::{sort_and_filter, KeyInput, UiState};
use chrono::{DateTime, Local};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Paragraph, Row, Table};
use ratatui::{Frame, Terminal};
use std::collections::HashMap;
use std::io::{self, IsTerminal, Stdout};
use std::time::{Duration, Instant};

/// RAII terminal guard that restores raw mode and alternate screen on drop.
pub struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    /// Enter raw mode and alternate screen.
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen)?;
        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;
        Ok(Self { terminal })
    }

    /// Access the wrapped `ratatui::Terminal`.
    pub fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let _ = self.terminal.show_cursor();
    }
}

fn style_color(lvl: StyleLevel, color: bool) -> Style {
    if !color {
        return if lvl == StyleLevel::Dim {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default()
        };
    }
    match lvl {
        StyleLevel::Dim => Style::default().add_modifier(Modifier::DIM),
        StyleLevel::Green => Style::default().fg(Color::Green),
        StyleLevel::Yellow => Style::default().fg(Color::Yellow),
        StyleLevel::Red => Style::default().fg(Color::Red),
    }
}

/// Convert `StyledChar` items into owned `ratatui::text::Span` values.
pub fn to_spans(chars: &[StyledChar], color: bool) -> Vec<Span<'static>> {
    chars
        .iter()
        .map(|c| {
            let st = if !color {
                Style::default()
            } else if let Some(rgb) = c.color {
                Style::default().fg(Color::Rgb(rgb.0, rgb.1, rgb.2))
            } else if c.dim {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default()
            };
            Span::styled(c.ch.to_string(), st)
        })
        .collect()
}

fn arrow_span(arrow: &str, color: bool) -> Span<'static> {
    if !color {
        return Span::styled(
            arrow.to_string(),
            Style::default().add_modifier(Modifier::DIM),
        );
    }
    if arrow == UP_ARROW {
        Span::styled(
            UP_ARROW.to_string(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else if arrow == DOWN_ARROW {
        Span::styled(
            DOWN_ARROW.to_string(),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            FLAT_ARROW.to_string(),
            Style::default().add_modifier(Modifier::DIM),
        )
    }
}

/// Render context for one frame of the `live` TUI.
pub struct LiveRenderContext<'a> {
    /// Header platform summary string.
    pub platform_summary: &'a str,
    /// Latest system snapshot.
    pub snapshot: &'a SystemSnapshot,
    /// Rolling system metric histories.
    pub sys_hist: &'a SystemHistory,
    /// Rolling per-process CPU histories.
    pub proc_hist: &'a ProcessHistory,
    /// Optional focused PID history when the user passes `--pid`.
    pub focus_hist: Option<&'a History>,
    /// Optional focused PID label.
    pub focus_label: Option<&'a str>,
    /// Cached process detail when the detail overlay is open.
    pub detail: Option<&'a Result<ProcessDetail, String>>,
    /// Per-PID cached `(read_mb, write_mb)` map for visible rows.
    pub io_map: &'a HashMap<u32, Option<(f64, f64)>>,
    /// Monitor's own PID.
    pub self_pid: u32,
    /// Mutable interactive UI state (updated with `filtered_pids`).
    pub ui: &'a mut UiState,
}

fn history_line_ratatui(
    label: &str,
    hist: &History,
    width: usize,
    ui: &UiState,
    unit: &str,
    is_temp: bool,
) -> Line<'static> {
    let label_w = 9usize;
    let stats_w = 24usize;
    let graph_w = width.saturating_sub(label_w + stats_w).max(8);
    let (lo, hi, last) = hist.stats();

    let mut spans = vec![Span::styled(
        format!("{label:<label_w$}"),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    spans.extend(to_spans(
        &hist.bars(graph_w, Some(0.0), None, ui.color),
        ui.color,
    ));
    spans.push(Span::raw("  "));

    match last {
        None => spans.push(Span::styled(
            "—",
            Style::default().add_modifier(Modifier::DIM),
        )),
        Some(v) => {
            let lvl = if is_temp {
                temp_style(Some(v), 55.0, 80.0)
            } else {
                pct_style(Some(v), ui.th_lo, ui.th_hi)
            };
            spans.push(Span::styled(
                format!("{v:>5.1}{unit}"),
                style_color(lvl, ui.color).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!("  lo {:.0} hi {:.0}", lo.unwrap_or(0.0), hi.unwrap_or(0.0)),
                Style::default().add_modifier(Modifier::DIM),
            ));
            spans.push(Span::raw("  "));
            spans.push(arrow_span(hist.trend(), ui.color));
        }
    }
    Line::from(spans)
}

fn build_overview_lines(
    snapshot: &SystemSnapshot,
    bar_w: usize,
    ui: &UiState,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let cpu_lvl = pct_style(Some(snapshot.cpu), ui.th_lo, ui.th_hi);
    let mut cpu_spans = vec![
        Span::raw(format!("{:<6}", "CPU")),
        Span::styled(
            format!("{:.1}%", snapshot.cpu),
            style_color(cpu_lvl, ui.color).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    cpu_spans.extend(to_spans(
        &bar_single(Some(snapshot.cpu), bar_w, 0.0, 100.0, ui.color),
        ui.color,
    ));
    lines.push(Line::from(cpu_spans));

    let mem_lvl = pct_style(Some(snapshot.mem_pct), ui.th_lo, ui.th_hi);
    let mut mem_spans = vec![
        Span::raw(format!("{:<6}", "MEM")),
        Span::styled(
            format!(
                "{:.1}G/{:.1}G",
                snapshot.mem_used as f64 / 1024_f64.powi(3),
                snapshot.mem_total as f64 / 1024_f64.powi(3)
            ),
            style_color(mem_lvl, ui.color).add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
    ];
    mem_spans.extend(to_spans(
        &bar_single(Some(snapshot.mem_pct), bar_w, 0.0, 100.0, ui.color),
        ui.color,
    ));
    lines.push(Line::from(mem_spans));

    if !snapshot.cores.is_empty() {
        let mut core_spans = vec![Span::raw(format!("{:<6}", "CORES"))];
        core_spans.extend(to_spans(&cores_bars(&snapshot.cores, ui.color), ui.color));
        lines.push(Line::from(core_spans));
    }

    if let Some(temp) = snapshot.cpu_temp {
        lines.push(Line::from(vec![
            Span::raw(format!("{:<6}", "TEMP")),
            Span::styled(
                format!("{temp:.1}°C"),
                style_color(temp_style(Some(temp), 55.0, 80.0), ui.color)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    if snapshot.swap_total > 0 {
        lines.push(Line::from(vec![
            Span::raw(format!("{:<6}", "SWAP")),
            Span::styled(
                format!(
                    "{:.1}/{:.1}G",
                    snapshot.swap_used as f64 / 1024_f64.powi(3),
                    snapshot.swap_total as f64 / 1024_f64.powi(3)
                ),
                Style::default().add_modifier(Modifier::DIM),
            ),
        ]));
    }

    let mut io_spans = Vec::new();
    if let Some(d) = snapshot.disk {
        io_spans.push(Span::styled(
            format!(
                "Dis R {:.1}G W {:.1}G",
                d.read_bytes as f64 / 1024_f64.powi(3),
                d.write_bytes as f64 / 1024_f64.powi(3)
            ),
            Style::default().fg(Color::Blue),
        ));
    }
    if let Some(n) = snapshot.net {
        if !io_spans.is_empty() {
            io_spans.push(Span::raw("  "));
        }
        io_spans.push(Span::styled(
            format!(
                "Net ↑ {:.1}G ↓ {:.1}G",
                n.sent_bytes as f64 / 1024_f64.powi(3),
                n.recv_bytes as f64 / 1024_f64.powi(3)
            ),
            Style::default().fg(Color::Cyan),
        ));
    }
    if !io_spans.is_empty() {
        let mut row = vec![Span::raw(format!("{:<6}", "IO"))];
        row.extend(io_spans);
        lines.push(Line::from(row));
    }

    if let Some((l1, l5, l15)) = snapshot.loadavg {
        lines.push(Line::from(format!("{:<6}{l1:.1} {l5:.1} {l15:.1}", "LOAD")));
    }

    if !snapshot.uptime.is_empty() {
        lines.push(Line::from(vec![
            Span::raw(format!("{:<6}", "UP")),
            Span::styled(
                snapshot.uptime.clone(),
                Style::default().add_modifier(Modifier::DIM),
            ),
        ]));
    }

    if ui.paused {
        lines.push(Line::from(vec![
            Span::raw(format!("{:<6}", "PAUSE")),
            Span::styled("sampling paused", Style::default().fg(Color::Yellow)),
        ]));
    }
    lines
}

fn build_history_lines(ctx: &LiveRenderContext<'_>, right_w: usize) -> Vec<Line<'static>> {
    let mut lines = vec![
        history_line_ratatui("CPU", &ctx.sys_hist.cpu, right_w, ctx.ui, "%", false),
        history_line_ratatui("MEM", &ctx.sys_hist.mem, right_w, ctx.ui, "%", false),
    ];
    for (i, (_, hist)) in ctx.sys_hist.gpu.iter().enumerate() {
        lines.push(history_line_ratatui(
            &format!("GPU{i}"),
            hist,
            right_w,
            ctx.ui,
            "%",
            false,
        ));
    }
    lines.push(history_line_ratatui(
        "TEMP",
        &ctx.sys_hist.cpu_temp,
        right_w,
        ctx.ui,
        "°C",
        true,
    ));
    for (i, (_, hist)) in ctx.sys_hist.gpu_temp.iter().enumerate() {
        if hist.values().into_iter().any(|v| v.is_some()) {
            lines.push(history_line_ratatui(
                &format!("GPU{i}°"),
                hist,
                right_w,
                ctx.ui,
                "°C",
                true,
            ));
        }
    }
    if let Some(fh) = ctx.focus_hist {
        let lbl: String = ctx.focus_label.unwrap_or("PID").chars().take(6).collect();
        lines.push(Line::from(" "));
        lines.push(history_line_ratatui(&lbl, fh, right_w, ctx.ui, "%", false));
    }
    lines
}

/// Render the `live` interactive view into a `ratatui::Frame`.
pub fn render_live(frame: &mut Frame<'_>, ctx: &mut LiveRenderContext<'_>) {
    let area = frame.area();
    let term_w = area.width as usize;
    let term_h = area.height as usize;

    let left_w = ((term_w as f64 * 0.40) as usize).max(34);
    let right_w = term_w.saturating_sub(left_w + 4).max(16);
    let bar_w = left_w.saturating_sub(28).clamp(10, 26);

    let ov_lines = build_overview_lines(ctx.snapshot, bar_w, ctx.ui);
    let hist_lines = build_history_lines(ctx, right_w);
    let top_h = (ov_lines.len() + 2).max(hist_lines.len() + 2) as u16;

    let mut gpu_h: u16 = if term_w >= 88 && !ctx.snapshot.gpu_devices.is_empty() {
        (ctx.snapshot.gpu_devices.len() + 4) as u16
    } else {
        0
    };
    let mut detail_h: u16 = if ctx.ui.detail_pid.is_some() { 7 } else { 0 };

    let mut table_h = term_h as i32 - 3 - top_h as i32 - gpu_h as i32 - detail_h as i32 - 1;
    if table_h < 5 && gpu_h > 0 {
        gpu_h = 0;
        table_h = term_h as i32 - 3 - top_h as i32 - detail_h as i32 - 1;
    }
    if table_h < 4 && detail_h > 0 {
        detail_h = 0;
    }

    let mut constraints = vec![Constraint::Length(3), Constraint::Length(top_h)];
    if gpu_h > 0 {
        constraints.push(Constraint::Length(gpu_h));
    }
    if detail_h > 0 {
        constraints.push(Constraint::Length(detail_h));
    }
    constraints.push(Constraint::Min(4));
    constraints.push(Constraint::Length(1));

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);

    let mut idx = 0usize;

    // Status bar
    let status = Paragraph::new(Line::from(vec![
        Span::styled(
            "  ProcMon",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · {}", ctx.platform_summary),
            Style::default().add_modifier(Modifier::DIM),
        ),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan)),
    );
    frame.render_widget(status, chunks[idx]);
    idx += 1;

    // Top row: Overview + History
    let top_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Ratio(2, 5), Constraint::Ratio(3, 5)])
        .split(chunks[idx]);
    idx += 1;

    let ov_widget = Paragraph::new(ov_lines).block(
        Block::default()
            .title("Overview")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Green)),
    );
    frame.render_widget(ov_widget, top_chunks[0]);

    let hist_widget = Paragraph::new(hist_lines).block(
        Block::default()
            .title("History  (ups / downs)")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Magenta)),
    );
    frame.render_widget(hist_widget, top_chunks[1]);

    // Optional GPU band
    if gpu_h > 0 {
        render_gpu_band(frame, chunks[idx], ctx.snapshot);
        idx += 1;
    }

    // Optional Detail panel
    if detail_h > 0 {
        if let Some(pid) = ctx.ui.detail_pid {
            render_detail_panel(frame, chunks[idx], pid, ctx.detail);
        }
        idx += 1;
    }

    // Main area: Help overlay OR Process table
    if ctx.ui.show_help {
        render_help_panel(frame, chunks[idx]);
    } else {
        render_proc_table(frame, chunks[idx], ctx);
    }
    idx += 1;

    // Footer
    let footer_line = if ctx.ui.show_help {
        Line::from(Span::styled(
            "  ↑↓ scroll · esc to close",
            Style::default().add_modifier(Modifier::DIM),
        ))
    } else if ctx.ui.inputting {
        Line::from(Span::styled(
            format!("  filter: {}█", ctx.ui.input_buf),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ))
    } else {
        let mut hints =
            "  q quit  Tab sort  / filter  p pause  space select enter detail  h help  ● you"
                .to_string();
        if ctx.ui.paused {
            hints.push_str("   [PAUSED]");
        }
        Line::from(Span::styled(
            hints,
            Style::default().add_modifier(Modifier::DIM),
        ))
    };
    frame.render_widget(Paragraph::new(footer_line), chunks[idx]);
}

fn fmt_opt(v: Option<f64>) -> String {
    v.map_or_else(|| "N/A".to_string(), |x| format!("{x:.0}"))
}

fn render_gpu_band(frame: &mut Frame<'_>, area: Rect, snapshot: &SystemSnapshot) {
    let is_apple = snapshot.gpu_backend == crate::gpu::GpuBackendKind::Apple;
    let headers = if is_apple {
        vec!["GPU", "Name", "Util%", "Render%", "Tiler%", "Cores", "Mem"]
    } else {
        vec!["GPU", "Name", "GPU%", "Mem%", "Temp°C", "Fan%", "Power W"]
    };
    let rows: Vec<Row<'static>> = snapshot
        .gpu_devices
        .iter()
        .map(|d| {
            if is_apple {
                let mem = d.mem_used_bytes.map_or_else(
                    || "N/A".to_string(),
                    |b| format!("{:.1}G", b as f64 / 1024_f64.powi(3)),
                );
                let cores = d.cores.map_or_else(|| "N/A".to_string(), |c| c.to_string());
                Row::new(vec![
                    d.index.to_string(),
                    d.name.clone(),
                    fmt_opt(d.util_gpu),
                    fmt_opt(d.renderer_util),
                    fmt_opt(d.tiler_util),
                    cores,
                    mem,
                ])
            } else {
                Row::new(vec![
                    d.index.to_string(),
                    d.name.clone(),
                    fmt_opt(d.util_gpu),
                    fmt_opt(d.util_mem),
                    fmt_opt(d.temp),
                    fmt_opt(d.fan),
                    fmt_opt(d.power),
                ])
            }
        })
        .collect();

    let widths = [
        Constraint::Length(5),
        Constraint::Min(14),
        Constraint::Length(8),
        Constraint::Length(8),
        Constraint::Length(8),
        Constraint::Length(7),
        Constraint::Length(8),
    ];
    let table = Table::new(rows, widths)
        .header(
            Row::new(headers).style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        )
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Red)),
        );
    frame.render_widget(table, area);
}

fn render_detail_panel(
    frame: &mut Frame<'_>,
    area: Rect,
    pid: u32,
    detail: Option<&Result<ProcessDetail, String>>,
) {
    match detail {
        Some(Ok(d)) => {
            let dt = DateTime::from_timestamp(d.start_time_secs as i64, 0)
                .map(|utc| {
                    utc.with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_else(|| "—".to_string());
            let threads = d
                .threads
                .map_or_else(|| "n/a".to_string(), |t| t.to_string());
            let fds = d
                .fds
                .map_or_else(|| "—".to_string(), |n| format!("fds {n}"));
            let lines = vec![
                Line::from(format!("PID: {}    Name: {}", d.pid, d.name)),
                Line::from(format!("Status: {}    Threads: {}", d.status, threads)),
                Line::from(format!(
                    "RSS: {:.1}M    Parent: {}    Children: {}",
                    d.rss_bytes as f64 / 1024_f64.powi(2),
                    d.parent_name,
                    d.children_count
                )),
                Line::from(format!("Started: {dt}    Extra: {fds}")),
            ];
            let p = Paragraph::new(lines).block(
                Block::default()
                    .title(format!("Details · {} ({pid})", d.name))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Cyan)),
            );
            frame.render_widget(p, area);
        }
        Some(Err(err)) => {
            let p = Paragraph::new(Span::styled(
                format!("Process {pid} unavailable  {err}"),
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ))
            .block(
                Block::default()
                    .title(format!("PID {pid}"))
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(Color::Red)),
            );
            frame.render_widget(p, area);
        }
        None => {}
    }
}

fn render_help_panel(frame: &mut Frame<'_>, area: Rect) {
    let pairs = [
        ("q", "quit"),
        ("Tab / ←→", "cycle sort"),
        ("r", "reverse sort"),
        ("/", "search filter"),
        ("p", "pause sampling"),
        ("↑ ↓", "scroll"),
        ("space", "select visible row"),
        ("enter", "process details"),
        ("esc", "close overlay"),
        ("c", "toggle color"),
        ("h / ?", "this help"),
    ];
    let rows: Vec<Row<'static>> = pairs
        .iter()
        .map(|(k, v)| {
            Row::new(vec![
                Cell::from(Span::styled(
                    (*k).to_string(),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )),
                Cell::from((*v).to_string()),
            ])
        })
        .collect();
    let table = Table::new(rows, [Constraint::Length(14), Constraint::Min(20)]).block(
        Block::default()
            .title("Keybindings · combine with `procmon-rs watch <pid>`")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Green)),
    );
    frame.render_widget(table, area);
}

fn render_proc_table(frame: &mut Frame<'_>, area: Rect, ctx: &mut LiveRenderContext<'_>) {
    let infos = sort_and_filter(&ctx.snapshot.infos, ctx.ui);
    ctx.ui.filtered_pids = infos.iter().map(|i| i.pid).collect();
    let term_w = area.width as usize;
    let wide = term_w >= 112;
    let max_rows = (area.height as usize).saturating_sub(4).max(1);
    let scroll = ctx.ui.scroll.min(infos.len().saturating_sub(1));
    ctx.ui.scroll = scroll;

    let window: Vec<_> = infos.iter().skip(scroll).take(max_rows).collect();
    let cursor_pid = window.first().map(|i| i.pid);

    let mut headers = vec![
        Cell::from("PID"),
        Cell::from("Process"),
        Cell::from("CPU%"),
        Cell::from("MEM%"),
        Cell::from("Trend"),
        Cell::from("Graph"),
    ];
    if wide {
        headers.push(Cell::from("R MB"));
        headers.push(Cell::from("W MB"));
    }

    let mut rows: Vec<Row<'static>> = Vec::with_capacity(window.len().max(1));
    if window.is_empty() {
        rows.push(Row::new(vec!["—", "no match", "—", "—", "…", "…"]));
    } else {
        for info in window {
            let is_self = info.pid == ctx.self_pid;
            let mut name_spans = Vec::new();
            if is_self {
                name_spans.push(Span::styled(
                    "● ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if Some(info.pid) == ctx.ui.selected_pid {
                name_spans.push(Span::styled(
                    "◆ ",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if Some(info.pid) == cursor_pid {
                name_spans.push(Span::styled(
                    "▸ ",
                    Style::default().add_modifier(Modifier::DIM),
                ));
            }
            name_spans.push(Span::styled(
                info.name.clone(),
                Style::default().fg(Color::Magenta),
            ));

            let mut trend_spans = to_spans(
                &ctx.proc_hist
                    .spark(info.pid, 12, Some(0.0), Some(100.0), ctx.ui.color),
                ctx.ui.color,
            );
            trend_spans.push(Span::raw(" "));
            trend_spans.push(arrow_span(ctx.proc_hist.trend(info.pid), ctx.ui.color));

            let graph_spans = to_spans(
                &bar_single(
                    Some(info.cpu),
                    13,
                    0.0,
                    100.0,
                    ctx.ui.color && info.cpu >= ctx.ui.th_lo,
                ),
                ctx.ui.color,
            );

            let mut cells = vec![
                Cell::from(Span::styled(
                    info.pid.to_string(),
                    if is_self {
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Cyan)
                    },
                )),
                Cell::from(Line::from(name_spans)),
                Cell::from(Span::styled(
                    format!("{:.1}", info.cpu),
                    Style::default().fg(Color::Green),
                )),
                Cell::from(Span::styled(
                    format!("{:.1}", info.mem),
                    Style::default().fg(Color::Yellow),
                )),
                Cell::from(Line::from(trend_spans)),
                Cell::from(Line::from(graph_spans)),
            ];
            if wide {
                let io = ctx.io_map.get(&info.pid).copied().flatten();
                let (r_s, w_s) = match io {
                    Some((r, w)) => (format!("{r:.1}"), format!("{w:.1}")),
                    None => ("—".to_string(), "—".to_string()),
                };
                cells.push(Cell::from(Span::styled(
                    r_s,
                    Style::default().fg(Color::Blue),
                )));
                cells.push(Cell::from(Span::styled(
                    w_s,
                    Style::default().fg(Color::Red),
                )));
            }
            let mut row = Row::new(cells);
            if is_self {
                row = row.style(Style::default().add_modifier(Modifier::BOLD));
            }
            rows.push(row);
        }
    }

    let mut widths = vec![
        Constraint::Length((term_w / 22).max(6) as u16),
        Constraint::Min((term_w / 7).max(14) as u16),
        Constraint::Length(7),
        Constraint::Length(7),
        Constraint::Length(16),
        Constraint::Length(14),
    ];
    if wide {
        widths.push(Constraint::Length(8));
        widths.push(Constraint::Length(8));
    }

    let rev = if ctx.ui.reverse { " rev" } else { "" };
    let mut title = format!(
        "Processes · {} · sorted by {}{rev}",
        infos.len(),
        ctx.ui.sort.as_label()
    );
    if !ctx.ui.filter_text.is_empty() {
        title.push_str(&format!(" · filter \"{}\"", ctx.ui.filter_text));
    }

    let table = Table::new(rows, widths)
        .header(
            Row::new(headers).style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        )
        .block(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Blue)),
        );
    frame.render_widget(table, area);
}

/// Render context for one frame of the `watch` TUI.
pub struct WatchRenderContext<'a> {
    /// Header platform summary string.
    pub platform_summary: &'a str,
    /// Watched PID.
    pub pid: u32,
    /// Process name.
    pub name: &'a str,
    /// Latest sample when active.
    pub sample: Option<&'a WatchSample>,
    /// Error message when process exited or became inaccessible.
    pub gone_error: Option<&'a str>,
    /// CPU% history buffer.
    pub cpu_hist: &'a History,
    /// MEM% history buffer.
    pub mem_hist: &'a History,
    /// UI state (for colors, thresholds, pause).
    pub ui: &'a UiState,
}

fn watch_line_ratatui(label: &str, hist: &History, width: usize, ui: &UiState) -> Line<'static> {
    let stats_w = 24usize;
    let graph_w = width.saturating_sub(stats_w).max(8);
    let (lo, hi, last) = hist.stats();
    let mut spans = vec![Span::styled(
        format!("{label:<6}"),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    spans.extend(to_spans(
        &hist.bars(graph_w, Some(0.0), None, ui.color),
        ui.color,
    ));
    spans.push(Span::raw("  "));
    match last {
        None => spans.push(Span::styled(
            "—",
            Style::default().add_modifier(Modifier::DIM),
        )),
        Some(v) => {
            let lvl = pct_style(Some(v), ui.th_lo, ui.th_hi);
            spans.push(Span::styled(
                format!("{v:>6.1}%"),
                style_color(lvl, ui.color).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!("  lo {:.1} hi {:.1}", lo.unwrap_or(0.0), hi.unwrap_or(0.0)),
                Style::default().add_modifier(Modifier::DIM),
            ));
            spans.push(Span::raw("  "));
            spans.push(arrow_span(hist.trend(), ui.color));
        }
    }
    Line::from(spans)
}

/// Render the `watch` view into a `ratatui::Frame`.
pub fn render_watch(frame: &mut Frame<'_>, ctx: &WatchRenderContext<'_>) {
    let area = frame.area();
    let graph_w = (area.width as usize).saturating_sub(40).clamp(16, 120);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Length(7),
            Constraint::Min(5),
            Constraint::Length(1),
        ])
        .split(area);

    let status = Paragraph::new(Line::from(vec![
        Span::styled(
            "  ProcMon",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · {}", ctx.platform_summary),
            Style::default().add_modifier(Modifier::DIM),
        ),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan)),
    );
    frame.render_widget(status, chunks[0]);

    if let Some(err) = ctx.gone_error {
        let info = Paragraph::new(Span::styled(
            format!("Process {} unavailable — {err}", ctx.pid),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ))
        .block(
            Block::default()
                .title(format!("PID {} · {}", ctx.pid, ctx.name))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Red)),
        );
        frame.render_widget(info, chunks[1]);

        let empty_graphs = Paragraph::new("").block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Magenta)),
        );
        frame.render_widget(empty_graphs, chunks[2]);
    } else if let Some(s) = ctx.sample {
        let threads_str = s
            .threads
            .map_or_else(|| "n/a".to_string(), |t| t.to_string());
        let info_lines = vec![
            Line::from(format!("PID: {}    Process: {}", ctx.pid, ctx.name)),
            Line::from(format!(
                "CPU: {:.1}%    Memory: {:.1}% ({:.2}G)",
                s.cpu,
                s.mem,
                s.rss_bytes as f64 / 1024_f64.powi(3)
            )),
            Line::from(format!("Status: {}    Threads: {threads_str}", s.status)),
        ];
        let info = Paragraph::new(info_lines).block(
            Block::default()
                .title("Process Details")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Cyan)),
        );
        frame.render_widget(info, chunks[1]);

        let g_lines = vec![
            watch_line_ratatui("CPU%", ctx.cpu_hist, graph_w, ctx.ui),
            watch_line_ratatui("MEM%", ctx.mem_hist, graph_w, ctx.ui),
        ];
        let graphs = Paragraph::new(g_lines).block(
            Block::default()
                .title(format!("Ups / Downs (last {} samples)", ctx.cpu_hist.len()))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Magenta)),
        );
        frame.render_widget(graphs, chunks[2]);
    }

    let pause_state = if ctx.ui.paused { "on" } else { "off" };
    frame.render_widget(
        Paragraph::new(Span::styled(
            format!("  q quit  ·  p pause ({pause_state})"),
            Style::default().add_modifier(Modifier::DIM),
        )),
        chunks[3],
    );
}

fn map_key_event(key: KeyEvent) -> Option<KeyInput> {
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return Some(KeyInput::CtrlC);
    }
    match key.code {
        KeyCode::Char(c) => Some(KeyInput::Char(c)),
        KeyCode::Tab => Some(KeyInput::Tab),
        KeyCode::Left => Some(KeyInput::Left),
        KeyCode::Right => Some(KeyInput::Right),
        KeyCode::Up => Some(KeyInput::Up),
        KeyCode::Down => Some(KeyInput::Down),
        KeyCode::PageUp => Some(KeyInput::PageUp),
        KeyCode::PageDown => Some(KeyInput::PageDown),
        KeyCode::Home => Some(KeyInput::Home),
        KeyCode::End => Some(KeyInput::End),
        KeyCode::Enter => Some(KeyInput::Enter),
        KeyCode::Esc => Some(KeyInput::Esc),
        KeyCode::Backspace => Some(KeyInput::Backspace),
        _ => None,
    }
}

fn autoquit_duration() -> Option<Duration> {
    std::env::var("PROCMON_AUTOQUIT")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|&secs| secs > 0.0)
        .map(Duration::from_secs_f64)
}

fn push_live_samples(
    snapshot: &SystemSnapshot,
    sys_hist: &mut SystemHistory,
    proc_hist: &mut ProcessHistory,
    focus_hist: Option<&mut History>,
    focus_pid: Option<u32>,
) {
    sys_hist.push(
        Some(snapshot.cpu),
        Some(snapshot.mem_pct),
        &snapshot.gpu_rows,
        snapshot.cpu_temp,
        &snapshot.gpu_temps,
    );
    let tuples: Vec<(u32, String, f64)> = snapshot
        .infos
        .iter()
        .map(|i| (i.pid, i.name.clone(), i.cpu))
        .collect();
    proc_hist.push(&tuples);
    if let (Some(fh), Some(target_pid)) = (focus_hist, focus_pid) {
        if let Some(info) = snapshot.infos.iter().find(|i| i.pid == target_pid) {
            fh.push(Some(info.cpu));
        }
    }
}

/// Configuration for `run_live` interactive loop.
pub struct LiveLoopParams<'a> {
    /// Optional focused PID when the user sets `--pid`.
    pub focus_pid: Option<u32>,
    /// Platform summary line for the top bar.
    pub platform_summary: &'a str,
    /// Monitor's own PID.
    pub self_pid: u32,
}

/// Run the interactive `live` TUI event loop.
pub fn run_live<M: MetricsSource>(
    sampler: &mut Sampler<M>,
    sys_hist: &mut SystemHistory,
    proc_hist: &mut ProcessHistory,
    mut focus_hist: Option<&mut History>,
    ui: &mut UiState,
    params: &LiveLoopParams<'_>,
) -> io::Result<()> {
    sampler.warmup();
    sampler.tick();
    push_live_samples(
        &sampler.state,
        sys_hist,
        proc_hist,
        focus_hist.as_deref_mut(),
        params.focus_pid,
    );

    let autoquit = autoquit_duration();
    let started = Instant::now();
    let sample_every = Duration::from_secs_f64(sampler.interval);
    let mut last_sample = Instant::now();
    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut cached_detail: Option<(u32, Result<ProcessDetail, String>)> = None;
    let mut io_map: HashMap<u32, Option<(f64, f64)>> = HashMap::new();

    if !io::stdout().is_terminal() {
        if !ui.quit {
            loop {
                if autoquit.is_some_and(|limit| started.elapsed() >= limit) {
                    break;
                }
                if !ui.paused && last_sample.elapsed() >= sample_every {
                    last_sample = Instant::now();
                    sampler.tick();
                    push_live_samples(
                        &sampler.state,
                        sys_hist,
                        proc_hist,
                        focus_hist.as_deref_mut(),
                        params.focus_pid,
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        return Ok(());
    }

    let mut guard = TerminalGuard::enter()?;
    let focus_lbl = params.focus_pid.map(|p| format!("PID {p}"));

    while !ui.quit {
        if autoquit.is_some_and(|limit| started.elapsed() >= limit) {
            break;
        }
        if !ui.paused && last_sample.elapsed() >= sample_every {
            last_sample = Instant::now();
            sampler.tick();
            push_live_samples(
                &sampler.state,
                sys_hist,
                proc_hist,
                focus_hist.as_deref_mut(),
                params.focus_pid,
            );
            io_map.clear();
            let ordered = sort_and_filter(&sampler.state.infos, ui);
            for info in ordered.into_iter().take(40) {
                let io = sampler.source_mut().process_io_mb(info.pid);
                io_map.insert(info.pid, io);
            }
        }

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(k) = event::read()? {
                if let Some(mapped) = map_key_event(k) {
                    ui.handle_key(mapped);
                    last_render = Instant::now() - Duration::from_secs(1);
                }
            }
        }

        if let Some(target_pid) = ui.detail_pid {
            let needs_fetch = cached_detail.as_ref().is_none_or(|(p, _)| *p != target_pid);
            if needs_fetch {
                let res = sampler.source_mut().process_detail(target_pid);
                cached_detail = Some((target_pid, res));
            }
        } else {
            cached_detail = None;
        }

        if last_render.elapsed() >= Duration::from_millis(250) {
            let detail_ref = cached_detail.as_ref().map(|(_, r)| r);
            guard.terminal_mut().draw(|frame| {
                let mut ctx = LiveRenderContext {
                    platform_summary: params.platform_summary,
                    snapshot: &sampler.state,
                    sys_hist,
                    proc_hist,
                    focus_hist: focus_hist.as_deref(),
                    focus_label: focus_lbl.as_deref(),
                    detail: detail_ref,
                    io_map: &io_map,
                    self_pid: params.self_pid,
                    ui,
                };
                render_live(frame, &mut ctx);
            })?;
            last_render = Instant::now();
        }
    }
    Ok(())
}

fn sample_watch_tick<M: MetricsSource>(
    source: &mut M,
    pid: u32,
    cpu_hist: &mut History,
    mem_hist: &mut History,
    current_sample: &mut Option<WatchSample>,
    gone_error: &mut Option<String>,
) {
    if gone_error.is_some() {
        return;
    }
    match source.watch_sample(pid) {
        Ok(s) => {
            cpu_hist.push(Some(s.cpu));
            mem_hist.push(Some(s.mem));
            *current_sample = Some(s);
        }
        Err(e) => {
            *gone_error = Some(e);
        }
    }
}

/// Configuration for `run_watch` interactive loop.
pub struct WatchLoopParams<'a> {
    /// Watched process ID.
    pub pid: u32,
    /// Watched process name.
    pub name: &'a str,
    /// Sample interval in seconds.
    pub interval: f64,
    /// Platform summary line for the top bar.
    pub platform_summary: &'a str,
}

/// Run the interactive `watch` TUI event loop for one PID.
pub fn run_watch<M: MetricsSource>(
    source: &mut M,
    cpu_hist: &mut History,
    mem_hist: &mut History,
    ui: &mut UiState,
    params: &WatchLoopParams<'_>,
) -> io::Result<()> {
    let autoquit = autoquit_duration();
    let started = Instant::now();
    let sample_every = Duration::from_secs_f64(params.interval);
    let mut last_sample = Instant::now();
    let mut last_render = Instant::now() - Duration::from_secs(1);
    let mut current_sample: Option<WatchSample> = None;
    let mut gone_error: Option<String> = None;

    sample_watch_tick(
        source,
        params.pid,
        cpu_hist,
        mem_hist,
        &mut current_sample,
        &mut gone_error,
    );

    if !io::stdout().is_terminal() {
        if !ui.quit {
            loop {
                if autoquit.is_some_and(|limit| started.elapsed() >= limit) {
                    break;
                }
                if !ui.paused && last_sample.elapsed() >= sample_every {
                    last_sample = Instant::now();
                    sample_watch_tick(
                        source,
                        params.pid,
                        cpu_hist,
                        mem_hist,
                        &mut current_sample,
                        &mut gone_error,
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        return Ok(());
    }

    let mut guard = TerminalGuard::enter()?;
    while !ui.quit {
        if autoquit.is_some_and(|limit| started.elapsed() >= limit) {
            break;
        }
        if gone_error.is_none() && !ui.paused && last_sample.elapsed() >= sample_every {
            last_sample = Instant::now();
            sample_watch_tick(
                source,
                params.pid,
                cpu_hist,
                mem_hist,
                &mut current_sample,
                &mut gone_error,
            );
        }

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(k) = event::read()? {
                if let Some(mapped) = map_key_event(k) {
                    match mapped {
                        KeyInput::Char('p') => ui.paused = !ui.paused,
                        KeyInput::Char('q') | KeyInput::CtrlC => break,
                        _ => {}
                    }
                    last_render = Instant::now() - Duration::from_secs(1);
                }
            }
        }

        if last_render.elapsed() >= Duration::from_millis(250) {
            guard.terminal_mut().draw(|frame| {
                let ctx = WatchRenderContext {
                    platform_summary: params.platform_summary,
                    pid: params.pid,
                    name: params.name,
                    sample: current_sample.as_ref(),
                    gone_error: gone_error.as_deref(),
                    cpu_hist,
                    mem_hist,
                    ui,
                };
                render_watch(frame, &ctx);
            })?;
            last_render = Instant::now();
        }
    }
    Ok(())
}
