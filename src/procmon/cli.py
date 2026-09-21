import subprocess
import sys
import click
from rich.console import Console
from rich.table import Table
import psutil
import time
from .db import setup_database
from .collector import read_pid_file, delete_pid_file
from .gpu import detect_gpu_backend, get_gpu_devices, get_gpu_summary
from .platform_info import get_platform_info
from .history import query_history
import os
import signal
from rich.live import Live
from rich.panel import Panel
from rich.progress_bar import ProgressBar
from rich.layout import Layout
from rich.text import Text

@click.group()
def main():
    """A CLI for monitoring system processes."""
    pass

@main.command()
def live():
    """Display a live view of system processes."""
    console = Console()
    last_sort_time = 0
    process_list = []

    def generate_layout() -> Layout:
        nonlocal last_sort_time, process_list
        
        # Get terminal dimensions
        terminal_width = console.size.width
        terminal_height = console.size.height
        
        # Calculate dynamic widths
        progress_bar_width = max(20, min(50, terminal_width // 3))
        
        # Header with system overview
        mem = psutil.virtual_memory()
        cpu_percent = psutil.cpu_percent(interval=None)
        disk_io = psutil.disk_io_counters()

        mem_bar = ProgressBar(total=100, completed=mem.percent, width=progress_bar_width)
        cpu_bar = ProgressBar(total=100, completed=cpu_percent, width=progress_bar_width)

        # Dynamic grid layout
        grid = Table.grid(expand=True)
        grid.add_column(justify="left", min_width=20, ratio=1)
        grid.add_column(justify="left", min_width=progress_bar_width, ratio=2)
        
        grid.add_row(f"[bold green]CPU Usage[/]: {cpu_percent:.1f}%", cpu_bar)
        grid.add_row(
            f"[bold yellow]Memory[/]: {mem.used/1024**3:.1f}G/{mem.total/1024**3:.1f}G ({mem.percent:.1f}%)", 
            mem_bar
        )

        gpu_rows = 0
        # Unified GPU overview rows (NVIDIA via NVML, Apple Silicon via ioreg).
        try:
            for label, percent in get_gpu_summary():
                if percent is None:
                    grid.add_row(f"[bold red]{label}[/]: n/a", "")
                else:
                    bar = ProgressBar(total=100, completed=percent, width=progress_bar_width)
                    grid.add_row(f"[bold red]{label}[/]: {percent:.1f}%", bar)
                gpu_rows += 1
        except Exception:
            pass
        
        disk_rows = 0
        if disk_io:
            disk_text = f"[bold blue]Disk I/O[/]: R:{disk_io.read_bytes/1024**3:.1f}GB W:{disk_io.write_bytes/1024**3:.1f}GB"
            grid.add_row(disk_text, "")
            disk_rows = 1

        # Calculate dynamic process table dimensions
        overview_rows = 2 + gpu_rows + disk_rows  # CPU, Memory + GPUs + Disk
        overview_panel_height = overview_rows * 2  # Add padding for panel borders and title

        # Dynamic GPU panel (autodetected backend: NVIDIA / Apple Silicon / none)
        gpu_panel_item = None
        gpu_panel_height = 0

        try:
            backend = detect_gpu_backend()
            devices = get_gpu_devices() if backend != "none" else []
            if devices:
                gpu_table_width = min(terminal_width - 4, 120)  # Leave margin, max 120

                def _fmt(v, fmt="{:.0f}"):
                    return fmt.format(v) if v is not None else "N/A"

                if backend == "apple":
                    gpu_table = Table(title="GPU Details (Apple Silicon)", width=gpu_table_width, expand=True)
                    gpu_table.add_column("GPU", style="cyan", width=max(4, terminal_width // 20))
                    gpu_table.add_column("Name", style="magenta", width=max(10, terminal_width // 8))
                    gpu_table.add_column("Util%", justify="right", style="green")
                    gpu_table.add_column("Rend%", justify="right", style="yellow")
                    gpu_table.add_column("Tiler%", justify="right", style="red")
                    gpu_table.add_column("Cores", justify="right", style="blue")
                    gpu_table.add_column("Mem Used", justify="right", style="purple")
                    for dev in devices:
                        mem_used = dev.get("mem_used_bytes")
                        mem_str = f"{mem_used / 1024**3:.1f}G" if mem_used else "N/A"
                        cores = str(dev.get("cores")) if dev.get("cores") else "N/A"
                        gpu_table.add_row(
                            str(dev.get("index", 0)),
                            str(dev.get("name", "Apple GPU")),
                            _fmt(dev.get("util_gpu")),
                            _fmt(dev.get("renderer_util")),
                            _fmt(dev.get("tiler_util")),
                            cores,
                            mem_str,
                        )
                else:  # nvidia
                    gpu_table = Table(title="GPU Details (NVIDIA)", width=gpu_table_width, expand=True)
                    gpu_table.add_column("GPU", style="cyan", width=max(4, terminal_width // 20))
                    gpu_table.add_column("Name", style="magenta", width=max(10, terminal_width // 8))
                    gpu_table.add_column("GPU%", justify="right", style="green")
                    gpu_table.add_column("Mem%", justify="right", style="yellow")
                    gpu_table.add_column("Temp°C", justify="right", style="red")
                    gpu_table.add_column("Fan%", justify="right", style="blue")
                    gpu_table.add_column("Power W", justify="right", style="purple")
                    for dev in devices:
                        gpu_table.add_row(
                            str(dev.get("index", 0)),
                            str(dev.get("name", "Unknown")),
                            _fmt(dev.get("util_gpu")),
                            _fmt(dev.get("util_mem")),
                            _fmt(dev.get("temp")),
                            _fmt(dev.get("fan")),
                            _fmt(dev.get("power")),
                        )

                gpu_panel_height = len(devices) + 8  # rows + header + borders + title
                gpu_panel_item = Panel(gpu_table, border_style="red", expand=True)
        except Exception:
            gpu_panel_item = None
            gpu_panel_height = 0

        # Dynamic Process Table
        available_height = terminal_height - overview_panel_height - gpu_panel_height - 2
        max_processes = max(5, available_height - 4)  # Minimum 5 processes, adjust for table header/borders
        
        table_width = min(terminal_width - 2, 140)  # Dynamic width with reasonable maximum
        
        table = Table(title="Top Processes", width=table_width, expand=True)
        
        # Calculate dynamic column widths based on terminal size
        col_ratios = {
            'pid': max(6, terminal_width // 25),
            'name': max(15, terminal_width // 6),
            'cpu': max(8, terminal_width // 18),
            'memory': max(10, terminal_width // 15),
            'read': max(10, terminal_width // 15),
            'write': max(10, terminal_width // 15)
        }
        
        table.add_column("PID", justify="right", style="cyan", no_wrap=True, width=col_ratios['pid'])
        table.add_column("Process Name", style="magenta", width=col_ratios['name'])
        table.add_column("CPU %", justify="right", style="green", width=col_ratios['cpu'])
        table.add_column("Memory %", justify="right", style="yellow", width=col_ratios['memory'])
        # Per-process I/O doesn't exist on macOS (no Process.io_counters);
        # hide the columns there instead of showing all-zero values.
        show_proc_io = hasattr(psutil.Process, "io_counters")
        if show_proc_io:
            table.add_column("Read MB", justify="right", style="blue", width=col_ratios['read'])
            table.add_column("Write MB", justify="right", style="red", width=col_ratios['write'])

        # Update process list periodically
        # NOTE: 'io_counters' is intentionally NOT requested here: it is not
        # a valid process_iter attr on macOS (psutil raises ValueError), so
        # per-process I/O is fetched lazily below with a NotImplementedError
        # guard instead.
        current_time = time.time()
        if current_time - last_sort_time > 2:
            last_sort_time = current_time
            try:
                process_list = sorted(
                    psutil.process_iter(['pid', 'name', 'cpu_percent', 'memory_percent']),
                    key=lambda p: p.info.get('cpu_percent', 0) or 0,
                    reverse=True
                )
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                process_list = []

        # Add processes to table
        added_processes = 0
        for proc in process_list:
            if added_processes >= max_processes:
                break
                
            try:
                pid = proc.info.get('pid', 'N/A')
                name = proc.info.get('name', 'Unknown')
                cpu_pct = proc.info.get('cpu_percent', 0) or 0
                mem_pct = proc.info.get('memory_percent', 0) or 0
                
                # Truncate long process names
                # if len(name) > col_ratios['name'] - 2:
                #     name = name[:col_ratios['name'] - 5] + "..."
                
                io_counters = None
                if show_proc_io:
                    try:
                        io_counters = proc.io_counters()
                    except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess, NotImplementedError):
                        io_counters = None
                if io_counters:
                    read_mb = io_counters.read_bytes / 1024**2
                    write_mb = io_counters.write_bytes / 1024**2
                else:
                    read_mb = write_mb = 0

                row = [str(pid), name, f"{cpu_pct:.1f}", f"{mem_pct:.1f}"]
                if show_proc_io:
                    row += [f"{read_mb:.1f}", f"{write_mb:.1f}"]
                table.add_row(*row)
                added_processes += 1
                
            except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                last_sort_time = 0  # Force refresh
                continue

        # Create dynamic layout
        layout = Layout()
        
        # Calculate section ratios based on content
        sections = []
        section_sizes = []
        
        # System Overview (always present)
        sections.append(Layout(Panel(grid, title="System Overview", border_style="green"), 
                              size=overview_panel_height))
        
        # GPU Panel (if available)
        if gpu_panel_item:
            sections.append(Layout(gpu_panel_item, size=gpu_panel_height))
        
        # Process Table (remaining space)
        sections.append(Layout(Panel(table, border_style="blue")))
        
        # Split layout dynamically
        layout.split(*sections)
        return layout

    # Warm up CPU counters (first psutil reading is always 0.0, notably on macOS).
    psutil.cpu_percent(interval=None)
    # Start the live display
    with Live(generate_layout(), screen=True, transient=True, refresh_per_second=1) as live:
        try:
            while True:
                live.update(generate_layout())
                time.sleep(0.25)
        except KeyboardInterrupt:
            pass

@main.command()
def setup_db():
    """Set up the PostgreSQL database with TimescaleDB extension and continuous aggregates."""
    click.echo("Setting up database...")
    setup_database()
    click.echo("Database setup complete.")

@main.command()
def start_collector():
    """Starts the background data collection service."""
    click.echo("Starting data collector in the background...")
    try:
        # Use the current interpreter so venv/uv/Apple Silicon setups work
        # (plain "python" may not exist or may point at the wrong env).
        subprocess.Popen(
            [sys.executable, "-m", "src.procmon.collector"],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            start_new_session=True,
        )
        click.echo("Data collector started. You can close this terminal.")
    except Exception as e:
        click.echo(f"Error starting collector: {e}")

@main.command()
def stop_collector():
    """Stops the background data collection service."""
    pid = read_pid_file()
    if pid:
        try:
            if sys.platform == "win32":
                os.kill(pid, signal.CTRL_C_EVENT)
            else:
                os.kill(pid, signal.SIGTERM)
            delete_pid_file()
            click.echo(f"Collector (PID: {pid}) stopped.")
        except ProcessLookupError:
            click.echo(f"Collector (PID: {pid}) not found. Removing stale PID file.")
            delete_pid_file()
        except Exception as e:
            click.echo(f"Error stopping collector: {e}")
    else:
        click.echo("Collector is not running (PID file not found).")

@main.command()
def status_collector():
    """Checks the status of the background data collection service."""
    pid = read_pid_file()
    if pid:
        if psutil.pid_exists(pid):
            try:
                p = psutil.Process(pid)
                click.echo(f"Collector is running with PID: {pid} (Name: {p.name()}, Status: {p.status()})")
            except psutil.NoSuchProcess:
                click.echo(f"Collector (PID: {pid}) not found, but PID file exists. Removing stale PID file.")
                delete_pid_file()
        else:
            click.echo(f"Collector (PID: {pid}) not running. Removing stale PID file.")
            delete_pid_file()
    else:
        click.echo("Collector is not running.")

@main.command()
@click.option('--process-name', '-n', help='Filter by process name (case-insensitive, partial match).')
@click.option('--pid', '-p', type=int, help='Filter by process ID.')
@click.option('--start-time', '-s', help='Start time for the query (e.g., "2023-01-01", "2 hours ago").')
@click.option('--end-time', '-e', help='End time for the query (e.g., "2023-01-02", "now").')
@click.option('--aggregate', '-a', type=click.Choice(['hourly', 'daily', 'weekly', 'monthly']), help='Aggregate data by hour, day, week, or month.')
@click.option('--output-format', '-o', type=click.Choice(['table', 'json', 'csv']), default='table', help='Output format for the historical data.')
@click.option('--gpu', is_flag=True, help='Query GPU usage history.')
@click.option('--gpu-index', type=int, help='Filter GPU usage by GPU index.')
def history(process_name, pid, start_time, end_time, aggregate, output_format, gpu, gpu_index):
    """Query historical process data."""
    query_history(process_name, pid, start_time, end_time, aggregate, output_format, gpu, gpu_index)

@main.command()
def doctor():
    """Autodetect platform, GPU, database and Docker; report what will work."""
    import shutil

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
        table.add_row("GPU backend", "[yellow]none[/yellow] (live view + collector run CPU-only)")

    try:
        from .db import get_db_connection, is_sqlite

        conn = get_db_connection()
        if conn:
            if is_sqlite(conn):
                table.add_row("Database", f"[green]local SQLite[/green] ({conn.execute('PRAGMA database_list').fetchall()[0][2]})")
            else:
                table.add_row("Database", "[green]reachable[/green] (PostgreSQL/TimescaleDB)")
            conn.close()
        else:
            table.add_row("Database", "[red]unreachable[/red] (run: procmon setup-db)")
    except Exception as e:
        table.add_row("Database", f"[red]error: {e}[/red]")

    docker = shutil.which("docker")
    if docker:
        try:
            out = subprocess.run(["docker", "--version"], capture_output=True, text=True, timeout=10)
            table.add_row("Docker", f"[green]{out.stdout.strip() or 'found'}[/green]")
        except Exception:
            table.add_row("Docker", "[green]found[/green]")
    else:
        table.add_row("Docker", "[yellow]not found[/yellow] (needed for TimescaleDB history)")

    table.add_row("Python", f"{sys.version.split()[0]} ({sys.executable})")
    console.print(table)
    if backend == "apple":
        console.print("[dim]Note: Apple GPU temp/fan/power need sudo powermetrics; util% + renderer/tiler work without sudo.[/dim]")


if __name__ == "__main__":
    main()