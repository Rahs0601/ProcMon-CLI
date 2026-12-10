//! System and per-process metrics sampling decoupled via `MetricsSource`.
//!
//! Uses `sysinfo` for cross-platform CPU, memory, network, and process metrics
//! while keeping disk, network, and I/O reads behind TTL caches.

use crate::cache::{KeyedTtlCache, TtlCache};
use crate::gpu::{short_gpu_labels, GpuBackendKind, GpuDevice, GpuManager};
use crate::platform::format_uptime;
use crate::sensors::CachedTempSensor;
use std::collections::HashMap;
use sysinfo::{Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

const IO_CACHE_TTL_SECS: f64 = 2.0;

/// Single process row in snapshots and process tables.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    /// Process identifier.
    pub pid: u32,
    /// Process executable name.
    pub name: String,
    /// CPU utilization percentage.
    pub cpu: f64,
    /// Resident memory percentage of total physical RAM.
    pub mem: f64,
}

/// Detailed process inspection fields for the detail overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessDetail {
    /// Process identifier.
    pub pid: u32,
    /// Process executable name.
    pub name: String,
    /// Process execution status string.
    pub status: String,
    /// Thread count when exposed by the OS.
    pub threads: Option<usize>,
    /// Resident set size in bytes.
    pub rss_bytes: u64,
    /// Parent process name or `"—"`.
    pub parent_name: String,
    /// Number of direct child processes.
    pub children_count: usize,
    /// Process start timestamp in Unix seconds.
    pub start_time_secs: u64,
    /// Open file descriptor count when exposed by the OS.
    pub fds: Option<usize>,
}

/// Lightweight sample for `procmon-rs watch <pid>`.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchSample {
    /// Process CPU utilization percentage.
    pub cpu: f64,
    /// Process memory percentage.
    pub mem: f64,
    /// Process resident memory in bytes.
    pub rss_bytes: u64,
    /// Process state string.
    pub status: String,
    /// Thread count when available.
    pub threads: Option<usize>,
}

/// Cumulative disk I/O byte totals across tracked processes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskSummary {
    /// Total read bytes.
    pub read_bytes: u64,
    /// Total written bytes.
    pub write_bytes: u64,
}

/// Cumulative network byte totals across interfaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetSummary {
    /// Total transmitted bytes.
    pub sent_bytes: u64,
    /// Total received bytes.
    pub recv_bytes: u64,
}

/// Complete system snapshot returned by one sampler tick.
#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    /// Overall CPU utilization percentage.
    pub cpu: f64,
    /// Per-core CPU utilization percentages.
    pub cores: Vec<f64>,
    /// Memory utilization percentage.
    pub mem_pct: f64,
    /// Used physical memory in bytes.
    pub mem_used: u64,
    /// Total physical memory in bytes.
    pub mem_total: u64,
    /// Swap utilization percentage.
    pub swap_pct: f64,
    /// Used swap in bytes.
    pub swap_used: u64,
    /// Total swap in bytes.
    pub swap_total: u64,
    /// System load averages `(1m, 5m, 15m)`.
    pub loadavg: Option<(f64, f64, f64)>,
    /// Formatted host uptime string.
    pub uptime: String,
    /// Cumulative disk counters when available.
    pub disk: Option<DiskSummary>,
    /// Cumulative network counters when available.
    pub net: Option<NetSummary>,
    /// Compact GPU utilization rows for history charts.
    pub gpu_rows: Vec<(String, Option<f64>)>,
    /// Compact GPU temperature rows for history charts.
    pub gpu_temps: Vec<(String, Option<f64>)>,
    /// Active GPU backend kind.
    pub gpu_backend: GpuBackendKind,
    /// Full GPU device list for the GPU panel.
    pub gpu_devices: Vec<GpuDevice>,
    /// Hottest CPU temperature reading in degrees Celsius.
    pub cpu_temp: Option<f64>,
    /// Sampled process rows.
    pub infos: Vec<ProcessInfo>,
    /// Total process count in `infos`.
    pub nprocs: usize,
}

