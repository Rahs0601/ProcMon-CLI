# ProcMon-CLI

A CLI tool for monitoring system processes and their resource usage, with historical data storage in TimescaleDB (or a zero-setup local SQLite file).

## Features

- Live process monitoring (CPU, Memory, GPU)
- Historical data collection and storage (TimescaleDB via Docker, or local SQLite)
- Aggregated historical data (hourly, daily, weekly, monthly)
- Apple Silicon support: auto-detects the integrated GPU (no sudo, no NVIDIA bits) and skips `pynvml` on macOS

## Setup

### 0. Check your machine (autodetect)

```bash
uv sync
uv run python -m src.procmon.cli doctor
```

`doctor` reports platform (Apple Silicon / Rosetta / Intel / Linux), the GPU
backend in use (`apple` / `nvidia` / `none`), database reachability, Docker,
and Python -- so you know what will work before starting anything.

### 1a. Database Setup -- local mode (no Docker, recommended on Apple Silicon)

Nothing to install. If PostgreSQL is unreachable, ProcMon automatically uses
a local SQLite file at `./data/procmon-local.db` (stdlib only):

```bash
uv run python -m src.procmon.cli setup-db
```

Optional overrides:

```bash
DATABASE_URL="sqlite:///./data/my.db" procmon setup-db   # explicit SQLite file
PROCMON_SQLITE_PATH=/tmp/procmon.db procmon setup-db     # fallback location
PROCMON_NO_SQLITE_FALLBACK=1 procmon setup-db            # Postgres-only (CI)
```

### 1b. Database Setup -- TimescaleDB with Docker (optional)

Ensure you have Docker and Docker Compose installed. The compose file pins a
multi-arch image (`timescale/timescaledb:2.17.2-pg17`) so Apple Silicon pulls
a native ARM64 image:

```bash
docker compose up -d
uv run python -m src.procmon.cli setup-db
```

Set `DATABASE_URL=postgresql://procmon:password@localhost:5432/procmon` (the
default) to use it. `--aggregate` queries use TimescaleDB continuous
aggregates there; in local SQLite mode the same flags are emulated in SQL.

### 2. Application Setup

```bash
# Navigate to the project directory
cd ProcMon-CLI

# Install dependencies (uv fetches a native ARM64 Python on Apple Silicon;
# pynvml is installed on Linux/Windows only)
uv sync
```

## Usage

### Live Monitoring

To view real-time process information:

```bash
procmon live
```

### Historical Data Collection

To start the background data collection service, run:

```bash
procmon start-collector
```

This will run the collector in the background, continuously collecting process data.

To check the status of the collector:

```bash
procmon status-collector
```

To stop the collector:

```bash
procmon stop-collector
```

### Querying Historical Data

To query historical process data, use the `history` command. You can filter by process name, PID, time range, and aggregate data.

```bash
procmon history --process-name python --start-time "2 hours ago" --aggregate hourly
procmon history --pid 1234 --end-time "now"
procmon history -n chrome -s "2023-01-01" -e "2023-01-02" -a daily
```

**Output Formats:**
You can specify the output format using the `-o` or `--output-format` option. Supported formats are `table` (default), `json`, and `csv`.

```bash
procmon history -n python -o json
procmon history -a daily -o csv
```
