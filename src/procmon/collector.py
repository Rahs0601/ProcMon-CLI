
import psutil
import time
from .db import get_db_connection, adapt_query, DB_ERRORS
from .gpu import collect_gpu_rows_for_db, has_gpu, HAS_NVML
import os
import tempfile

# HAS_NVML is re-exported from .gpu for backward compatibility.

INSERT_PROCESSES = (
    "INSERT INTO processes (time, pid, name, cpu_percent, memory_percent) "
    "VALUES (NOW(), %s, %s, %s, %s)"
)
INSERT_GPU = (
    "INSERT INTO gpu_usage (time, gpu_index, gpu_name, utilization_gpu, "
    "utilization_memory, temperature_gpu, fan_speed, power_usage) "
    "VALUES (NOW(), %s, %s, %s, %s, %s, %s, %s)"
)

PID_FILE = os.path.join(tempfile.gettempdir(), "procmon_collector.pid")

MAX_RETRIES = 5
RETRY_DELAY = 5 # seconds

def write_pid_file():
    pid = os.getpid()
    with open(PID_FILE, "w") as f:
        f.write(str(pid))

def read_pid_file():
    if os.path.exists(PID_FILE):
        with open(PID_FILE, "r") as f:
            try:
                return int(f.read().strip())
            except ValueError:
                return None
    return None

def delete_pid_file():
    if os.path.exists(PID_FILE):
        os.remove(PID_FILE)

def retry_get_db_connection():
    for i in range(MAX_RETRIES):
        conn = get_db_connection()
        if conn:
            return conn
        print(f"Attempt {i+1}/{MAX_RETRIES}: Could not connect to database. Retrying in {RETRY_DELAY} seconds...")
        time.sleep(RETRY_DELAY)
    print("Failed to connect to database after multiple retries. Exiting collector.")
    return None

def collect_data():
    """Collects process data and inserts it into the database."""
    write_pid_file()
    conn = retry_get_db_connection()
    if not conn:
        delete_pid_file()
        return

    try:
        cur = conn.cursor()
        # Warm up cpu_percent counters (first call always returns 0.0,
        # notably on macOS). The first loop iteration then yields real data.
        psutil.cpu_percent(interval=None)
        for proc in psutil.process_iter(['pid', 'name']):
            try:
                proc.cpu_percent(interval=None)
            except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                pass
        while True:
            processes_data = []
            for proc in psutil.process_iter(['pid', 'name', 'cpu_percent', 'memory_percent']):
                try:
                    pid = proc.info['pid']
                    name = proc.info['name']
                    cpu_percent = proc.info['cpu_percent'] or 0.0
                    memory_percent = proc.info['memory_percent'] or 0.0
                    processes_data.append((pid, name, cpu_percent, memory_percent))
                except (psutil.NoSuchProcess, psutil.AccessDenied, psutil.ZombieProcess):
                    pass
            
            if processes_data:
                try:
                    cur.executemany(adapt_query(INSERT_PROCESSES, conn), processes_data)
                    conn.commit()
                except DB_ERRORS as e:
                    print(f"Database error during insertion: {e}")
                    conn.rollback()
                    # Attempt to reconnect if there's a database error during insertion
                    conn.close()
                    conn = retry_get_db_connection()
                    if not conn:
                        break # Exit if reconnection fails
                    cur = conn.cursor() # Get new cursor from new connection

            if has_gpu():
                gpu_data = collect_gpu_data()
                if gpu_data:
                    try:
                        cur.executemany(adapt_query(INSERT_GPU, conn), gpu_data)
                        conn.commit()
                    except DB_ERRORS as e:
                        print(f"Database error during GPU data insertion: {e}")
                        conn.rollback()
                        conn.close()
                        conn = retry_get_db_connection()
                        if not conn:
                            break
                        cur = conn.cursor()

            time.sleep(5) # Collect data every 5 seconds

    except KeyboardInterrupt:
        print("Data collection stopped.")
    except Exception as e:
        print(f"An unexpected error occurred during data collection: {e}")
    finally:
        if conn:
            conn.close()
        delete_pid_file()

def collect_gpu_data():
    """Collect GPU rows via the autodetected backend (NVIDIA / Apple / none).

    Returns a list of tuples matching the ``gpu_usage`` INSERT schema.
    Never raises -- returns [] when no GPU is available.
    """
    try:
        return collect_gpu_rows_for_db()
    except Exception as error:
        print(f"GPU collection error: {error}")
        return []

if __name__ == "__main__":
    collect_data()