/// Abstraction over live OS sampling for Dependency Inversion and testing.
pub trait MetricsSource: Send {
    /// Prime CPU and process baseline counters before the first tick.
    fn warmup(&mut self);
    /// Collect one full system and process snapshot.
    fn tick(&mut self) -> SystemSnapshot;
    /// Query detailed information for `pid`.
    fn process_detail(&mut self, pid: u32) -> Result<ProcessDetail, String>;
    /// Query cached `(read_mb, write_mb)` counters for `pid`.
    fn process_io_mb(&mut self, pid: u32) -> Option<(f64, f64)>;
    /// Return true when `pid` currently exists.
    fn pid_exists(&mut self, pid: u32) -> bool;
    /// Initialize watching a single `pid` and return its process name.
    fn watch_init(&mut self, pid: u32) -> Result<String, String>;
    /// Sample one CPU/memory tick for a watched `pid`.
    fn watch_sample(&mut self, pid: u32) -> Result<WatchSample, String>;
}

/// Live OS metrics source backed by `sysinfo`, `GpuManager`, and `CachedTempSensor`.
pub struct SysinfoMetricsSource {
    system: System,
    networks: Networks,
    gpu: GpuManager,
    temp_sensor: CachedTempSensor,
    net_cache: TtlCache<Option<NetSummary>>,
    disk_cache: TtlCache<Option<DiskSummary>>,
    proc_io_cache: KeyedTtlCache<u32, Option<(f64, f64)>>,
}

impl Default for SysinfoMetricsSource {
    fn default() -> Self {
        Self::new()
    }
}

impl SysinfoMetricsSource {
    /// Create a live OS metrics source with 2-second I/O caches.
    pub fn new() -> Self {
        Self {
            system: System::new(),
            networks: Networks::new_with_refreshed_list(),
            gpu: GpuManager::new(),
            temp_sensor: CachedTempSensor::new(),
            net_cache: TtlCache::new(IO_CACHE_TTL_SECS),
            disk_cache: TtlCache::new(IO_CACHE_TTL_SECS),
            proc_io_cache: KeyedTtlCache::new(IO_CACHE_TTL_SECS),
        }
    }

    fn refresh_processes_full(&mut self) {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_disk_usage(),
        );
    }
}

impl MetricsSource for SysinfoMetricsSource {
    fn warmup(&mut self) {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.refresh_processes_full();
    }

    fn tick(&mut self) -> SystemSnapshot {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.refresh_processes_full();
        self.proc_io_cache.prune_expired();

        let cpu = f64::from(self.system.global_cpu_usage());
        let cores: Vec<f64> = self
            .system
            .cpus()
            .iter()
            .map(|c| f64::from(c.cpu_usage()))
            .collect();

        let mem_total = self.system.total_memory();
        let mem_used = self.system.used_memory();
        let mem_pct = if mem_total > 0 {
            (mem_used as f64 / mem_total as f64) * 100.0
        } else {
            0.0
        };

        let swap_total = self.system.total_swap();
        let swap_used = self.system.used_swap();
        let swap_pct = if swap_total > 0 {
            (swap_used as f64 / swap_total as f64) * 100.0
        } else {
            0.0
        };

        let la = System::load_average();
        let loadavg = Some((la.one, la.five, la.fifteen));
        let uptime = format_uptime(System::uptime());

        let networks = &mut self.networks;
        let net = *self.net_cache.get_or_update(|| {
            networks.refresh(true);
            let mut sent = 0_u64;
            let mut recv = 0_u64;
            let mut any = false;
            for data in networks.values() {
                any = true;
                sent = sent.saturating_add(data.total_transmitted());
                recv = recv.saturating_add(data.total_received());
            }
            if any {
                Some(NetSummary {
                    sent_bytes: sent,
                    recv_bytes: recv,
                })
            } else {
                None
            }
        });

        let sys_ref = &self.system;
        let disk = *self.disk_cache.get_or_update(|| {
            let mut read_bytes = 0_u64;
            let mut write_bytes = 0_u64;
            for proc_item in sys_ref.processes().values() {
                let d = proc_item.disk_usage();
                read_bytes = read_bytes.saturating_add(d.total_read_bytes);
                write_bytes = write_bytes.saturating_add(d.total_written_bytes);
            }
            Some(DiskSummary {
                read_bytes,
                write_bytes,
            })
        });

        let gpu_backend = self.gpu.detect_backend();
        let gpu_devices = self.gpu.devices();
        let gpu_rows = short_gpu_labels(&self.gpu.summary());
        let gpu_temps = self.gpu.temp_summary();
        let cpu_temp = self.temp_sensor.get_cpu_temp();

        let infos: Vec<ProcessInfo> = self
            .system
            .processes()
            .iter()
            .map(|(pid, proc_item)| {
                let name = proc_item.name().to_string_lossy().into_owned();
                let mem_pct_proc = if mem_total > 0 {
                    (proc_item.memory() as f64 / mem_total as f64) * 100.0
                } else {
                    0.0
                };
                ProcessInfo {
                    pid: pid.as_u32(),
                    name: if name.is_empty() {
                        "?".to_string()
                    } else {
                        name
                    },
                    cpu: f64::from(proc_item.cpu_usage()),
                    mem: mem_pct_proc,
                }
            })
            .collect();
        let nprocs = infos.len();

        SystemSnapshot {
            cpu,
            cores,
            mem_pct,
            mem_used,
            mem_total,
            swap_pct,
            swap_used,
            swap_total,
            loadavg,
            uptime,
            disk,
            net,
            gpu_rows,
            gpu_temps,
            gpu_backend,
            gpu_devices,
            cpu_temp,
            infos,
            nprocs,
        }
    }

