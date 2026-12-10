"""Unified GPU backend with autodetection (lightweight).

Backends:
  - ``"nvidia"``: NVIDIA GPUs via NVML (``pynvml``). Linux / Windows,
    and Apple Silicon Macs never take this path (no NVIDIA driver).
  - ``"apple"``: Apple Silicon integrated GPU, queried via
    ``ioreg -c AGXAccelerator`` (no sudo needed). macOS arm64 only.
  - ``"none"``: no supported GPU found.

``pynvml`` is an optional dependency -- it is only installed on
non-macOS platforms (see ``pyproject.toml``) and every import here is
guarded, so Apple Silicon works with zero NVIDIA bits installed.

Lightweight notes: NVML init/shutdown and the ``ioreg`` subprocess are
both throttled with small TTL caches, so per-frame UI polling stays
cheap (no process spawn more often than ``_IOREG_TTL`` seconds, no
NVML re-init more often than ``_BACKEND_TTL`` seconds).

Public API:
    detect_gpu_backend() -> "nvidia" | "apple" | "none"
    has_gpu() -> bool
    get_gpu_devices() -> list[dict]
    get_gpu_summary() -> list[(label, percent|None)]

Backward-compat flags:
    HAS_NVML, HAS_APPLE_GPU
"""

from __future__ import annotations

import functools
import plistlib
import shutil
import subprocess
import time

from .platform_info import is_apple_silicon

#: Minimum seconds between NVML backend re-probes (init/shutdown is costly).
_BACKEND_TTL = 30.0
#: Minimum seconds between ioreg subprocess spawns.
_IOREG_TTL = 2.0

_backend_cache: dict = {"ts": 0.0, "value": "none"}
_ioreg_cache: dict = {"ts": 0.0, "value": None}


# ---------------------------------------------------------------------------
# NVIDIA (NVML)
# ---------------------------------------------------------------------------

def _try_nvml_count() -> int:
    """Return NVIDIA device count, or 0 when NVML is unavailable."""
    try:
        from pynvml import nvmlInit, nvmlDeviceGetCount, nvmlShutdown
    except ImportError:
        return 0
    try:
        nvmlInit()
        count = nvmlDeviceGetCount()
    except Exception:
        return 0
    finally:
        try:
            nvmlShutdown()
        except Exception:
            pass
    return int(count or 0)


def _has_nvidia() -> bool:
    return _try_nvml_count() > 0


#: Per-backend NVML device refresh floor (init/shutdown + reads are costly).
_NVML_DEVICE_TTL = 2.0
_nvml_devices_cache: dict = {"ts": 0.0, "value": []}


def _nvidia_devices() -> list[dict]:
    """Full NVIDIA device list (memoized for 2s). Returns [] on failure."""
    now = time.monotonic()
    if now - _nvml_devices_cache["ts"] < _NVML_DEVICE_TTL:
        return _nvml_devices_cache["value"]
    value = _nvidia_devices_uncached()
    _nvml_devices_cache["value"] = value
    _nvml_devices_cache["ts"] = now
    return value


