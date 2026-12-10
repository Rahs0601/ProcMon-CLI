//! Command-line interface matching the Python `procmon` commands and flags.

use crate::config::{self, SortKey};
use crate::gpu::GpuManager;
use crate::graphs::{History, ProcessHistory, SystemHistory};
use crate::platform::{get_platform_info, platform_summary};
use crate::sampler::{MetricsSource, Sampler, SysinfoMetricsSource};
use crate::ui::state::UiState;
use crate::ui::stdout::{render_doctor, render_stat, render_top};
use crate::ui::tui::{run_live, run_watch, LiveLoopParams, WatchLoopParams};
use clap::{Parser, Subcommand};
use std::io::IsTerminal;
use std::process;
use std::time::Duration;

/// Lightweight CLI for monitoring system processes in memory.
#[derive(Debug, Parser)]
#[command(
    name = "procmon-rs",
    version,
    about = "A CLI for monitoring system processes (in-memory, no database)."
)]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Interactive live view with block bar charts.
    Live {
        /// Initial case-insensitive partial process name filter.
        #[arg(short = 'n', long)]
        process_name: Option<String>,
        /// Focus on a single PID and add its history chart.
        #[arg(short = 'p', long)]
        pid: Option<u32>,
        /// History buffer capacity.
        #[arg(long)]
        samples: Option<usize>,
        /// Seconds between samples.
        #[arg(long)]
        interval: Option<f64>,
        /// Default sort column.
        #[arg(long, value_enum)]
        sort: Option<SortKey>,
    },
    /// Watch one process with full-screen CPU and memory charts.
    Watch {
        /// Target process ID to monitor.
        pid: u32,
        /// History buffer capacity.
        #[arg(long)]
        samples: Option<usize>,
        /// Seconds between samples.
        #[arg(long)]
        interval: Option<f64>,
    },
    /// One-shot snapshot of the process table.
    Top {
        /// Sort key.
        #[arg(long, value_enum)]
        sort: Option<SortKey>,
        /// Filter by process name.
        #[arg(short = 'n', long)]
        process_name: Option<String>,
        /// Filter by PID.
        #[arg(short = 'p', long)]
        pid: Option<u32>,
        /// Max rows to show.
        #[arg(long, default_value_t = 15)]
        limit: usize,
        /// Seconds to sample before snapshot.
        #[arg(long, default_value_t = 1.0)]
        interval: f64,
    },
    /// Sample briefly and print a system summary with block charts.
    Stat {
        /// Seconds between samples.
        #[arg(long, default_value_t = 1.0)]
        interval: f64,
        /// Total sample window duration in seconds.
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        /// History buffer capacity.
        #[arg(long)]
        samples: Option<usize>,
    },
    /// Autodetect platform, GPU, and runtime configuration.
    Doctor,
}

fn terminal_width() -> usize {
    crossterm::terminal::size()
        .map(|(w, _)| w as usize)
        .unwrap_or(100)
}

