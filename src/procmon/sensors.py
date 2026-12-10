"""CPU / platform temperature sensors (graceful degradation).

Linux reads the kernel thermal zones via ``psutil.sensors_temperatures``.
macOS / Windows have no stdlib sensor API, so readings stay ``None`` and
the UI simply shows “—” (NVIDIA GPU temps still come from ``gpu.py``).

All reads are TTL-cached so the live UI loop never hammers sysfs.
"""

from __future__ import annotations

import time

import psutil

#: Seconds between thermal-zone re-reads.
_CPU_TTL = 3.0
_cpu_cache: dict = {"ts": 0.0, "value": None}

#: Substrings that mark a thermal zone as CPU-ish (scored, best wins).
_CPU_HINTS = (
    ("package", 4),
    ("pkg_temp", 4),
    ("x86_pkg", 4),
    ("cpu-thermal", 3),
    ("cpu_thermal", 3),
    ("k10temp", 3),
    ("coretemp", 3),
    ("soc_dram", 1),
    ("tctl", 3),
    ("tdie", 3),
    ("cpu", 2),
)


def _score_zone(name: str) -> int:
    lname = name.lower()
    best = 0
    for hint, score in _CPU_HINTS:
        if hint in lname:
            best = max(best, score)
    return best


def _linux_cpu_temp() -> float | None:
    if not hasattr(psutil, "sensors_temperatures"):
        return None
    try:
        zones = psutil.sensors_temperatures()
    except Exception:
        return None
    if not zones:
        return None

    best_score = 0
    best_vals: list[float] = []
    all_vals: list[float] = []
    for name, entries in zones.items():
        score = _score_zone(name)
        for e in entries or []:
            current = getattr(e, "current", None)
            if current is None or current <= 0 or current > 150:
                continue  # bogus / disabled sensor
            all_vals.append(float(current))
            if score > best_score:
                best_score = score
                best_vals = [float(current)]
            elif score == best_score and score > 0:
                best_vals.append(float(current))

    if best_score > 0 and best_vals:
        return max(best_vals)          # hottest CPU package/core
    if all_vals:
        return max(all_vals)           # fallback: hottest zone at all
    return None


def get_cpu_temp() -> float | None:
    """Hottest CPU package/core °C, or None when unavailable (cached 3s)."""
    now = time.monotonic()
    if now - _cpu_cache["ts"] < _CPU_TTL:
        return _cpu_cache["value"]
    value = None
    try:
        value = _linux_cpu_temp()
    except Exception:
        value = None
    _cpu_cache["value"] = value
    _cpu_cache["ts"] = now
    return value


def invalidate() -> None:
    """Drop the TTL cache (tests / after permission changes)."""
    _cpu_cache["ts"] = 0.0
    _cpu_cache["value"] = None
