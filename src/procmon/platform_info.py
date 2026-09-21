"""Platform autodetection for ProcMon-CLI.

Centralises all OS / architecture checks so the rest of the codebase
does not scatter ``sys.platform`` / ``platform.machine()`` conditionals.

Apple Silicon is defined as: macOS (Darwin) running on arm64.
Rosetta 2 translation is detected via ``sysctl sysctl.proc_translated``.
"""

from __future__ import annotations

import functools
import platform
import shutil
import subprocess


def _sysctl(key: str) -> str | None:
    try:
        out = subprocess.run(
            ["sysctl", "-n", key],
            capture_output=True,
            text=True,
            timeout=5,
        )
        if out.returncode == 0:
            val = out.stdout.strip()
            return val or None
        return None
    except (FileNotFoundError, subprocess.SubprocessError, OSError):
        return None


def get_os() -> str:
    """Return lowercase OS name, e.g. 'darwin', 'linux', 'windows'."""
    return platform.system().lower()


def get_arch() -> str:
    """Return machine arch, e.g. 'arm64', 'aarch64', 'x86_64'."""
    return platform.machine().lower()


def is_macos() -> bool:
    return platform.system() == "Darwin"


def is_apple_silicon() -> bool:
    """True on native Apple Silicon Macs (M1/M2/M3/M4/M5, arm64)."""
    return is_macos() and platform.machine().lower() in ("arm64", "aarch64")


def is_rosetta() -> bool:
    """True when this Python process runs translated under Rosetta 2."""
    if not is_macos():
        return False
    return _sysctl("sysctl.proc_translated") == "1"


def get_chip_name() -> str | None:
    """e.g. 'Apple M5'. None when unavailable / non-Mac."""
    name = _sysctl("machdep.cpu.brand_string")
    if name:
        return name
    # Fallback: parse system_profiler (slower, best-effort).
    if is_macos() and shutil.which("system_profiler"):
        try:
            out = subprocess.run(
                ["system_profiler", "SPDisplaysDataType"],
                capture_output=True,
                text=True,
                timeout=15,
            )
            for line in out.stdout.splitlines():
                line = line.strip()
                if line.startswith("Chipset Model:"):
                    return line.split(":", 1)[1].strip()
        except (subprocess.SubprocessError, OSError):
            pass
    return None


def get_model_identifier() -> str | None:
    """e.g. 'Mac17,3'. macOS only."""
    if not is_macos():
        return None
    return _sysctl("hw.model")


@functools.lru_cache(maxsize=1)
def get_platform_info() -> dict:
    """Cached dict describing the current platform. Never raises."""
    import psutil

    try:
        total_gb = round(psutil.virtual_memory().total / 1024**3, 1)
    except Exception:
        total_gb = None

    system = platform.system()
    machine = platform.machine()
    apple_silicon = is_apple_silicon()
    try:
        rosetta = is_rosetta()
    except Exception:
        rosetta = False

    if apple_silicon:
        if rosetta:
            platform_label = "macOS (Apple Silicon, Rosetta-translated x86_64 process)"
        else:
            platform_label = "macOS (Apple Silicon, native arm64)"
    elif system == "Darwin":
        platform_label = "macOS (Intel)"
    elif system == "Linux":
        platform_label = f"Linux ({machine})"
    elif system == "Windows":
        platform_label = f"Windows ({machine})"
    else:
        platform_label = f"{system} ({machine})"

    return {
        "system": system,
        "machine": machine,
        "processor": platform.processor(),
        "platform_label": platform_label,
        "is_macos": system == "Darwin",
        "is_apple_silicon": apple_silicon,
        "is_rosetta": rosetta,
        "chip": get_chip_name() if system == "Darwin" else None,
        "model": get_model_identifier(),
        "cpu_count": _sysctl("hw.ncpu") if system == "Darwin" else None,
        "mem_total_gb": total_gb,
    }