    fn process_detail(&mut self, pid: u32) -> Result<ProcessDetail, String> {
        let target = Pid::from_u32(pid);
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet),
        );
        let procs = self.system.processes();
        let Some(p) = procs.get(&target) else {
            return Err(format!("No process with PID {pid}"));
        };
        let parent_name = p
            .parent()
            .and_then(|ppid| procs.get(&ppid))
            .map(|parent| parent.name().to_string_lossy().into_owned())
            .unwrap_or_else(|| "—".to_string());
        let children_count = procs
            .values()
            .filter(|other| other.parent() == Some(target))
            .count();
        let threads = p.tasks().map(std::collections::HashSet::len);
        let fds = count_linux_fds(pid);

        Ok(ProcessDetail {
            pid,
            name: p.name().to_string_lossy().into_owned(),
            status: format!("{:?}", p.status()).to_ascii_lowercase(),
            threads,
            rss_bytes: p.memory(),
            parent_name,
            children_count,
            start_time_secs: p.start_time(),
            fds,
        })
    }

    fn process_io_mb(&mut self, pid: u32) -> Option<(f64, f64)> {
        let target = Pid::from_u32(pid);
        let sys = &self.system;
        *self.proc_io_cache.get_or_update(pid, || {
            let p = sys.processes().get(&target)?;
            let du = p.disk_usage();
            Some((
                du.total_read_bytes as f64 / 1024_f64.powi(2),
                du.total_written_bytes as f64 / 1024_f64.powi(2),
            ))
        })
    }

    fn pid_exists(&mut self, pid: u32) -> bool {
        let target = Pid::from_u32(pid);
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing(),
        );
        self.system.process(target).is_some()
    }

    fn watch_init(&mut self, pid: u32) -> Result<String, String> {
        let target = Pid::from_u32(pid);
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let Some(p) = self.system.process(target) else {
            return Err(format!("Cannot access PID {pid}."));
        };
        Ok(p.name().to_string_lossy().into_owned())
    }

    fn watch_sample(&mut self, pid: u32) -> Result<WatchSample, String> {
        let target = Pid::from_u32(pid);
        self.system.refresh_memory();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[target]),
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        let mem_total = self.system.total_memory();
        let Some(p) = self.system.process(target) else {
            return Err(format!("process {pid} exited"));
        };
        let rss_bytes = p.memory();
        let mem = if mem_total > 0 {
            (rss_bytes as f64 / mem_total as f64) * 100.0
        } else {
            0.0
        };
        Ok(WatchSample {
            cpu: f64::from(p.cpu_usage()),
            mem,
            rss_bytes,
            status: format!("{:?}", p.status()).to_ascii_lowercase(),
            threads: p.tasks().map(std::collections::HashSet::len),
        })
    }
}

