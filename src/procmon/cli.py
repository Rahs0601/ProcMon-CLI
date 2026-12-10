import os
import sys
import time

import click
import psutil
from rich.console import Console
from rich.layout import Layout
from rich.live import Live
from rich.panel import Panel
from rich.table import Table
from rich.text import Text

from . import config as cfgmod
from .config import load as load_config
from .gpu import (detect_gpu_backend, get_gpu_devices, get_gpu_summary,
                   get_gpu_temp_summary)
from .graphs import (FLAT_ARROW, UP_ARROW, DOWN_ARROW, History, ProcessHistory,
                      SystemHistory, TTLCache, bar_single, cores_bars,
                      pct_style, temp_style)
from .sensors import get_cpu_temp
from .keyboard import KeyReader
from .platform_info import get_platform_info

SORTS = ["cpu", "mem", "pid", "name"]
SORT_LABELS = {"cpu": "CPU", "mem": "MEM", "pid": "PID", "name": "NAME"}

#: This monitor's own PID, marked in the process table for quick orientation.
SELF_PID = os.getpid()


# ---------------------------------------------------------------------------
# Interactive state
# ---------------------------------------------------------------------------

class UI:
    def __init__(self, default_sort="cpu", color=True, thresholds=None):
        self.sort = default_sort if default_sort in SORTS else "cpu"
        self.reverse = False
        self.filter_text = ""
        self.inputting = False  # in a text-input prompt (filter)
        self.input_buf = ""
        self.paused = False
        self.scroll = 0
        self.selected_pid = None
        self.detail_pid = None
        self.show_help = False
        self.quit = False
        self.color = color
        self.filtered_pids: list[int] = []
        th = thresholds or {}
        self.th_lo = float(th.get("low", 50.0))
        self.th_hi = float(th.get("high", 80.0))

    # -- key handling ------------------------------------------------------
    def handle(self, key: str) -> None:
        if self.inputting:
            self._handle_input(key)
            return
        if self.show_help:
            if key in ("h", "?", "esc"):
                self.show_help = False
            elif key in ("q", "quit"):
                self.quit = True
            return
        if self.detail_pid is not None:
            if key in ("esc", "enter", "h", "?"):
                self.detail_pid = None
            elif key in ("q", "quit"):
                self.quit = True
            return

        if key in ("q", "quit"):
            self.quit = True
        elif key == "p" or key == " ":
            if key == " " and self.selected_pid is None and not self.paused:
                self.selected_pid = (self.filtered_pids[0] if self.filtered_pids else None)
            elif key == " " and self.selected_pid is not None:
                self.selected_pid = None
            elif key == "p":
                self.paused = not self.paused
        elif key == "tab" or key == "right":
            self.sort = SORTS[(SORTS.index(self.sort) + 1) % len(SORTS)]
            self.scroll = 0
        elif key == "left":
            self.sort = SORTS[(SORTS.index(self.sort) - 1) % len(SORTS)]
            self.scroll = 0
        elif key == "r":
            self.reverse = not self.reverse
        elif key == "/":
            self.inputting = True
            self.input_buf = self.filter_text
        elif key == "up":
            self.scroll = max(0, self.scroll - 1)
        elif key == "down":
            self.scroll += 1
        elif key in ("pageup", "home"):
            self.scroll = 0
        elif key == "c":
            self.color = not self.color
        elif key in ("h", "?"):
            self.show_help = True
        elif key == "enter":
            target = self.selected_pid or (self.filtered_pids[0] if self.filtered_pids else None)
            if target is not None:
                self.detail_pid = target

    def _handle_input(self, key: str) -> None:
        if key == "enter":
            self.filter_text = self.input_buf.strip()
            self.inputting = False
            self.scroll = 0
        elif key == "esc":
            self.inputting = False
        elif key == "backspace":
            self.input_buf = self.input_buf[:-1]
        elif len(key) == 1 and key.isprintable():
            self.input_buf += key


# ---------------------------------------------------------------------------
# Sampling (decoupled from rendering; runs on the interval cadence)
# ---------------------------------------------------------------------------

