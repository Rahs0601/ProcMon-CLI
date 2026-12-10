"""In-memory history buffers + charts (no database).

The live view keeps rolling windows of samples in RAM and renders them as
btop-style block bar charts (``bar_series``), mini bars (``bar_single``),
colored sparklines and per-core bars. Zero disk I/O, zero services, zero
growth over time (all buffers are bounded).
"""

from __future__ import annotations

from collections import defaultdict, deque

from rich.text import Text

#: Vertical one-eighth bars: 0..8 height in a single cell.
BARS = " ▏▎▍▌▋▊▉█"

#: Block characters for sparklines (empty to full).
SPARK_CHARS = " ▁▂▃▄▅▆▇█"

UP_ARROW = "▲"
DOWN_ARROW = "▼"
FLAT_ARROW = "►"


class TTLCache:
    """Minimal time-based memoizer for expensive reads (I/O, subprocesses).

    Keeps a live UI loop light: a value is recomputed at most once per
    ``ttl`` seconds regardless of how often ``get()`` is called.
    """

    def __init__(self, fn, ttl: float = 2.0):
        self.fn = fn
        self.ttl = ttl
        self._value = None
        self._ts = 0.0

    def get(self, *args, **kwargs):
        import time as _time
        now = _time.monotonic()
        if now - self._ts >= self.ttl:
            try:
                self._value = self.fn(*args, **kwargs)
            except Exception:
                self._value = None
            self._ts = now
        return self._value

    def invalidate(self) -> None:
        self._ts = 0.0


# ---------------------------------------------------------------------------
# Colors
# ---------------------------------------------------------------------------

def pct_style(value, lo: float = 50.0, hi: float = 80.0) -> str:
    """Rich style name for a 0-100 load value: green / yellow / red."""
    if value is None:
        return "dim"
    if value < lo:
        return "green"
    if value < hi:
        return "yellow"
    return "red"


def temp_style(celsius, lo: float = 55.0, hi: float = 80.0) -> str:
    """Rich style for a temperature in °C: cool green → warm yellow → hot red."""
    if celsius is None:
        return "dim"
    if celsius < lo:
        return "green"
    if celsius < hi:
        return "yellow"
    return "red"


#: Smooth load ramp stops: (ratio, rgb). More stops == richer depth.
_RAMP = [
    (0.00, (40, 190, 90)),    # green
    (0.25, (150, 214, 64)),   # lime
    (0.50, (250, 208, 40)),   # yellow
    (0.75, (250, 150, 44)),   # orange
    (1.00, (250, 55, 46)),    # red
]


def _lerp_color(ratio: float) -> tuple[int, int, int]:
    """Green -> lime -> yellow -> orange -> red smooth gradient for [0, 1]."""
    ratio = min(1.0, max(0.0, ratio))
    for (t0, c0), (t1, c1) in zip(_RAMP, _RAMP[1:]):
        if ratio <= t1:
            u = (ratio - t0) / (t1 - t0)
            return tuple(int(c0[i] + (c1[i] - c0[i]) * u) for i in range(3))
    return _RAMP[-1][1]


def gradient_style(ratio: float) -> str:
    """Rich style string like ``rgb(200,120,40)`` for ``ratio`` in [0,1]."""
    rr, gg, bb = _lerp_color(ratio)
    return f"rgb({rr},{gg},{bb})"


# ---------------------------------------------------------------------------
# Chart renderers
# ---------------------------------------------------------------------------

def _scale(vals, low, high):
    """Return (lo, hi) actual scale for bucketing."""
    nums = [v for v in vals if v is not None]
    lo = low
    hi = high
    if lo is None and nums:
        lo = min(nums)
    if hi is None and nums:
        hi = max(nums)
    if lo is None:
        lo = 0.0
    if hi is None:
        hi = 1.0
    if hi <= lo:
        hi = lo + 1.0
    return lo, hi


def _downsample(vals, width: int):
    """Average-shrink ``vals`` (None-aware) to at most ``width`` buckets."""
    if len(vals) <= width or width <= 0:
        return list(vals)
    step = len(vals) / width
    out = []
    for i in range(width):
        seg = vals[int(i * step):int((i + 1) * step)]
        nums = [v for v in seg if v is not None]
        out.append(sum(nums) / len(nums) if nums else None)
    return out


