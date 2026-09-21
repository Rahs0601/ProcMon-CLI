"""Non-blocking terminal key reader for the interactive TUI.

POSIX (macOS/Linux): cbreak mode + ``select()`` poll with timeout.
Windows: ``msvcrt.kbhit()``.

The reader is cheap: ``poll()`` never blocks longer than ``timeout`` and
does zero work otherwise, so the live loop stays light.
"""

from __future__ import annotations

import os
import sys

_MAP = {
    b"\x1b[A": "up",
    b"\x1b[B": "down",
    b"\x1b[C": "right",
    b"\x1b[D": "left",
    b"\x1b[5~": "pageup",
    b"\x1b[6~": "pagedown",
    b"\x1b[H": "home",
    b"\x1b[F": "end",
    b"\r": "enter",
    b"\n": "enter",
    b"\t": "tab",
    b"\x7f": "backspace",
    b"\x08": "backspace",
    b"\x1b": "esc",
    b"\x03": "quit",
}


class KeyReader:
    def __init__(self, stream=sys.stdin):
        self._fd = None
        self._old = None
        self._enabled = False
        self._stream = stream
        try:
            self._fd = stream.fileno()
        except (AttributeError, OSError):
            self._fd = None

    def enable(self) -> None:
        if self._enabled or self._fd is None:
            return
        if os.name == "nt":
            try:
                import msvcrt  # noqa: F401
                self._enabled = True
            except ImportError:
                self._enabled = False
            return
        try:
            import termios
            import tty
            self._old = termios.tcgetattr(self._fd)
            tty.setcbreak(self._fd, termios.TCSANOW)
            self._enabled = True
        except Exception:
            self._enabled = False

    def disable(self) -> None:
        if not self._enabled:
            return
        if os.name != "nt" and self._fd is not None:
            try:
                import termios
                termios.tcsetattr(self._fd, termios.TCSANOW, self._old)
            except Exception:
                pass
        self._enabled = False

    def __enter__(self):
        self.enable()
        return self

    def __exit__(self, *exc):
        self.disable()

    def poll(self, timeout: float = 0.0) -> str | None:
        """Return one decoded key name/char, or None if nothing pending."""
        if not self._enabled or self._fd is None:
            return None
        if os.name == "nt":
            return self._poll_nt()
        return self._poll_posix(timeout)

    def _poll_nt(self):
        try:
            import msvcrt
            if not msvcrt.kbhit():
                return None
            ch = msvcrt.getwch()
            return self._decode(ch)
        except Exception:
            return None

    def _poll_posix(self, timeout: float):
        try:
            import select
            r, _, _ = select.select([self._fd], [], [], timeout)
            if not r:
                return None
            data = os.read(self._fd, 32)
        except (OSError, ValueError):
            return None
        return self._decode(data)

    @staticmethod
    def _decode(data) -> str | None:
        s = data if isinstance(data, bytes) else data.encode("utf-8", "replace")
        if not s:
            return None
        if s in _MAP:
            return _MAP[s]
        if s.startswith(b"\x1b["):
            tail = s[2:3].decode("utf-8", "ignore")
            if tail in "ABCD":
                return {"A": "up", "B": "down", "C": "right", "D": "left"}[tail]
            return "esc"
        if s.startswith(b"\x1b"):
            return "esc"
        try:
            c = s.decode("utf-8", "replace")
        except Exception:
            return None
        if not c:
            return None
        return c[0]