def _nvidia_devices_uncached() -> list[dict]:
    try:
        from pynvml import (
            NVML_TEMPERATURE_GPU,
            NVMLError,
            nvmlDeviceGetFanSpeed,
            nvmlDeviceGetHandleByIndex,
            nvmlDeviceGetCount,
            nvmlDeviceGetName,
            nvmlDeviceGetPowerUsage,
            nvmlDeviceGetTemperature,
            nvmlDeviceGetUtilizationRates,
            nvmlInit,
            nvmlShutdown,
        )
    except ImportError:
        return []

    devices: list[dict] = []
    try:
        nvmlInit()
        for i in range(nvmlDeviceGetCount()):
            handle = nvmlDeviceGetHandleByIndex(i)
            try:
                raw_name = nvmlDeviceGetName(handle)
                name = raw_name.decode() if isinstance(raw_name, bytes) else str(raw_name)
            except Exception:
                name = "Unknown"
            try:
                util = nvmlDeviceGetUtilizationRates(handle)
                gpu_util: float | None = float(util.gpu)
                mem_util: float | None = float(util.memory)
            except Exception:
                gpu_util = mem_util = None
            try:
                temp: float | None = float(nvmlDeviceGetTemperature(handle, NVML_TEMPERATURE_GPU))
            except Exception:
                temp = None
            try:
                fan: float | None = float(nvmlDeviceGetFanSpeed(handle))
            except Exception:
                fan = None
            try:
                power: float | None = float(nvmlDeviceGetPowerUsage(handle)) / 1000.0
            except Exception:
                power = None
            devices.append({
                "index": i,
                "name": name,
                "backend": "nvidia",
                "util_gpu": gpu_util,
                "util_mem": mem_util,
                "temp": temp,
                "fan": fan,
                "power": power,
            })
    except Exception:
        return devices  # partial list is better than nothing
    finally:
        try:
            nvmlShutdown()
        except Exception:
            pass
    return devices


# ---------------------------------------------------------------------------
# Apple Silicon (ioreg, no sudo required)
# ---------------------------------------------------------------------------

def _ioreg_apple_gpu() -> dict | None:
    """Query AGXAccelerator via ioreg plist (memoized for 2s)."""
    now = time.monotonic()
    if _ioreg_cache["value"] is not None and now - _ioreg_cache["ts"] < _IOREG_TTL:
        return _ioreg_cache["value"]
    result = _ioreg_apple_gpu_uncached()
    _ioreg_cache["value"] = result
    _ioreg_cache["ts"] = now
    return result


def _ioreg_apple_gpu_uncached() -> dict | None:
    ioreg = shutil.which("ioreg")
    if ioreg is None:
        return None
    try:
        proc = subprocess.run(
            [ioreg, "-a", "-r", "-d", "1", "-w", "0", "-c", "AGXAccelerator"],
            capture_output=True,
            timeout=10,
        )
    except (subprocess.SubprocessError, OSError):
        return None
    if proc.returncode != 0 or not proc.stdout:
        return None
    try:
        entries = plistlib.loads(proc.stdout)
    except Exception:
        return None
    if not entries:
        return None
    entry = entries[0]
    stats = entry.get("PerformanceStatistics", {}) or {}
    return {
        "model": entry.get("model") or entry.get("IONameMatched") or "Apple Silicon GPU",
        "cores": entry.get("gpu-core-count"),
        "util_gpu": stats.get("Device Utilization %"),
        "renderer_util": stats.get("Renderer Utilization %"),
        "tiler_util": stats.get("Tiler Utilization %"),
        "alloc_mem": stats.get("Alloc system memory"),
        "used_mem": stats.get("In use system memory"),
    }


@functools.lru_cache(maxsize=1)
def _apple_static_info() -> dict | None:
    """Cached static Apple GPU info (model name, core count)."""
    if not is_apple_silicon():
        return None
    info = _ioreg_apple_gpu()
    if info is None:
        # ioreg missing but we are on Apple Silicon: still report a device
        # with static info from chip name so UI keeps working.
        from .platform_info import get_chip_name

        chip = get_chip_name() or "Apple Silicon"
        return {"model": f"{chip} GPU", "cores": None}
    return {"model": info["model"], "cores": info.get("cores")}


def _has_apple_gpu() -> bool:
    return _apple_static_info() is not None