class Sampler:
    def __init__(self, interval: float = 1.0):
        self.interval = interval
        self._disk_cache = TTLCache(psutil.disk_io_counters, ttl=2.0)
        self._net_cache = TTLCache(psutil.net_io_counters, ttl=2.0)
        self._boot = None
        self.state = {
            "cpu": 0.0, "cores": [], "mem_pct": 0.0, "mem_used": 0,
            "mem_total": 0, "swap_pct": 0.0, "swap_used": 0, "swap_total": 0,
            "loadavg": None, "uptime": "", "disk": None, "net": None,
            "gpu_rows": [], "gpu_temps": [], "cpu_temp": None,
            "infos": [], "nprocs": 0,
        }

    def warmup(self) -> None:
        psutil.cpu_percent(interval=None)
        for p in psutil.process_iter(['pid']):
            try:
                p.cpu_percent(interval=None)
            except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                pass

    def boot_time(self):
        if self._boot is None:
            try:
                self._boot = psutil.boot_time()
            except Exception:
                self._boot = 0.0
        return self._boot

    def tick(self) -> None:
        s = self.state
        try:
            s["cpu"] = psutil.cpu_percent(interval=None)
            s["cores"] = psutil.cpu_percent(interval=None, percpu=True)
        except Exception:
            s["cpu"] = 0.0
            s["cores"] = []

        try:
            mem = psutil.virtual_memory()
            s["mem_pct"] = mem.percent
            s["mem_used"] = mem.used
            s["mem_total"] = mem.total
        except Exception:
            pass

        try:
            sw = psutil.swap_memory()
            s["swap_pct"] = sw.percent
            s["swap_used"] = sw.used
            s["swap_total"] = sw.total
        except Exception:
            s["swap_pct"] = s["swap_total"] = 0

        try:
            s["loadavg"] = os.getloadavg()
        except (OSError, AttributeError):
            s["loadavg"] = None

        try:
            s["uptime"] = _fmt_uptime(time.time() - self.boot_time())
        except Exception:
            s["uptime"] = ""

        s["disk"] = self._disk_cache.get()
        s["net"] = self._net_cache.get()

        try:
            s["gpu_rows"] = get_gpu_summary()
        except Exception:
            s["gpu_rows"] = []

        try:
            s["cpu_temp"] = get_cpu_temp()
            s["gpu_temps"] = get_gpu_temp_summary()
        except Exception:
            s["cpu_temp"] = None
            s["gpu_temps"] = []

        infos = []
        try:
            procs = psutil.process_iter(['pid', 'name'])
        except Exception:
            procs = []
        for p in procs:
            try:
                pid = p.pid
                name = str(p.info.get('name') or '?')
                cpu = float(p.cpu_percent(interval=None) or 0.0)
                mem = float(p.memory_percent() or 0.0)
            except (psutil.NoSuchProcess, psutil.AccessDenied,
                    psutil.ZombieProcess, TypeError, ValueError):
                continue
            infos.append({"pid": pid, "name": name, "cpu": cpu, "mem": mem})
        s["infos"] = infos
        s["nprocs"] = len(infos)


def _fmt_uptime(seconds: float) -> str:
    days, rem = divmod(int(seconds), 86400)
    hours, rem = divmod(rem, 3600)
    mins, _ = divmod(rem, 60)
    if days:
        return f"{days}d {hours}h"
    if hours:
        return f"{hours}h {mins}m"
    return f"{mins}m"


# ---------------------------------------------------------------------------
# Render helpers
# ---------------------------------------------------------------------------

def _arrow_text(arrow, color=True):
    if not color:
        return Text(arrow, style="dim")
    if arrow == UP_ARROW:
        return Text(UP_ARROW, style="bold green")
    if arrow == DOWN_ARROW:
        return Text(DOWN_ARROW, style="bold red")
    return Text(FLAT_ARROW, style="dim")


def _history_line(label, hist, width, ui, low=0.0, high=None,
                  unit="%", label_w=9, style_fn=None):
    lo, hi, last = hist.stats()
    stats_w = 24
    graph_w = max(8, width - label_w - stats_w)
    t = Text()
    t.append(f"{label[:label_w]:<{label_w}}", style="bold")
    t.append(hist.bars(width=graph_w, low=low, high=high, colorize=ui.color))
    t.append("  ")
    if last is None:
        t.append("—", style="dim")
    else:
        pick = style_fn or (lambda v: pct_style(v, ui.th_lo, ui.th_hi))
        style = pick(last) if ui.color else ""
        t.append(f"{last:>5.1f}{unit}", style=f"bold {style}".strip())
        t.append(f"  lo {lo:.0f} hi {hi:.0f}", style="dim")
        t.append("  ")
        t.append_text(_arrow_text(hist.trend(), ui.color))
    return t


def _history_panel(sys_hist, focus_hist, focus_label, width, ui):
    lines = [
        _history_line("CPU", sys_hist.cpu, width, ui),
        _history_line("MEM", sys_hist.mem, width, ui),
    ]
    for i, (label, hist) in enumerate(sys_hist.gpu.items()):
        lines.append(_history_line(f"GPU{i}", hist, width, ui))
    lines.append(_history_line("TEMP", sys_hist.cpu_temp, width, ui,
                               unit="°C", label_w=9, style_fn=temp_style))
    for i, (label, hist) in enumerate(sys_hist.gpu_temp.items()):
        if any(v is not None for v in hist.values()):
            lines.append(_history_line(f"GPU{i}°", hist, width, ui,
                                       unit="°C", label_w=9,
                                       style_fn=temp_style))
    if focus_hist is not None:
        lines.append(Text(" "))
        lines.append(_history_line(focus_label[:6], focus_hist, width, ui,
                                   high=None))
    body = Text("\n").join(lines)
    return Panel(body, title="History  (ups / downs)",
                 border_style="magenta"), len(lines)


