# ProcMon-CLI

A lightweight CLI for monitoring system processes and their resource usage,
with in-memory ups/downs graphs. **No database, no background service, no
disk I/O** — everything lives in RAM and resets when you quit.

## Features

- Interactive `live` view (htop-style): sort, filter, scroll, pause, process
  detail, and help overlays
- Real-time ups/downs graphs (btop-style block bars) for CPU, Memory, and GPU,
  built in-memory
- Per-process CPU trend bars straight in the process table
- `watch <pid>`: dedicate the full screen to one process's CPU/Memory graphs
- One-shot `top` and `stat` snapshots for scripting / crontabs
- Apple Silicon support: auto-detects the integrated GPU (no sudo, no NVIDIA
  bits) and skips `pynvml` on macOS; NVIDIA via NVML on Linux/Windows
- Lightweight by design: sampling happens once per second (configurable),
  GPU `ioreg`/NVML calls are time-cached, per-process I/O reads are throttled,
  and history buffers are bounded — so the monitor itself uses almost no CPU

## Setup

```bash
uv sync               # installs dependencies (no Docker, no database)
uv run python -m src.procmon doctor   # autodetect platform / GPU
```

`doctor` reports platform (Apple Silicon / Rosetta / Intel / Linux), the GPU
backend in use (`apple` / `nvidia` / `none`), and the Python that will run.

## Usage

### Live monitoring

```bash
procmon live                       # full interactive live view
procmon live --interval 2          # sample every 2s (lighter)
procmon live --samples 120         # keep 2 minutes of history in RAM
```

Interactive keys:

| Key | Action |
| --- | --- |
| `q` | Quit |
| `Tab` / `←` `→` | Cycle sort column (cpu / mem / pid / name) |
| `r` | Reverse sort order |
| `/` | Filter processes by name (type to filter, `Esc` to clear) |
| `p` | Pause / resume sampling |
| `↑` `↓` / `PgUp` `PgDn` / `Home` `End` | Scroll the process table |
| `Space` | Select / deselect a row |
| `Enter` | Process detail view |
| `c` | Toggle colour |
| `h` / `?` | Help overlay (`Esc` closes overlays) |

The top panel shows the history graphs (last `--samples` samples) with
min/max/last and a trend arrow (▲ up · ▼ down · ► flat). Each process row in
the table carries a bar of its recent CPU%.

### One-shot snapshots

```bash
procmon top --limit 10             # sorted process list + CPU/MEM table
procmon stat --interval 0.5 --seconds 3   # short sample, system overview
```

### Watching a single process

```bash
procmon watch 1234
procmon watch 1234 --samples 300 --interval 0.5
```

Full-screen CPU and Memory ups/downs for one PID. `q` quits, `p` pauses.

### Configuration

`~/.config/procmon/config.toml` (all keys optional):

```toml
interval = 1.0        # seconds between samples
samples = 60          # live history buffer size
watch_samples = 120   # watch history buffer size
default_sort = "cpu"  # cpu | mem | pid | name
color = true

[thresholds]          # colour ramp for percentages
low = 50.0
high = 80.0
```

### Healthy defaults — low resource use

- Sampling is rate-limited to `--interval` (default 1s); the render loop
  re-reads only cached values between samples
- GPU polling is time-cached (backend re-probe ≤ every 30s, `ioreg` / NVML
  device reads ≤ every 2s)
- Per-process I/O counters are cached (≤ every 2s) and only read for the
  visible rows
- History buffers are bounded (default 60 samples; `live` caps at 300, `watch`
  at 600), so memory stays flat no matter how long you run it

## Notes

- On Apple Silicon, GPU temp/fan/power need `sudo powermetrics`; utilization,
  renderer/tiler % work without sudo via `ioreg`.
- `pynvml` is installed only on non-macOS platforms (see `pyproject.toml`).

## Rust Version (Side-by-Side)

The Rust implementation lives under `rust/` and builds `procmon-rs`. Both versions share `~/.config/procmon/config.toml` and run side by side without conflicts.

1. Run `brew install rust` to install the Rust toolchain on macOS.
2. Run `cargo build --manifest-path rust/Cargo.toml --release` to build the binary.
3. Run `./rust/target/release/procmon-rs doctor` to verify platform and GPU detection.
4. Run `./rust/target/release/procmon-rs live` to open the interactive process monitor.
5. Read [Migration.md](docs/Migration.md) and [Tasks.md](docs/Tasks.md) for architecture details and validation results.