#[cfg(target_os = "linux")]
fn count_linux_fds(pid: u32) -> Option<usize> {
    std::fs::read_dir(format!("/proc/{pid}/fd"))
        .ok()
        .map(Iterator::count)
}

#[cfg(not(target_os = "linux"))]
fn count_linux_fds(_pid: u32) -> Option<usize> {
    None
}

/// High-level sampler wrapper used by CLI commands and tests.
pub struct Sampler<M: MetricsSource = SysinfoMetricsSource> {
    /// Configured sample interval in seconds.
    pub interval: f64,
    /// Latest collected snapshot.
    pub state: SystemSnapshot,
    source: M,
}

impl Sampler<SysinfoMetricsSource> {
    /// Create a live OS sampler with the given interval.
    pub fn new(interval: f64) -> Self {
        Self::with_source(interval, SysinfoMetricsSource::new())
    }
}

impl<M: MetricsSource> Sampler<M> {
    /// Create a sampler using a custom `MetricsSource` implementation.
    pub fn with_source(interval: f64, source: M) -> Self {
        Self {
            interval,
            state: SystemSnapshot::default(),
            source,
        }
    }

    /// Warm up underlying OS counters.
    pub fn warmup(&mut self) {
        self.source.warmup();
    }

    /// Collect one fresh snapshot into `self.state`.
    pub fn tick(&mut self) {
        self.state = self.source.tick();
    }

    /// Access the underlying `MetricsSource` mutably.
    pub fn source_mut(&mut self) -> &mut M {
        &mut self.source
    }
}

/// Helper to build a test-friendly mock `ProcessInfo` list or snapshot.
pub fn sample_history_tuples(infos: &[ProcessInfo]) -> Vec<(u32, String, f64)> {
    infos
        .iter()
        .map(|i| (i.pid, i.name.clone(), i.cpu))
        .collect()
}

/// Format a map of PIDs cleanly in tests without unused warnings.
pub fn index_by_pid(infos: &[ProcessInfo]) -> HashMap<u32, &ProcessInfo> {
    infos.iter().map(|i| (i.pid, i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        warmed: bool,
        ticks: usize,
    }

    impl MetricsSource for FakeSource {
        fn warmup(&mut self) {
            self.warmed = true;
        }

        fn tick(&mut self) -> SystemSnapshot {
            self.ticks += 1;
            SystemSnapshot {
                cpu: 42.0,
                mem_pct: 55.0,
                infos: vec![ProcessInfo {
                    pid: 77,
                    name: "fake".to_string(),
                    cpu: 12.5,
                    mem: 3.0,
                }],
                nprocs: 1,
                ..SystemSnapshot::default()
            }
        }

        fn process_detail(&mut self, pid: u32) -> Result<ProcessDetail, String> {
            Err(format!("missing {pid}"))
        }

        fn process_io_mb(&mut self, _pid: u32) -> Option<(f64, f64)> {
            Some((1.5, 2.5))
        }

        fn pid_exists(&mut self, pid: u32) -> bool {
            pid == 77
        }

        fn watch_init(&mut self, pid: u32) -> Result<String, String> {
            if pid == 77 {
                Ok("fake".to_string())
            } else {
                Err("not found".to_string())
            }
        }

        fn watch_sample(&mut self, _pid: u32) -> Result<WatchSample, String> {
            Ok(WatchSample {
                cpu: 12.5,
                mem: 3.0,
                rss_bytes: 1024,
                status: "run".to_string(),
                threads: Some(1),
            })
        }
    }

    #[test]
    fn sampler_delegates_to_injected_metrics_source() {
        let src = FakeSource {
            warmed: false,
            ticks: 0,
        };
        let mut sampler = Sampler::with_source(1.0, src);
        sampler.warmup();
        sampler.tick();
        assert_eq!(sampler.state.cpu, 42.0);
        assert_eq!(sampler.state.nprocs, 1);
        assert!(sampler.source_mut().pid_exists(77));
        assert!(!sampler.source_mut().pid_exists(88));
        assert_eq!(sampler.source_mut().process_io_mb(77), Some((1.5, 2.5)));
        let map = index_by_pid(&sampler.state.infos);
        assert_eq!(map.get(&77).expect("pid 77").name, "fake");
    }
}