def _overview_panel(state, bar_w, ui):
    s = state
    grid = Table.grid(expand=True, padding=(0, 1))
    grid.add_column(justify="left", min_width=6, max_width=6)
    grid.add_column(justify="left", min_width=max(8, bar_w))
    rows = 0

    cpu_style = pct_style(s["cpu"], ui.th_lo, ui.th_hi) if ui.color else ""
    row_txt = Text(f"{s['cpu']:.1f}%", style=f"bold {cpu_style}")
    row_txt.append("  ")
    row_txt.append_text(bar_single(s["cpu"], width=bar_w, colorize=ui.color))
    grid.add_row("CPU", row_txt)
    rows += 1

    mem_style = pct_style(s["mem_pct"], ui.th_lo, ui.th_hi) if ui.color else ""
    mem_txt = Text(f"{s['mem_used']/1024**3:.1f}G/{s['mem_total']/1024**3:.1f}G",
                   style=f"bold {mem_style}")
    mem_txt.append("  ")
    mem_txt.append_text(bar_single(s["mem_pct"], width=bar_w, colorize=ui.color))
    grid.add_row("MEM", mem_txt)
    rows += 1

    if state["cores"]:
        grid.add_row("CORES", cores_bars(s["cores"]))
        rows += 1

    if s.get("cpu_temp") is not None:
        style = temp_style(s["cpu_temp"]) if ui.color else ""
        grid.add_row("TEMP", Text(f"{s['cpu_temp']:.1f}°C",
                                  style=f"bold {style}".strip()))
        rows += 1

    if s["swap_total"]:
        grid.add_row("SWAP", f"[dim]{s['swap_used']/1024**3:.1f}/{s['swap_total']/1024**3:.1f}G[/]")
        rows += 1

    io_parts = []
    if s["disk"]:
        io_parts.append(f"[blue]Dis R {s['disk'].read_bytes/1024**3:.1f}G W {s['disk'].write_bytes/1024**3:.1f}G[/]")
    if s["net"]:
        io_parts.append(f"[cyan]Net ↑ {s['net'].bytes_sent/1024**3:.1f}G ↓ {s['net'].bytes_recv/1024**3:.1f}G[/]")
    if io_parts:
        grid.add_row("IO", "  ".join(io_parts))
        rows += 1

    if s["loadavg"]:
        l1, l5, l15 = s["loadavg"]
        grid.add_row("LOAD", f"{l1:.1f} {l5:.1f} {l15:.1f}")
        rows += 1

    if s["uptime"]:
        grid.add_row("UP", f"[dim]{s['uptime']}[/dim]")
        rows += 1

    if ui.paused:
        grid.add_row("PAUSE", "[yellow]sampling paused[/yellow]")
        rows += 1

    return Panel(grid, title="Overview", border_style="green"), rows


