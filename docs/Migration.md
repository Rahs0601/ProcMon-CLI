# ProcMon-CLI Migration Guide (Python to Rust)

## 1. Migration Scope and Side-by-Side Layout

This project migrates `ProcMon-CLI` from Python to Rust. Both versions run side by side in the same repository. The Python source stays unchanged under `src/procmon/` and `tests/`. The Rust crate lives under `rust/` and builds the `procmon-rs` binary. Both binaries read the same configuration file at `~/.config/procmon/config.toml`.

| Component | Python Path | Rust Path |
| --- | --- | --- |
| Entrypoint | `main.py` | `rust/src/main.rs` |
| CLI parser | `src/procmon/cli.py` | `rust/src/cli.rs` |
| Configuration | `src/procmon/config.py` | `rust/src/config.rs` |
| Cache helpers | `src/procmon/graphs.py` | `rust/src/cache.rs` |
| Charts and buffers | `src/procmon/graphs.py` | `rust/src/graphs.rs` |
| Platform detection | `src/procmon/platform_info.py` | `rust/src/platform.rs` |
| Thermal sensors | `src/procmon/sensors.py` | `rust/src/sensors.rs` |
| GPU backend | `src/procmon/gpu.py` | `rust/src/gpu.rs` |
| Metrics sampler | `src/procmon/cli.py` | `rust/src/sampler.rs` |
| UI state | `src/procmon/cli.py` | `rust/src/ui/state.rs` |
| One-shot stdout | `src/procmon/cli.py` | `rust/src/ui/stdout.rs` |
| Interactive TUI | `src/procmon/cli.py`, `keyboard.py` | `rust/src/ui/tui.rs` |

## 2. Toolchain Setup via Homebrew

Install Rust only through Homebrew on macOS. Do not run external curl installers.

1. Run `brew install rust` to install `rustc`, `cargo`, `rustfmt`, and `clippy`.
2. Run `rustc --version` and `cargo --version` to verify the toolchain.
3. Run `cargo build --manifest-path rust/Cargo.toml --release` to build `procmon-rs`.

## 3. Architecture and Design Patterns

The Rust crate forbids `unsafe` code (`#![forbid(unsafe_code)]`) across every module. Each module implements one clear design pattern:

| Pattern | Rust Module | Purpose |
| --- | --- | --- |
| Layered Config | `config.rs` | Merge partial TOML overrides over safe defaults. |
| Proxy / Cache | `cache.rs` | Memoize slow reads using an injectable `Clock` trait. |
| Bounded Repository | `graphs.rs` | Store samples in fixed-size `VecDeque` buffers and prune stale PIDs. |
| Strategy + Factory + Null Object | `sensors.rs`, `gpu.rs` | Select Apple, NVIDIA, or null backends at runtime. |
| Dependency Inversion | `sampler.rs` | Decouple sampling from `sysinfo` via the `MetricsSource` trait. |
| Elm / TEA State Machine | `ui/state.rs` | Keep keyboard transitions pure, deterministic, and side-effect free. |
| RAII Guard | `ui/tui.rs` | Restore raw terminal mode and alternate screen on drop. |
| Renderer Separation | `ui/stdout.rs`, `ui/tui.rs` | Separate one-shot text tables from interactive `ratatui` frames. |

## 4. Module Parity Matrix

| Module | Python Source | Rust Module | Status |
| --- | --- | --- | --- |
| Configuration | `src/procmon/config.py` | `rust/src/config.rs` | Done |
| TTL Cache | `src/procmon/graphs.py` (`TTLCache`) | `rust/src/cache.rs` | Done |
| Graphs and History | `src/procmon/graphs.py` | `rust/src/graphs.rs` | Done |
| Platform Info | `src/procmon/platform_info.py` | `rust/src/platform.rs` | Done |
| Thermal Sensors | `src/procmon/sensors.py` | `rust/src/sensors.rs` | Done |
| GPU Backend | `src/procmon/gpu.py` | `rust/src/gpu.rs` | Done |
| Process Sampler | `src/procmon/cli.py` (`Sampler`) | `rust/src/sampler.rs` | Done |
| UI State | `src/procmon/cli.py` (`UI`) | `rust/src/ui/state.rs` | Done |
| Stdout Renderer | `src/procmon/cli.py` (`top`, `stat`, `doctor`) | `rust/src/ui/stdout.rs` | Done |
| Interactive TUI | `src/procmon/cli.py`, `keyboard.py` | `rust/src/ui/tui.rs` | Done |
| CLI Entrypoint | `src/procmon/cli.py`, `main.py` | `rust/src/cli.rs`, `main.rs` | Done |

## 5. Validation Strategy (70% Validation Focus)

Validation receives 70% of the engineering effort in this migration. The validation suite checks correctness, parity, code quality, and documentation compliance:

1. **Unit tests**: Test math, color interpolation, ring buffers, config merging, parsers, and UI state transitions.
2. **TUI snapshot tests**: Render `live` and `watch` frames onto `ratatui::backend::TestBackend` at wide and narrow sizes.
3. **CLI integration tests**: Execute `procmon-rs` subcommands (`doctor`, `top`, `stat`, `watch`, `live`) as real child processes.
4. **Doc tests**: Verify public API examples in `cargo test`.
5. **Static checks**: Enforce zero warnings with `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check`.
6. **Python regression**: Run `uv run pytest -v` to confirm zero regressions in the Python code.
7. **Cross-language parity**: Compare Python and Rust outputs for `doctor`, `top`, `stat`, color ramps, and startup latency.
8. **ASD-STE100 check**: Validate documentation files and Rust doc comments against Simplified Technical English rules.

## 6. ASD-STE100 Documentation Rules

All documentation and Rust doc comments follow ASD-STE100 principles:

1. Write procedural sentences with 20 words or fewer.
2. Write descriptive sentences with 25 words or fewer.
3. Use active voice and clear imperative verbs for instructions.
4. Avoid all contractions such as "do not" or "cannot".
5. Limit noun clusters to at most three consecutive nouns.
6. Use consistent terms: `sample interval`, `history buffer`, `GPU backend`, `process table`, and `thermal zone`.

## 7. Validation Results

All validation suites pass on macOS arm64 (Apple M5, Rust 1.100.1 via Homebrew):

| Check | Result | Scope |
| --- | --- | --- |
| Rust unit tests | 42 passed, 0 failed | `config`, `cache`, `graphs`, `platform`, `sensors`, `gpu`, `sampler`, `ui` |
| Rust TUI render tests | 4 passed, 0 failed | `ratatui::backend::TestBackend` wide, narrow, overlays, and `watch` |
| Rust CLI integration tests | 6 passed, 0 failed | `--help`, `doctor`, `top`, `stat`, `watch`, `live` |
| Rust doc tests | 6 passed, 0 failed | Public API examples across `cache`, `config`, `graphs`, `platform` |
| Static checks | 0 warnings, clean diff | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` |
| Python regression tests | 17 passed, 0 failed | `uv run pytest -v` (zero modifications to Python files) |
| Parity and latency | Pass (2.5x faster `doctor`) | Python `doctor` 97.5 ms median; Rust `doctor` 39.3 ms median |
| ASD-STE100 validation | 0 issues | `docs/Migration.md`, `docs/Tasks.md`, `README.md` Rust section, Rust docs |

## 8. Side-by-Side Usage

Run either implementation without conflict in the same workspace:

```bash
# Python version
uv run python -m src.procmon doctor
uv run python -m src.procmon live

# Rust version
./rust/target/release/procmon-rs doctor
./rust/target/release/procmon-rs live
```
