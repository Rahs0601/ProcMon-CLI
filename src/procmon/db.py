"""Database layer with automatic local fallback (no Docker required).

Backends:
  - PostgreSQL / TimescaleDB (default, ``DATABASE_URL=postgresql://...``).
  - Local SQLite (stdlib only, zero services to run).

Backend selection:
  1. ``DATABASE_URL`` starting with ``sqlite:`` forces SQLite.
     Accepted forms: ``sqlite:///./data/x.db``, ``sqlite:////abs/path.db``,
     ``sqlite:///:memory:`` (tests).
  2. Otherwise PostgreSQL is tried first. If it is unreachable (e.g. no
     Docker container running) the connection automatically falls back to
     a local SQLite file -- unless ``PROCMON_NO_SQLITE_FALLBACK=1`` is set.
  3. ``PROCMON_SQLITE_PATH`` overrides the fallback file location.

The rest of the codebase writes portable SQL (``%s`` placeholders,
``NOW()``, ``ILIKE``) and calls :func:`adapt_query` before executing, so
the same code runs on both backends.
"""

from __future__ import annotations

import os
import re
import sqlite3
from pathlib import Path

import psycopg2
from psycopg2 import Error as PgError
from dotenv import load_dotenv

load_dotenv()

DATABASE_URL = os.getenv("DATABASE_URL", "postgresql://procmon:password@localhost:5432/procmon")

POSTGRES = "postgres"
SQLITE = "sqlite"

#: Exceptions worth catching around query execution on either backend.
DB_ERRORS = (PgError, sqlite3.Error)

_PROJECT_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_SQLITE_PATH = _PROJECT_ROOT / "data" / "procmon-local.db"


def _sqlite_path_from_url(url: str) -> str:
    rest = url[len("sqlite:"):]
    while rest.startswith("/"):
        rest = rest[1:]
    if rest in ("", ":memory:"):
        return ":memory:"
    # Relative paths resolve against the project root (stable whatever
    # the current working directory is when the collector runs).
    p = Path(rest)
    if not p.is_absolute():
        p = _PROJECT_ROOT / p
    return str(p)


def _connect_sqlite(path: str) -> sqlite3.Connection:
    if path != ":memory:":
        Path(path).parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(path)
    return conn


def is_sqlite(conn) -> bool:
    """True when ``conn`` is a SQLite connection."""
    return isinstance(conn, sqlite3.Connection)


def backend_of(conn) -> str:
    return SQLITE if is_sqlite(conn) else POSTGRES


def adapt_query(query: str, conn_or_backend) -> str:
    """Translate portable SQL to the backend's dialect.

    Portable SQL uses psycopg2 conventions (``%s`` placeholders, ``NOW()``,
    ``ILIKE``). For SQLite these become ``?``, ``datetime('now')`` and
    ``LIKE`` (case-insensitive for ASCII, matching ILIKE behaviour here).
    Postgres queries are returned unchanged.
    """
    backend = conn_or_backend if isinstance(conn_or_backend, str) else backend_of(conn_or_backend)
    if backend != SQLITE:
        return query
    query = query.replace("ILIKE", "LIKE")
    query = re.sub(r"(?i)\bNOW\(\)", "datetime('now')", query)
    query = query.replace("%s", "?")
    return query


def get_db_connection():
    """Connect to Postgres, falling back to local SQLite when unreachable.

    Returns None only when both backends fail (e.g. unwritable data dir).
    """
    url = DATABASE_URL
    if url.startswith("sqlite:"):
        try:
            return _connect_sqlite(_sqlite_path_from_url(url))
        except sqlite3.Error as e:
            print(f"Error connecting to local SQLite database: {e}")
            return None

    try:
        return psycopg2.connect(url)
    except PgError as e:
        print(f"Postgres unreachable ({str(e).splitlines()[0]}).")
        if os.getenv("PROCMON_NO_SQLITE_FALLBACK") == "1":
            return None
        fallback = os.getenv("PROCMON_SQLITE_PATH") or str(DEFAULT_SQLITE_PATH)
        try:
            conn = _connect_sqlite(fallback)
            print(f"Using local SQLite fallback: {fallback}")
            return conn
        except sqlite3.Error as e2:
            print(f"Error connecting to local SQLite database: {e2}")
            return None


def setup_database(conn=None):
    _conn = conn if conn else get_db_connection()
    if _conn:
        own_connection = conn is None
        try:
            if is_sqlite(_conn):
                _setup_sqlite(_conn)
            else:
                _setup_postgres(_conn)
        finally:
            if own_connection and _conn:  # Only close if opened by this function
                _conn.close()


def _setup_sqlite(conn: sqlite3.Connection) -> None:
    cur = conn.cursor()
    try:
        cur.execute("""
            CREATE TABLE IF NOT EXISTS processes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                time TEXT DEFAULT (datetime('now')),
                pid INTEGER,
                name VARCHAR(255),
                cpu_percent REAL,
                memory_percent REAL
            );
        """)
        cur.execute("""
            CREATE TABLE IF NOT EXISTS gpu_usage (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                time TEXT DEFAULT (datetime('now')),
                gpu_index INTEGER,
                gpu_name VARCHAR(255),
                utilization_gpu REAL,
                utilization_memory REAL,
                temperature_gpu REAL,
                fan_speed REAL,
                power_usage REAL
            );
        """)
        cur.execute("CREATE INDEX IF NOT EXISTS idx_processes_time ON processes(time);")
        cur.execute("CREATE INDEX IF NOT EXISTS idx_gpu_usage_time ON gpu_usage(time);")
        conn.commit()
    except sqlite3.Error as e:
        print(f"Error setting up local database: {e}")


def _setup_postgres(conn) -> None:
    try:
        cur = conn.cursor()
        cur.execute("""
            CREATE TABLE IF NOT EXISTS processes (
                id SERIAL PRIMARY KEY,
                time TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
                pid INTEGER,
                name VARCHAR(255),
                cpu_percent REAL,
                memory_percent REAL
            );
        """)
        cur.execute("""
            CREATE TABLE IF NOT EXISTS gpu_usage (
                id SERIAL PRIMARY KEY,
                time TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP,
                gpu_index INTEGER,
                gpu_name VARCHAR(255),
                utilization_gpu REAL,
                utilization_memory REAL,
                temperature_gpu REAL,
                fan_speed REAL,
                power_usage REAL
            );
        """)
        conn.commit()
        # TimescaleDB extras (best-effort): plain PostgreSQL keeps
        # working when the extension / hypertable calls fail, which is
        # what makes `setup-db` succeed on Apple Silicon even if the
        # container is still starting or Timescale is unavailable.
        try:
            cur.execute("CREATE EXTENSION IF NOT EXISTS timescaledb;")
            conn.commit()
        except PgError:
            conn.rollback()
        for table in ("processes", "gpu_usage"):
            try:
                cur.execute(
                    "SELECT create_hypertable(%s, 'time', if_not_exists => TRUE);",
                    (table,),
                )
                conn.commit()
            except PgError:
                conn.rollback()
    except PgError as e:
        print(f"Error setting up database: {e}")