def bar_series(values, width: int = 40, low: float | None = 0.0,
               high: float | None = 100.0, colorize: bool = True) -> Text:
    """btop-style block bar chart for a time series (ups and downs).

    Each sample becomes a vertical bar column, graded by its height for
    internal depth: short columns green, tall columns red.
    ``low``/``high`` pin the scale; None means derive from data.
    """
    vals = _downsample(list(values), width)
    if not vals:
        return Text("…")
    lo, hi = _scale(vals, low, high)
    span = hi - lo
    t = Text()
    for v in vals:
        if v is None:
            t.append(" ")
            continue
        ratio = min(1.0, max(0.0, (v - lo) / span))
        idx = int(round(ratio * (len(BARS) - 1)))
        if colorize:
            height = idx / (len(BARS) - 1)
            style = gradient_style(height)
        else:
            style = ""
        t.append(BARS[idx], style=style)
    return t


def bar_single(value, width: int = 12, lo: float = 0.0,
               hi: float = 100.0, colorize: bool = True) -> Text:
    """One horizontal bar made of filled/empty blocks for a single value.

    The fill grades green -> red block by block (internal depth), so higher
    values push the bar further along the ramp.
    """
    if value is None:
        return Text("░" * width, style="dim")
    ratio = min(1.0, max(0.0, (value - lo) / (hi - lo)))
    filled = int(round(ratio * width))
    if not colorize:
        return Text("█" * filled + "░" * (width - filled))
    t = Text()
    for i in range(width):
        if i < filled:
            pos = i / max(1, width - 1)
            t.append("█", style=gradient_style(pos))
        else:
            t.append("░", style="dim")
    return t


def cores_bars(per_core) -> Text:
    """One line of per-core vertical bars, each colored by its load."""
    t = Text()
    for i, c in enumerate(per_core or []):
        level = int(round((min(100.0, max(0.0, c))) / 100.0 * (len(BARS) - 1)))
        t.append(BARS[level], style=gradient_style(c / 100.0))
        t.append(" ")
    return t


def sparkline(values, width: int = 40, low: float | None = None,
              high: float | None = None) -> str:
    """Plain-text sparkline (kept for compact/basic use and tests)."""
    vals = list(values)
    if width is not None and width > 0:
        vals = vals[-width:]
    if not vals:
        return "…"
    nums = [v for v in vals if v is not None]
    if not nums:
        return " " * len(vals)
    lo = min(nums) if low is None else low
    hi = max(nums) if high is None else high
    if hi <= lo:
        hi = lo + 1.0
    span = hi - lo
    out: list[str] = []
    for v in vals:
        if v is None:
            out.append(" ")
            continue
        ratio = min(1.0, max(0.0, (v - lo) / span))
        idx = int(round(ratio * (len(SPARK_CHARS) - 1)))
        out.append(SPARK_CHARS[idx])
    return "".join(out)


def sparkline_text(values, width: int = 20, low: float | None = 0.0,
                   high: float | None = 100.0, colorize: bool = True) -> Text:
    """Colored sparkline: each dot is radially luma-matched to its value."""
    vals = list(values)[-width:] if width and width > 0 else list(values)
    if not vals:
        return Text("…")
    lo, hi = _scale(vals, low, high)
    span = hi - lo
    t = Text()
    for v in vals:
        if v is None:
            t.append(" ")
            continue
        ratio = min(1.0, max(0.0, (v - lo) / span))
        idx = int(round(ratio * (len(SPARK_CHARS) - 1)))
        if colorize:
            height = idx / (len(SPARK_CHARS) - 1)
            style = gradient_style(height)
        else:
            style = ""
        t.append(SPARK_CHARS[idx], style=style)
    return t


def trend_arrow(values, warmup: int = 3) -> str:
    """▲ rising, ▼ falling, ► flat -- compares last sample to recent mean."""
    nums = [v for v in values if v is not None]
    if len(nums) < warmup + 1:
        return FLAT_ARROW
    recent = nums[-warmup:]
    if len(nums) >= warmup + 3:
        baseline = sum(nums[-warmup - 3:-warmup]) / 3
    else:
        baseline = sum(nums[:-warmup]) / max(1, len(nums) - warmup)
    avg_recent = sum(recent) / len(recent)
    delta = avg_recent - baseline
    scale = max(abs(baseline), abs(avg_recent), 1.0)
    if delta > 0.02 * scale:
        return UP_ARROW
    if delta < -0.02 * scale:
        return DOWN_ARROW
    if nums[-1] > nums[-2]:
        return UP_ARROW
    if nums[-1] < nums[-2]:
        return DOWN_ARROW
    return FLAT_ARROW


def min_max_last(values) -> tuple[float | None, float | None, float | None]:
    nums = [v for v in values if v is not None]
    if not nums:
        return None, None, None
    return min(nums), max(nums), nums[-1]