/// Parse CLI arguments and execute the selected subcommand.
pub fn run() -> i32 {
    let cli = Cli::parse();
    let cfg = config::load(None);
    let self_pid = process::id();
    let is_tty = std::io::stdout().is_terminal();

    match cli.command {
        Commands::Doctor => {
            let info = get_platform_info();
            let mut gpu = GpuManager::new();
            let backend = gpu.detect_backend();
            let devs = gpu.devices();
            let exe = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "procmon-rs".to_string());
            let ver = env!("CARGO_PKG_VERSION");
            let out = render_doctor(
                info,
                backend,
                &devs,
                &config::config_path(),
                ver,
                &exe,
                cfg.color && is_tty,
            );
            println!("{out}");
            0
        }
        Commands::Top {
            sort,
            process_name,
            pid,
            limit,
            interval,
        } => {
            let wait = interval.max(0.5);
            let mut sampler = Sampler::new(wait);
            sampler.warmup();
            std::thread::sleep(Duration::from_secs_f64(wait));
            sampler.tick();

            let mut ui = UiState::new(
                sort.unwrap_or(cfg.default_sort),
                cfg.color && is_tty,
                cfg.thresholds.low,
                cfg.thresholds.high,
            );
            if let Some(name) = process_name {
                ui.filter_text = name;
            }
            if pid.is_some() {
                ui.filter_text.clear();
            }

            let term_w = terminal_width().max(100);
            let snap = sampler.state.clone();
            let out = render_top(&snap, &ui, pid, limit, term_w, self_pid, &mut |p| {
                sampler.source_mut().process_io_mb(p)
            });
            println!("{out}");
            0
        }
        Commands::Stat {
            interval,
            seconds,
            samples,
        } => {
            let iv = interval.clamp(0.5, 10.0);
            let secs = seconds.clamp(1, 60);
            let n = ((secs as f64 / iv) as usize).max(2);
            let samples_n = samples.unwrap_or(n).clamp(10, 300);

            let mut sys_hist = SystemHistory::new(samples_n);
            let mut sampler = Sampler::new(iv);
            sampler.warmup();
            for _ in 0..n {
                std::thread::sleep(Duration::from_secs_f64(iv));
                sampler.tick();
                sys_hist.push(
                    Some(sampler.state.cpu),
                    Some(sampler.state.mem_pct),
                    &sampler.state.gpu_rows,
                    sampler.state.cpu_temp,
                    &sampler.state.gpu_temps,
                );
            }

            let ui = UiState::new(
                cfg.default_sort,
                cfg.color && is_tty,
                cfg.thresholds.low,
                cfg.thresholds.high,
            );
            let out = render_stat(&sys_hist, &sampler.state, n, &ui, terminal_width());
            println!("{out}");
            0
        }
        Commands::Live {
            process_name,
            pid,
            samples,
            interval,
            sort,
        } => {
            let iv = interval.unwrap_or(cfg.interval).clamp(0.5, 10.0);
            let cap = samples.unwrap_or(cfg.samples).clamp(10, 300);
            let mut sampler = Sampler::new(iv);

            if let Some(target_pid) = pid {
                if !sampler.source_mut().pid_exists(target_pid) {
                    eprintln!("No process with PID {target_pid}.");
                    return 0;
                }
            }

            let mut ui = UiState::new(
                sort.unwrap_or(cfg.default_sort),
                cfg.color,
                cfg.thresholds.low,
                cfg.thresholds.high,
            );
            if let Some(name) = process_name {
                ui.filter_text = name;
            }

            let mut sys_hist = SystemHistory::new(cap);
            let mut proc_hist = ProcessHistory::new(cap.min(30), 30);
            let mut focus_hist = pid.map(|_| History::new(cap));
            let info = get_platform_info();
            let mut gpu = GpuManager::new();
            let summary = platform_summary(info, gpu.detect_backend());

            let live_params = LiveLoopParams {
                focus_pid: pid,
                platform_summary: &summary,
                self_pid,
            };
            if let Err(err) = run_live(
                &mut sampler,
                &mut sys_hist,
                &mut proc_hist,
                focus_hist.as_mut(),
                &mut ui,
                &live_params,
            ) {
                eprintln!("TUI error: {err}");
                return 1;
            }
            0
        }
        Commands::Watch {
            pid,
            samples,
            interval,
        } => {
            let iv = interval.unwrap_or(cfg.interval).clamp(0.5, 10.0);
            let cap = samples.unwrap_or(cfg.watch_samples).clamp(10, 600);
            let mut source = SysinfoMetricsSource::new();
            let name = match source.watch_init(pid) {
                Ok(n) => n,
                Err(msg) => {
                    println!("{msg}");
                    return 0;
                }
            };
            let mut cpu_hist = History::new(cap);
            let mut mem_hist = History::new(cap);
            let mut ui = UiState::new(
                SortKey::Cpu,
                cfg.color,
                cfg.thresholds.low,
                cfg.thresholds.high,
            );
            let info = get_platform_info();
            let mut gpu = GpuManager::new();
            let summary = platform_summary(info, gpu.detect_backend());
            let watch_params = WatchLoopParams {
                pid,
                name: &name,
                interval: iv,
                platform_summary: &summary,
            };

            if let Err(err) = run_watch(
                &mut source,
                &mut cpu_hist,
                &mut mem_hist,
                &mut ui,
                &watch_params,
            ) {
                eprintln!("TUI error: {err}");
                return 1;
            }
            0
        }
    }
}
