"""User configuration via ~/.config/procmon/config.toml (stdlib tomllib).

No new dependencies. CLI flags override config; config overrides defaults.
"""

from __future__ import annotations

import os
import tomllib
from pathlib import Path

DEFAULTS: dict = {
    "interval": 1.0,
    "samples": 60,
    "watch_samples": 120,
    "default_sort": "cpu",      # cpu | mem | pid | name
    "color": True,
    "thresholds": {"low": 50.0, "high": 80.0},
}

_CONFIG_DIR_NAME = "procmon"
_CONFIG_FILE_NAME = "config.toml"


def config_path() -> Path:
    over = os.getenv("PROCMON_CONFIG")
    if over:
        return Path(over)
    root = os.getenv("XDG_CONFIG_HOME") or os.path.join(
        os.path.expanduser("~"), ".config")
    return Path(root) / _CONFIG_DIR_NAME / _CONFIG_FILE_NAME


def _merge(base: dict, over: dict) -> dict:
    out = dict(base)
    for key, value in over.items():
        if isinstance(value, dict) and isinstance(out.get(key), dict):
            out[key] = _merge(out[key], value)
        else:
            out[key] = value
    return out


def load(path: Path | None = None) -> dict:
    """Load config from disk (tomllib) merged over defaults."""
    cfg = dict(DEFAULTS)
    p = path or config_path()
    if not p.is_file():
        return cfg
    try:
        with p.open("rb") as fh:
            data = tomllib.load(fh)
        return _merge(cfg, data)
    except (OSError, tomllib.TOMLDecodeError, ValueError):
        return cfg


def load_from_text(text: str) -> dict:
    """Load config from raw TOML text (tests)."""
    data = tomllib.loads(text)
    return _merge(dict(DEFAULTS), data)