def _apple_devices() -> list[dict]:
    static = _apple_static_info()
    if static is None:
        return []
    live = _ioreg_apple_gpu()  # fresh utilisation each call

    def _f(v):
        try:
            return float(v) if v is not None else None
        except (TypeError, ValueError):
            return None

    name = str(static.get("model") or "Apple Silicon GPU")
    cores = static.get("cores")
    if cores:
        display_name = f"{name} ({cores}-core)"
    else:
        display_name = name
    return [{
        "index": 0,
        "name": display_name,
        "backend": "apple",
        "util_gpu": _f((live or {}).get("util_gpu")),
        "util_mem": None,  # unified memory: no % metric; see mem_used_bytes
        "temp": None,      # not exposed without sudo powermetrics
        "fan": None,       # fanless / SMC, not per-GPU
        "power": None,     # needs sudo powermetrics; intentionally None
        "renderer_util": _f((live or {}).get("renderer_util")),
        "tiler_util": _f((live or {}).get("tiler_util")),
        "cores": cores,
        "mem_used_bytes": (live or {}).get("used_mem"),
        "mem_alloc_bytes": (live or {}).get("alloc_mem"),
    }]


# ---------------------------------------------------------------------------
# Unified autodetect API
# ---------------------------------------------------------------------------

def detect_gpu_backend() -> str:
    """Autodetect GPU backend: 'nvidia', 'apple', or 'none'.

    NVIDIA is probed first (it can exist on Linux/Windows regardless of
    CPU arch); Apple Silicon is the fallback on macOS arm64. The result
    is memoized for ``_BACKEND_TTL`` seconds so a live UI loop does not
    re-init/shutdown NVML every frame.
    """
    now = time.monotonic()
    if now - _backend_cache["ts"] < _BACKEND_TTL:
        return _backend_cache["value"]
    backend: str
    if _has_nvidia():
        backend = "nvidia"
    elif _has_apple_gpu():
        backend = "apple"
    else:
        backend = "none"
    _backend_cache["value"] = backend
    _backend_cache["ts"] = now
    return backend


def has_gpu() -> bool:
    return detect_gpu_backend() != "none"


def get_gpu_backend() -> str:
    """Alias for :func:`detect_gpu_backend`."""
    return detect_gpu_backend()


def get_gpu_devices() -> list[dict]:
    """Return GPU devices for the autodetected backend (never raises)."""
    try:
        backend = detect_gpu_backend()
    except Exception:
        return []
    try:
        if backend == "nvidia":
            return _nvidia_devices()
        if backend == "apple":
            return _apple_devices()
    except Exception:
        return []
    return []


def get_gpu_summary() -> list[tuple[str, float | None]]:
    """Compact (label, percent) pairs for the live overview panel."""
    rows: list[tuple[str, float | None]] = []
    for dev in get_gpu_devices():
        if dev.get("backend") == "apple":
            rows.append((f"Apple GPU ({dev['name']})", dev.get("util_gpu")))
        else:
            rows.append((f"GPU {dev['index']}", dev.get("util_gpu")))
    return rows


def get_gpu_temp_summary() -> list[tuple[str, float | None]]:
    """Compact (label, °C) pairs — NVIDIA only; Apple temp needs sudo."""
    rows: list[tuple[str, float | None]] = []
    for dev in get_gpu_devices():
        if dev.get("backend") == "apple":
            continue  # temp is always None without powermetrics
        label = f"GPU {dev.get('index', 0)}"
        rows.append((label, dev.get("temp")))
    return rows


def collect_gpu_rows_for_db() -> list[tuple]:
    """Rows matching the ``gpu_usage`` INSERT schema.

    (gpu_index, gpu_name, utilization_gpu, utilization_memory,
     temperature_gpu, fan_speed, power_usage). Apple metrics that do not
    exist (temp/fan/power) are stored as NULL.
    """
    rows: list[tuple] = []
    for dev in get_gpu_devices():
        # Short name for DB (strip the " (N-core)" display suffix).
        name = dev.get("name", "Unknown")
        rows.append((
            dev.get("index", 0),
            name,
            dev.get("util_gpu"),
            dev.get("util_mem"),
            dev.get("temp"),
            dev.get("fan"),
            dev.get("power"),
        ))
    return rows


# Backward-compat flags (import-time, best-effort, never raise).
try:
    HAS_NVML: bool = _has_nvidia()
except Exception:
    HAS_NVML = False

try:
    HAS_APPLE_GPU: bool = _has_apple_gpu()
except Exception:
    HAS_APPLE_GPU = False