def _gpu_panel(devices, backend, term_w):
    def _fmt(v, fmt="{:.0f}"):
        return fmt.format(v) if v is not None else "N/A"

    if backend == "apple":
        t = Table(expand=True, pad_edge=False)
        t.add_column("GPU", style="cyan", width=max(4, term_w // 24))
        t.add_column("Name", style="magenta", width=max(10, term_w // 9))
        t.add_column("Util%", justify="right", style="green")
        t.add_column("Render%", justify="right", style="yellow")
        t.add_column("Tiler%", justify="right", style="red")
        t.add_column("Cores", justify="right", style="blue")
        t.add_column("Mem", justify="right", style="purple")
        for d in devices:
            mu = d.get("mem_used_bytes")
            mem_str = f"{mu / 1024**3:.1f}G" if mu else "N/A"
            cores = str(d.get("cores")) if d.get("cores") else "N/A"
            t.add_row(str(d.get("index", 0)), str(d.get("name", "Apple GPU")),
                      _fmt(d.get("util_gpu")), _fmt(d.get("renderer_util")),
                      _fmt(d.get("tiler_util")), cores, mem_str)
    else:
        t = Table(expand=True, pad_edge=False)
        t.add_column("GPU", style="cyan", width=max(4, term_w // 24))
        t.add_column("Name", style="magenta", width=max(10, term_w // 9))
        t.add_column("GPU%", justify="right", style="green")
        t.add_column("Mem%", justify="right", style="yellow")
        t.add_column("Temp°C", justify="right", style="red")
        t.add_column("Fan%", justify="right", style="blue")
        t.add_column("Power W", justify="right", style="purple")
        for d in devices:
            t.add_row(str(d.get("index", 0)), str(d.get("name", "Unknown")),
                      _fmt(d.get("util_gpu")), _fmt(d.get("util_mem")),
                      _fmt(d.get("temp")), _fmt(d.get("fan")), _fmt(d.get("power")))
    return Panel(t, border_style="red")


def _detail_panel(pid):
    try:
        p = psutil.Process(pid)
        with p.oneshot():
            name = p.name()
            status = p.status()
            threads = p.num_threads()
            rss = p.memory_info().rss
            try:
                uss = p.memory_full_info().uss
            except Exception:
                uss = None
            try:
                parent = p.parent().name() if p.parent() else "—"
            except Exception:
                parent = "—"
            create = p.create_time()
            try:
                if sys.platform == "linux":
                    fds = f"fds {p.num_fds()}"
                else:
                    fds = ""
            except Exception:
                fds = ""
            children = p.children()
    except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess) as e:
        return Panel(f"[bold red]Process {pid} unavailable[/bold red]  {e}",
                     title=f"PID {pid}", border_style="red"), 3

    grid = Table.grid(expand=True, padding=(0, 2))
    grid.add_column(justify="right", min_width=10, style="bold cyan")
    grid.add_column(justify="left")
    grid.add_column(justify="right", min_width=10, style="bold cyan")
    grid.add_column(justify="left")
    grid.add_row("PID", str(pid), "Name", name)
    grid.add_row("Status", status, "Threads", str(threads))
    grid.add_row("RSS", f"{rss/1024**2:.1f}M", "USS", f"{uss/1024**2:.1f}M" if uss else "n/a")
    grid.add_row("Parent", parent, "Children", str(len(children)))
    grid.add_row("Started", time.strftime("%Y-%m-%d %H:%M:%S",
                                          time.localtime(create)),
                 "Extra", fds or "—")
    return Panel(grid, title=f"Details · {name} ({pid})",
                 border_style="cyan"), 6


def _help_panel(lines):
    n = 6
    pairs = [
        ("q", "quit"), ("Tab / ←→", "cycle sort"), ("r", "reverse sort"),
        ("/", "search filter"), ("p", "pause sampling"), (" ↑ ↓ ", "scroll"),
        ("space", "select visible row"), ("enter", "process details"),
        ("esc", "close overlay"), ("c", "toggle color"),
        ("h / ?", "this help"),
    ]
    grid = Table.grid(expand=True, padding=(0, 2))
    grid.add_column(justify="right", style="bold green", min_width=10)
    grid.add_column(justify="left")
    for k, v in pairs:
        grid.add_row(k, v)
    return Panel(grid, title="Keybindings · combine with `procmon watch <pid>`",
                 border_style="green")


# ---------------------------------------------------------------------------
# Process table
# ---------------------------------------------------------------------------

def _filtered_infos(state, ui):
    infos = state["infos"]
    if ui.filter_text:
        f = ui.filter_text.lower()
        infos = [i for i in infos if f in i["name"].lower()]
    if ui.sort == "cpu":
        infos = sorted(infos, key=lambda i: i["cpu"], reverse=not ui.reverse)
    elif ui.sort == "mem":
        infos = sorted(infos, key=lambda i: i["mem"], reverse=not ui.reverse)
    elif ui.sort == "pid":
        infos = sorted(infos, key=lambda i: i["pid"], reverse=ui.reverse)
    else:
        infos = sorted(infos, key=lambda i: i["name"].lower(), reverse=ui.reverse)
    return infos


def _proc_table(state, ui, proc_hist, term_w, max_rows, include_trend=True,
                scroll=0):
    infos = _filtered_infos(state, ui)
    ui.filtered_pids = [i["pid"] for i in infos]
    wide = term_w >= 112
    show_io = wide and hasattr(psutil.Process, "io_counters")

    tbl = Table(expand=True, pad_edge=False, show_edge=True,
                header_style="bold cyan")
    tbl.add_column("PID", justify="right", style="cyan", no_wrap=True,
                   width=max(5, term_w // 22))
    tbl.add_column("Process", style="magenta", width=max(12, term_w // 7))
    tbl.add_column("CPU%", justify="right", style="green",
                   width=max(5, term_w // 22))
    tbl.add_column("MEM%", justify="right", style="yellow",
                   width=max(6, term_w // 20))
    if include_trend:
        tbl.add_column("Trend", justify="left", no_wrap=True, width=16)
    tbl.add_column("Graph", justify="left", no_wrap=True, width=14)
    if show_io:
        tbl.add_column("R MB", justify="right", style="blue", width=8)
        tbl.add_column("W MB", justify="right", style="red", width=8)

    window = infos[scroll:scroll + max_rows]
    cpu_bar_w = 13
    cursor_pid = window[0]["pid"] if window else None
    for info in window:
        pid = info["pid"]
        is_self = pid == SELF_PID
        name_cell = Text(style="magenta")
        if is_self:
            name_cell.append("● ", style="bold cyan")
        elif pid == ui.selected_pid:
            name_cell.append("◆ ", style="bold green")
        elif pid == cursor_pid:
            name_cell.append("▸ ", style="dim")
        name_cell.append(info["name"])
        row = [
            Text(str(pid), style="bold cyan" if is_self else "cyan"),
            name_cell,
            f"{info['cpu']:.1f}",
            f"{info['mem']:.1f}",
        ]
        if include_trend:
            row.append(_render_trend(proc_hist, pid, ui))
        row.append(bar_single(info["cpu"], width=cpu_bar_w,
                              colorize=ui.color and info["cpu"] >= ui.th_lo))
        if show_io:
            r, w = _io_mb(pid)
            row += ["—" if r is None else f"{r:.1f}",
                    "—" if w is None else f"{w:.1f}"]
        tbl.add_row(*row, style="bold" if is_self else None)

    if not window:
        tbl.add_row("—", "no match", "—", "—", "…")

    title = f"Processes · {len(infos)} · sorted by {SORT_LABELS[ui.sort]}{' rev' if ui.reverse else ''}"
    if ui.filter_text:
        title += f' · filter "{ui.filter_text}"'
    return Panel(tbl, title=title, border_style="blue")


def _render_trend(proc_hist, pid, ui):
    spark = proc_hist.spark(pid, width=12, colorize=ui.color)
    arrow = proc_hist.trend(pid)
    out = Text()
    out.append_text(spark)
    out.append(" ")
    out.append_text(_arrow_text(arrow, ui.color))
    return out


def _read_io_mb(pid):
    try:
        c = psutil.Process(pid).io_counters()
        return c.read_bytes / 1024**2, c.write_bytes / 1024**2
    except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess,
            NotImplementedError):
        return None, None


_IO_CACHE = TTLCache(fn=_read_io_mb, ttl=2.0)


def _io_mb(pid):
    return _IO_CACHE.get(pid)


def _footer(ui) -> Text:
    if ui.show_help:
        return Text("  ↑↓ scroll · esc to close", style="dim")
    if ui.inputting:
        return Text(f"  filter: {ui.input_buf}█", style="bold green")
    hints = ("q quit  Tab sort  / filter  p pause  space select "
             "enter detail  h help  ● you")
    if ui.paused:
        hints += "   [PAUSED]"
    return Text("  " + hints, style="dim")


def _status_bar(info_text: str) -> Text:
    bar = Text()
    bar.append("  ProcMon", style="bold cyan")
    bar.append(f" · {info_text}", style="dim")
    return bar


def _platform_summary():
    info = get_platform_info()
    parts = [info.get("platform_label", "?")]
    if info.get("cpu_count"):
        parts.append(f"{info['cpu_count']} vCPU")
    if info.get("mem_total_gb"):
        parts.append(f"{info['mem_total_gb']}G")
    try:
        backend = detect_gpu_backend()
        if backend == "apple":
            parts.append("Apple GPU")
        elif backend == "nvidia":
            parts.append("NVIDIA GPU")
    except Exception:
        pass
    return " · ".join(str(p) for p in parts)


# ---------------------------------------------------------------------------
# live
# ---------------------------------------------------------------------------

@click.group()
def main():
    """A CLI for monitoring system processes (in-memory, no database)."""
    pass


@main.command()
@click.option('--process-name', '-n', help='Initial filter (case-insensitive, partial match).')
@click.option('--pid', '-p', type=int, help='Focus on a single PID (adds its history graph).')
@click.option('--samples', type=int, default=None, help='History buffer size.')
@click.option('--interval', type=float, default=None, help='Seconds between samples.')
@click.option('--sort', type=click.Choice(SORTS), default=None, help='Default sort key.')
def live(process_name, pid, samples, interval, sort):
    """Interactive live view with btop-style ups/downs graphs."""
    cfg = _cfg()
    interval = max(0.5, min(10.0, interval or cfg["interval"]))
    samples = max(10, min(300, samples or cfg["samples"]))

    if pid is not None and not psutil.pid_exists(pid):
        Console().print(f"[bold red]No process with PID {pid}.[/bold red]")
        return

    ui = UI(default_sort=sort or cfg["default_sort"], color=cfg["color"],
            thresholds=cfg["thresholds"])
    if process_name:
        ui.filter_text = process_name

    sampler = Sampler(interval)
    sys_hist = SystemHistory(maxlen=samples)
    proc_hist = ProcessHistory(maxlen=min(samples, 30))
    focus_hist = History(maxlen=samples) if pid else None

    console = Console()
    sampler.warmup()
    sampler.tick()
    _push_sample(sampler, sys_hist, proc_hist, focus_hist, pid)

    def make_layout() -> Layout:
        term_w = console.size.width
        term_h = console.size.height

        left_w = max(34, int(term_w * 0.40))
        right_w = max(16, term_w - left_w - 4)
        bar_w = max(10, min(26, left_w - 28))

        overview, overview_rows = _overview_panel(sampler.state, bar_w, ui)
        focus_name = f"PID {pid}" if pid is not None else None
        history, hist_lines = _history_panel(sys_hist, focus_hist, focus_name,
                                             right_w, ui)
        top_h = max(overview_rows + 3, hist_lines + 3)

        top = Layout()
        top.split_row(Layout(overview, ratio=2), Layout(history, ratio=3))

        # GPU band only when there is vertical room to spare.
        gpu_band = None
        gpu_h = 0
        if term_w >= 88:
            try:
                backend = detect_gpu_backend()
                devs = get_gpu_devices() if backend != "none" else []
                if devs:
                    gpu_band = _gpu_panel(devs, backend, term_w)
                    gpu_h = len(devs) + 7
            except Exception:
                gpu_band, gpu_h = None, 0

        # Detail overlay consumes table space when open.
        detail_panel = None
        detail_h = 0
        if ui.detail_pid is not None:
            detail_panel, detail_h = _detail_panel(ui.detail_pid)
            if detail_h < 3:
                detail_h = 3

        table_h = term_h - 3 - top_h - gpu_h - detail_h - 1
        if table_h < 5:
            if gpu_band is not None:
                gpu_band, gpu_h = None, 0
            table_h = term_h - 3 - top_h - detail_h - 1
        if table_h < 4 and detail_panel is not None:
            detail_panel = None
            table_h = term_h - 3 - top_h - gpu_h - 1

        table_panel = _proc_table(sampler.state, ui, proc_hist, term_w,
                                  max(5, table_h - 4), include_trend=True,
                                  scroll=ui.scroll)

        sections = [
            Layout(Panel(_status_bar(_platform_summary()), border_style="cyan"),
                   size=3, name="status"),
            Layout(top, size=top_h, name="top"),
        ]
        if gpu_band is not None:
            sections.append(Layout(gpu_band, size=gpu_h, name="gpu"))
        if detail_panel is not None:
            sections.append(Layout(detail_panel, size=detail_h, name="detail"))
        if ui.show_help:
            sections.append(Layout(_help_panel(0), ratio=3, name="help"))
            sections.append(Layout(_footer(ui), size=1, name="footer"))
            layout = Layout()
            layout.split_column(*sections)
            return layout
        sections.append(Layout(table_panel, name="table"))
        sections.append(Layout(_footer(ui), size=1, name="footer"))
        layout = Layout()
        layout.split_column(*sections)
        return layout

    _run_tui(make_layout, sampler, sys_hist, proc_hist, focus_hist, pid,
             ui, console)


def _push_sample(sampler, sys_hist, proc_hist, focus_hist, pid=None):
    sys_hist.push(sampler.state["cpu"], sampler.state["mem_pct"],
                  _short_gpu(sampler.state["gpu_rows"]),
                  cpu_temp=sampler.state["cpu_temp"],
                  gpu_temp_rows=sampler.state["gpu_temps"])
    samples = [(i["pid"], i["name"], i["cpu"]) for i in sampler.state["infos"]]
    proc_hist.push(samples)
    if focus_hist is not None and pid is not None:
        for i in sampler.state["infos"]:
            if i["pid"] == pid:
                focus_hist.push(i["cpu"])
                break


def _short_gpu(rows):
    out = []
    for label, percent in rows or []:
        short = label.split("(")[0].strip()[:14] or "GPU"
        out.append((short, percent))
    return out


def _cfg():
    cfg = load_config()
    if cfg.get("color") is None:
        cfg["color"] = True
    return cfg


def _run_tui(make_layout, sampler, sys_hist, proc_hist, focus_hist, pid,
             ui, console):
    last_sample = time.time()
    last_render = 0.0
    auto_quit = float(os.getenv("PROCMON_AUTOQUIT", "0") or 0)
    started = time.time()
    with Live(make_layout(), screen=True, auto_refresh=False,
              refresh_per_second=8) as live:
        reader = KeyReader()
        with reader:
            try:
                while not ui.quit:
                    now = time.time()
                    if auto_quit and now - started > auto_quit:
                        break
                    if not ui.paused and now - last_sample >= sampler.interval:
                        last_sample = now
                        sampler.tick()
                        _push_sample(sampler, sys_hist, proc_hist, focus_hist, pid)
                    key = reader.poll(timeout=0.0)
                    if key is not None:
                        ui.handle(key)
                        last_render = 0.0
                    if now - last_render >= 0.25:
                        live.update(make_layout(), refresh=True)
                        last_render = now
                    time.sleep(0.05)
            finally:
                pass


# ---------------------------------------------------------------------------
# watch
# ---------------------------------------------------------------------------

@main.command()
@click.argument('pid', type=int)
@click.option('--samples', type=int, default=None, help='History buffer size.')
@click.option('--interval', type=float, default=None, help='Seconds between samples.')
def watch(pid, samples, interval):
    """Watch one process with big ups/downs graphs (procmon watch 1234)."""
    cfg = _cfg()
    console = Console()
    interval = max(0.5, min(10.0, interval or cfg["interval"]))
    samples = max(10, min(600, samples or cfg["watch_samples"]))

    try:
        proc = psutil.Process(pid)
        name = proc.name()
    except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess,
            psutil.Error, PermissionError):
        console.print(f"[bold red]Cannot access PID {pid}.[/bold red]")
        return

    cpu_hist = History(maxlen=samples)
    mem_hist = History(maxlen=samples)
    ui = UI(default_sort="cpu", color=cfg["color"], thresholds=cfg["thresholds"])
    state = {"cpu": 0.0, "mem": 0.0, "rss": 0.0, "status": "?", "threads": 0,
             "gone": False, "error": None}
    try:
        proc.cpu_percent(interval=None)  # warm up
    except (psutil.Error, PermissionError):
        state["gone"] = True
        state["error"] = "cannot read process stats"

    def sample():
        if state["gone"]:
            return
        try:
            with proc.oneshot():
                state["cpu"] = proc.cpu_percent(interval=None)
                state["mem"] = proc.memory_percent()
                state["rss"] = proc.memory_info().rss
                state["status"] = proc.status()
                state["threads"] = proc.num_threads()
        except (psutil.Error, PermissionError) as e:
            state["gone"] = True
            state["error"] = str(e)
            return
        cpu_hist.push(state["cpu"])
        mem_hist.push(state["mem"])

    def make_layout() -> Layout:
        term_w = console.size.width
        graph_w = max(16, min(120, term_w - 40))

        if state["gone"]:
            info = Panel(Text(f"Process {pid} unavailable — {state['error']}",
                              style="bold red"),
                         title=f"PID {pid} · {name}", border_style="red")
            graphs = Panel("", border_style="magenta")
        else:
            stat_grid = Table.grid(expand=True, padding=(0, 2))
            stat_grid.add_column(justify="right", min_width=9, style="bold")
            stat_grid.add_column(justify="left")
            stat_grid.add_column(justify="right", min_width=9, style="bold")
            stat_grid.add_column(justify="left")
            stat_grid.add_row("PID", f"[cyan]{pid}[/]",
                              "Process", f"[magenta]{name}[/]")
            stat_grid.add_row("CPU", f"[{pct_style(state['cpu'], ui.th_lo, ui.th_hi)}]{state['cpu']:.1f}%[/]",
                              "Memory",
                              f"[{pct_style(state['mem'], ui.th_lo, ui.th_hi)}]{state['mem']:.1f}%[/] ({state['rss']/1024**3:.2f}G)")
            stat_grid.add_row("Status", f"[blue]{state['status']}[/]",
                              "Threads", f"[blue]{state['threads']}[/]")
            info = Panel(stat_grid, title="Process Details", border_style="cyan")

            line1 = _watch_line("CPU%", cpu_hist, graph_w, ui)
            line2 = _watch_line("MEM%", mem_hist, graph_w, ui)
            graphs = Panel(Text("\n").join([line1, line2]),
                           title=f"Ups / Downs (last {len(cpu_hist.values())} samples)",
                           border_style="magenta")

        layout = Layout()
        layout.split_column(
            Layout(Panel(_status_bar(_platform_summary()), border_style="cyan"), size=3),
            Layout(info, size=8),
            Layout(graphs),
            Layout(Text(f"  q quit  ·  p pause ({'on' if ui.paused else 'off'})",
                        style="dim"), size=1, name="footer"),
        )
        return layout

    sample()
    with Live(make_layout(), screen=True, auto_refresh=False,
              refresh_per_second=8) as live:
        reader = KeyReader()
        with reader:
            last_sample = time.time()
            last_render = 0.0
            try:
                while not ui.quit:
                    now = time.time()
                    if (not state["gone"] and not ui.paused
                            and now - last_sample >= interval):
                        last_sample = now
                        sample()
                    key = reader.poll(timeout=0.0)
                    if key is not None:
                        if key == "p":
                            ui.paused = not ui.paused
                        elif key in ("q", "quit"):
                            break
                        last_render = 0.0
                    if now - last_render >= 0.25:
                        live.update(make_layout(), refresh=True)
                        last_render = now
                    time.sleep(0.05)
            finally:
                pass


def _watch_line(label, hist, width, ui):
    lo, hi, last = hist.stats()
    stats_w = 24
    graph_w = max(8, width - stats_w)
    t = Text()
    t.append(f"{label:<6}", style="bold")
    t.append(hist.bars(width=graph_w, low=0.0, high=None, colorize=ui.color))
    t.append("  ")
    if last is None:
        t.append("—", style="dim")
    else:
        style = pct_style(last, ui.th_lo, ui.th_hi) if ui.color else ""
        t.append(f"{last:>6.1f}%", style=f"bold {style}".strip())
        t.append(f"  lo {lo:.1f} hi {hi:.1f}", style="dim")
        t.append("  ")
        t.append_text(_arrow_text(hist.trend(), ui.color))
    return t


# ---------------------------------------------------------------------------
# top (one-shot snapshot)
# ---------------------------------------------------------------------------

@main.command()
@click.option('--sort', type=click.Choice(SORTS), default=None, help='Sort key.')
@click.option('--process-name', '-n', help='Filter by process name.')
@click.option('--pid', '-p', type=int, help='Filter by PID.')
@click.option('--limit', type=int, default=15, show_default=True,
              help='Max rows to show.')
@click.option('--interval', type=float, default=1.0, show_default=True,
              help='Seconds to sample before the snapshot.')
def top(sort, process_name, pid, limit, interval):
    """One-shot snapshot of the process table (no live loop)."""
    cfg = _cfg()
    console = Console()
    sampler = Sampler(max(0.5, interval))
    sampler.warmup()
    time.sleep(max(0.5, interval))
    sampler.tick()

    ui = UI(default_sort=sort or cfg["default_sort"], color=cfg["color"],
            thresholds=cfg["thresholds"])
    if process_name:
        ui.filter_text = process_name
    if pid is not None:
        ui.filter_text = ""

    term_w = console.size.width or 100

    grid = Table.grid(expand=True, padding=(0, 1))
    grid.add_column(justify="left", min_width=6)
    grid.add_column(justify="left", min_width=30)
    grid.add_row("CPU", f"[green]{sampler.state['cpu']:.1f}%[/]")
    grid.add_row("MEM", f"[yellow]{sampler.state['mem_used']/1024**3:.1f}G/{sampler.state['mem_total']/1024**3:.1f}G[/]")
    if sampler.state["cores"]:
        grid.add_row("CORES", cores_bars(sampler.state["cores"]))
    if sampler.state["cpu_temp"] is not None:
        grid.add_row("TEMP", f"[{temp_style(sampler.state['cpu_temp'])}]"
                             f"{sampler.state['cpu_temp']:.1f}°C[/]")

    console.print(Panel(grid, title="System Snapshot", border_style="green"))
    proc_hist = ProcessHistory(maxlen=10)

    pid_filter = {pid} if pid is not None else None
    if pid_filter:
        state2 = {"infos": [i for i in sampler.state["infos"] if i["pid"] in pid_filter]}
    else:
        state2 = sampler.state
    table = _proc_table(state2, ui, proc_hist, max(term_w, 100), limit,
                        include_trend=False, scroll=0)
    console.print(table)


# ---------------------------------------------------------------------------
# stat (one-shot system summary with graphs)
# ---------------------------------------------------------------------------

@main.command()
@click.option('--interval', type=float, default=1.0, show_default=True,
              help='Seconds between samples.')
@click.option('--seconds', default=5, show_default=True,
              help='How long to sample (builds the graphs).')
@click.option('--samples', type=int, default=None, help='History buffer size.')
def stat(interval, seconds, samples):
    """Sample briefly, then print a system summary with block charts."""
    cfg = _cfg()
    console = Console()
    interval = max(0.5, min(10.0, interval))
    seconds = max(1, min(60, seconds))
    n = max(2, int(seconds / interval))
    samples_n = max(min(samples or n, 300), 10)

    sys_hist = SystemHistory(maxlen=samples_n)
    sampler = Sampler(interval)
    sampler.warmup()
    for _ in range(n):
        time.sleep(interval)
        sampler.tick()
        sys_hist.push(sampler.state["cpu"], sampler.state["mem_pct"],
                      _short_gpu(sampler.state["gpu_rows"]),
                      cpu_temp=sampler.state["cpu_temp"],
                      gpu_temp_rows=sampler.state["gpu_temps"])

    term_w = console.size.width or 100
    ui = UI(color=cfg["color"], thresholds=cfg["thresholds"])

    lines = [
        _history_line("CPU", sys_hist.cpu, term_w - 4, ui),
        _history_line("MEM", sys_hist.mem, term_w - 4, ui),
    ]
    for i, (label, hist) in enumerate(sys_hist.gpu.items()):
        lines.append(_history_line(f"GPU{i}", hist, term_w - 4, ui))
    lines.append(_history_line("TEMP", sys_hist.cpu_temp, term_w - 4, ui,
                               unit="°C", style_fn=temp_style))
    for i, (label, hist) in enumerate(sys_hist.gpu_temp.items()):
        if any(v is not None for v in hist.values()):
            lines.append(_history_line(f"GPU{i}°", hist, term_w - 4, ui,
                                       unit="°C", style_fn=temp_style))
    graphs = Panel(Text("\n").join(lines), title=f"Block charts · {n}s sample",
                   border_style="magenta")

    overview, _ = _overview_panel(sampler.state,
                                  max(10, min(26, (term_w or 100) // 3)), ui)
    console.print(graphs)
    console.print(overview)


# ---------------------------------------------------------------------------
# doctor
# ---------------------------------------------------------------------------

@main.command()
def doctor():
    """Autodetect platform, GPU and Python; report what will work."""
    console = Console()
    info = get_platform_info()
    backend = detect_gpu_backend()

    table = Table(title="ProcMon Doctor (autodetect)")
    table.add_column("Check", style="cyan")
    table.add_column("Result", style="magenta")

    table.add_row("Platform", info.get("platform_label", "Unknown"))
    table.add_row("Chip", str(info.get("chip") or "n/a"))
    table.add_row("Model", str(info.get("model") or "n/a"))
    if info.get("is_rosetta"):
        table.add_row("Rosetta", "[yellow]translated (x86_64) -- use native arm64 Python for best results[/yellow]")
    else:
        table.add_row("Rosetta", "no (native)")

    if backend == "apple":
        devs = get_gpu_devices()
        detail = devs[0]["name"] if devs else "Apple Silicon GPU"
        table.add_row("GPU backend", f"[green]apple[/green] ({detail}, via ioreg, no sudo needed)")
    elif backend == "nvidia":
        devs = get_gpu_devices()
        names = ", ".join(d["name"] for d in devs) if devs else "NVIDIA GPU"
        table.add_row("GPU backend", f"[green]nvidia[/green] ({names}, via NVML)")
    else:
        table.add_row("GPU backend", "[yellow]none[/yellow] (live view runs CPU-only)")

    table.add_row("Storage", "[green]in-memory[/green] (no database; graphs reset on exit)")
    table.add_row("Config", str(cfgmod.config_path()))
    table.add_row("Python", f"{sys.version.split()[0]} ({sys.executable})")
    console.print(table)
    if backend == "apple":
        console.print("[dim]Note: Apple GPU temp/fan/power need sudo powermetrics; util% + renderer/tiler work without sudo.[/dim]")


if __name__ == "__main__":
    main()