# ---------------------------------------------------------------------------
# Rolling buffers
# ---------------------------------------------------------------------------

class History:
    """Fixed-size rolling buffer of float samples."""

    def __init__(self, maxlen: int = 60):
        self.samples: deque = deque(maxlen=maxlen)

    def push(self, value: float | None) -> None:
        self.samples.append(value)

    def values(self) -> list:
        return list(self.samples)

    def graph(self, width: int = 40, low: float | None = None,
              high: float | None = None) -> str:
        return sparkline(self.samples, width=width, low=low, high=high)

    def bars(self, width: int = 40, low: float | None = 0.0,
             high: float | None = 100.0, colorize: bool = True) -> Text:
        return bar_series(self.samples, width=width, low=low, high=high,
                          colorize=colorize)

    def trend(self) -> str:
        return trend_arrow(self.samples)

    def stats(self) -> tuple[float | None, float | None, float | None]:
        return min_max_last(self.samples)


class SystemHistory:
    """Rolling CPU / memory / GPU / temperature histories for the live view."""

    def __init__(self, maxlen: int = 60):
        self.cpu = History(maxlen)
        self.mem = History(maxlen)
        self.gpu: dict[str, History] = defaultdict(lambda: History(maxlen))
        self.cpu_temp = History(maxlen)
        self.gpu_temp: dict[str, History] = defaultdict(lambda: History(maxlen))

    def push(self, cpu: float | None, mem: float | None,
             gpu_rows: list[tuple[str, float | None]] | None = None,
             cpu_temp: float | None = None,
             gpu_temp_rows: list[tuple[str, float | None]] | None = None) -> None:
        self.cpu.push(cpu)
        self.mem.push(mem)
        self.cpu_temp.push(cpu_temp)
        seen: set[str] = set()
        for label, percent in gpu_rows or []:
            self.gpu[label].push(percent)
            seen.add(label)
        for label, hist in self.gpu.items():
            if label not in seen:
                hist.push(None)
        seen_t: set[str] = set()
        for label, celsius in gpu_temp_rows or []:
            self.gpu_temp[label].push(celsius)
            seen_t.add(label)
        for label, hist in self.gpu_temp.items():
            if label not in seen_t:
                hist.push(None)

    def has_temp_data(self) -> bool:
        """True when any CPU/GPU temperature sample has ever been collected."""
        if any(v is not None for v in self.cpu_temp.values()):
            return True
        return any(
            any(v is not None for v in hist.values())
            for hist in self.gpu_temp.values()
        )


class ProcessHistory:
    """Per-process CPU% rolling buffers, keyed by PID (pruned to bound RAM)."""

    def __init__(self, maxlen: int = 60, ttl: int = 30):
        self.maxlen = maxlen
        self.ttl = ttl
        self._cpu: dict[int, deque] = {}
        self._names: dict[int, str] = {}
        self._age: dict[int, int] = {}

    def push(self, samples: list[tuple[int, str, float]]) -> None:
        """``samples``: list of (pid, name, cpu_percent)."""
        seen: set[int] = set()
        for pid, name, cpu in samples:
            buf = self._cpu.get(pid)
            if buf is None:
                buf = self._cpu[pid] = deque(maxlen=self.maxlen)
            buf.append(cpu)
            self._names[pid] = name
            self._age[pid] = 0
            seen.add(pid)
        for pid in list(self._cpu.keys()):
            if pid not in seen:
                self._cpu[pid].append(None)
                self._age[pid] = self._age.get(pid, 0) + 1
        self.prune()

    def prune(self) -> None:
        for pid in [p for p, age in self._age.items() if age > self.ttl]:
            self._cpu.pop(pid, None)
            self._names.pop(pid, None)
            self._age.pop(pid, None)

    def graph(self, pid: int, width: int = 20,
              low: float = 0.0, high: float | None = None) -> str:
        buf = self._cpu.get(pid)
        if not buf:
            return "…"
        return sparkline(buf, width=width, low=low, high=high)

    def spark(self, pid: int, width: int = 20,
              low: float | None = 0.0, high: float | None = 100.0,
              colorize: bool = True) -> Text:
        buf = self._cpu.get(pid)
        if not buf:
            return Text("…", style="dim")
        return sparkline_text(list(buf), width=width, low=low, high=high,
                              colorize=colorize)

    def trend(self, pid: int) -> str:
        buf = self._cpu.get(pid)
        if not buf:
            return FLAT_ARROW
        return trend_arrow(buf)