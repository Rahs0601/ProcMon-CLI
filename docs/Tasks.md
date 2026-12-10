# ProcMon-CLI Migration Tasks

## Phase 1: Toolchain and Workspace Setup

- [x] Install Rust via Homebrew (`brew install rust`).
- [x] Verify `rustc`, `cargo`, `cargo clippy`, and `cargo fmt`.
- [x] Add `rust/target/` to `.gitignore`.
- [x] Create `docs/Migration.md` and `docs/Tasks.md` in ASD-STE100.

## Phase 2: Core Domain Modules

- [x] Scaffold `rust/Cargo.toml`, `rust/src/lib.rs`, and `rust/src/main.rs`.
- [x] Implement `rust/src/config.rs` with partial TOML merging and path lookup.
- [x] Implement `rust/src/cache.rs` with `Clock`, `TtlCache`, and `KeyedTtlCache`.
- [x] Implement `rust/src/graphs.rs` with gradients, charts, and bounded buffers.
- [x] Implement `rust/src/platform.rs` with OS, chip, Rosetta, and uptime helpers.
- [x] Implement `rust/src/sensors.rs` with `TempSensor` trait and zone scoring.
- [x] Implement `rust/src/gpu.rs` with Apple `ioreg`, NVIDIA CSV, and null backends.

## Phase 3: Metrics Sampler and UI State Machine

- [x] Implement `rust/src/sampler.rs` with `MetricsSource` and `SysinfoMetricsSource`.
- [x] Implement `rust/src/ui/state.rs` with pure keyboard handling, filtering, and sorting.

## Phase 4: Presentation Layer and CLI

- [x] Implement `rust/src/ui/stdout.rs` for `doctor`, `top`, and `stat`.
- [x] Implement `rust/src/ui/tui.rs` with `TerminalGuard` and `ratatui` views.
- [x] Implement `rust/src/cli.rs` and `rust/src/main.rs` with `clap` commands.

## Phase 5: Validation Suite (70% Effort)

- [x] Pass unit tests across all Rust modules.
- [x] Pass `ratatui::backend::TestBackend` UI render tests.
- [x] Pass CLI integration tests for all five subcommands.
- [x] Pass all Rust doc tests.
- [x] Pass `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`.
- [x] Build release binary with `cargo build --release`.
- [x] Pass all 17 Python tests with `uv run pytest -v`.
- [x] Pass Python-vs-Rust parity checks and record latency measurements.
- [x] Pass ASD-STE100 validation across docs and Rust doc comments.

## Phase 6: Documentation Finalization

- [x] Update `docs/Migration.md` with module statuses and real test metrics.
- [x] Mark all completed tasks in `docs/Tasks.md`.
- [x] Update `README.md` with side-by-side Rust usage instructions.
- [x] Re-run final validation checks after the last documentation edit.
