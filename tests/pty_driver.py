#!/usr/bin/env python3
"""PTY smoke tests for the shiori TUI lifecycle.

Runs the real binary inside a pseudo-terminal, drives it with keystrokes, keeps a
minimal terminal-screen model to assert on rendered text, and inspects the raw byte
stream for protocol sequences (alternate screen, bracketed paste, synchronized
updates, editor handoff, suspend/resume, resize recovery).
"""
import codecs
import fcntl
import os
import pty
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
import unicodedata

BIN = sys.argv[1]
VAULT = sys.argv[2]
TMP = tempfile.mkdtemp(prefix="shiori-pty-")
CFG = os.path.join(TMP, "config.toml")
with open(CFG, "w") as f:
    f.write("")


class Screen:
    """Very small ANSI/VT screen model, enough for ratatui + crossterm output."""

    def __init__(self, cols, rows):
        self.cols = cols
        self.rows = rows
        self.grid = [[" "] * cols for _ in range(rows)]
        self.x = 0
        self.y = 0
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        self.state = "text"  # text | esc | csi | osc | apc
        self.buf = ""
        self.osc_esc = False

    def resize(self, cols, rows):
        new = [[" "] * cols for _ in range(rows)]
        for y in range(min(rows, self.rows)):
            for x in range(min(cols, self.cols)):
                new[y][x] = self.grid[y][x]
        self.grid = new
        self.cols, self.rows = cols, rows
        self.x = min(self.x, cols - 1)
        self.y = min(self.y, rows - 1)

    def clear(self):
        self.grid = [[" "] * self.cols for _ in range(self.rows)]

    def text(self):
        return "\n".join("".join(row).rstrip() for row in self.grid)

    def feed(self, data):
        # State (text/esc/csi/osc/apc) and partial CSI params persist across calls.
        s = self.decoder.decode(data)
        i = 0
        n = len(s)
        while i < n:
            ch = s[i]
            if self.state == "text":
                if ch == "\x1b":
                    self.state = "esc"
                elif ch == "\r":
                    self.x = 0
                elif ch == "\n":
                    self.y = min(self.y + 1, self.rows - 1)
                elif ch == "\b":
                    self.x = max(self.x - 1, 0)
                elif ch >= " " and ch != "\x7f":
                    w = 2 if unicodedata.east_asian_width(ch) in ("W", "F") else 1
                    if self.x < self.cols and self.y < self.rows:
                        self.grid[self.y][self.x] = ch
                        if w == 2 and self.x + 1 < self.cols:
                            self.grid[self.y][self.x + 1] = ""
                    self.x += w
                    if self.x >= self.cols:
                        # Auto-wrap (ratatui avoids relying on it, but be forgiving).
                        self.x = 0
                        if self.y < self.rows - 1:
                            self.y += 1
            elif self.state == "esc":
                if ch == "[":
                    self.state = "csi"
                    self.buf = ""
                elif ch == "]":
                    self.state = "osc"
                    self.buf = ""
                    self.osc_esc = False
                elif ch == "_":
                    self.state = "apc"
                    self.buf = ""
                elif ch == "P":
                    self.state = "apc"
                    self.buf = ""
                elif ch in "()#":
                    # charset designator: skip next char
                    self.state = "skip1"
                else:
                    self.state = "text"
            elif self.state == "skip1":
                self.state = "text"
            elif self.state == "osc":
                if ch == "\x07":
                    self.state = "text"
                elif ch == "\x1b":
                    self.osc_esc = True
                elif self.osc_esc:
                    if ch == "\\":
                        self.state = "text"
                    self.osc_esc = False
            elif self.state == "apc":
                if ch == "\x1b":
                    self.osc_esc = True
                elif self.osc_esc:
                    if ch == "\\":
                        self.state = "text"
                    self.osc_esc = False
            elif self.state == "csi":
                if "@" <= ch <= "~":
                    self.csi(self.buf, ch)
                    self.state = "text"
                    self.buf = ""
                else:
                    if len(self.buf) < 64:
                        self.buf += ch
            i += 1

    def csi(self, params, final):
        private = params.startswith("?") or params.startswith(">") or params.startswith("<")
        raw = params.lstrip("?>!<")
        nums = []
        for p in raw.split(";"):
            try:
                nums.append(int(p) if p else 0)
            except ValueError:
                nums.append(0)

        def arg(i, default):
            return nums[i] if len(nums) > i and nums[i] != 0 else default

        if private:
            return
        if final in ("H", "f"):
            self.y = min(max(arg(0, 1) - 1, 0), self.rows - 1)
            self.x = min(max(arg(1, 1) - 1, 0), self.cols - 1)
        elif final == "A":
            self.y = max(self.y - arg(0, 1), 0)
        elif final == "B":
            self.y = min(self.y + arg(0, 1), self.rows - 1)
        elif final == "C":
            self.x = min(self.x + arg(0, 1), self.cols - 1)
        elif final == "D":
            self.x = max(self.x - arg(0, 1), 0)
        elif final == "G":
            self.x = min(max(arg(0, 1) - 1, 0), self.cols - 1)
        elif final == "d":
            self.y = min(max(arg(0, 1) - 1, 0), self.rows - 1)
        elif final == "J":
            mode = nums[0] if nums else 0
            if mode == 2:
                self.clear()
            elif mode == 0:
                for x in range(self.x, self.cols):
                    self.grid[self.y][x] = " "
                for y in range(self.y + 1, self.rows):
                    self.grid[y] = [" "] * self.cols
        elif final == "K":
            mode = nums[0] if nums else 0
            if mode == 0:
                for x in range(self.x, self.cols):
                    self.grid[self.y][x] = " "
            else:
                for x in range(0, self.x + 1):
                    self.grid[self.y][x] = " "
        elif final == "X":
            for x in range(self.x, min(self.cols, self.x + arg(0, 1))):
                self.grid[self.y][x] = " "
        # SGR (m), cursor visibility, scroll regions etc. are ignored.


class Proc:
    def __init__(self, cols, rows, env_extra=None):
        self.cols, self.rows = cols, rows
        self.screen = Screen(cols, rows)
        self.raw = b""
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        env = os.environ.copy()
        env.pop("NO_COLOR", None)
        env["TERM"] = "xterm-256color"
        env["SHIORI_NO_KEYBOARD_ENHANCEMENT"] = "1"
        if env_extra:
            env.update(env_extra)
        args = [BIN, VAULT, "--config", CFG]

        def preexec():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        self.p = subprocess.Popen(
            args, stdin=slave, stdout=slave, stderr=slave, env=env, close_fds=True, preexec_fn=preexec
        )
        os.close(slave)
        self.master = master

    def send(self, data):
        os.write(self.master, data)

    def pump(self, timeout=0.1):
        """Read available output; returns True if anything was read."""
        got = False
        end = time.time() + timeout
        while True:
            remain = max(0.0, end - time.time())
            r, _, _ = select.select([self.master], [], [], remain)
            if not r:
                break
            try:
                d = os.read(self.master, 65536)
            except OSError:
                break
            if not d:
                break
            self.raw += d
            self.screen.feed(d)
            got = True
            end = time.time() + 0.03  # coalesce quickly following chunks
        return got

    def wait_screen(self, needles, timeout=8.0, absent=False):
        if isinstance(needles, str):
            needles = [needles]
        end = time.time() + timeout
        while time.time() < end:
            self.pump(0.05)
            text = self.screen.text()
            if absent:
                if all(n not in text for n in needles):
                    return True
            elif all(n in text for n in needles):
                return True
            if self.p.poll() is not None:
                # Drain remaining output then re-check once.
                self.pump(0.1)
                text = self.screen.text()
                if absent:
                    return all(n not in text for n in needles)
                return all(n in text for n in needles)
        return False

    def wait_raw(self, predicate, timeout=6.0):
        end = time.time() + timeout
        while time.time() < end:
            if predicate(self.raw):
                return True
            self.pump(0.05)
        return predicate(self.raw)

    def wait_exit(self, timeout=6.0):
        end = time.time() + timeout
        while time.time() < end:
            self.pump(0.05)
            if self.p.poll() is not None:
                break
        if self.p.poll() is None:
            self.p.kill()
            self.p.wait()
            raise AssertionError(f"process did not exit; screen:\n{self.screen.text()}")
        # Drain trailing bytes.
        for _ in range(10):
            if not self.pump(0.05):
                break
        try:
            os.close(self.master)
        except OSError:
            pass
        return self.p.returncode

    def resize(self, cols, rows):
        fcntl.ioctl(self.master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
        self.screen.resize(cols, rows)


def check(cond, msg, proc=None):
    if not cond:
        extra = f"\n--- screen ---\n{proc.screen.text()}\n-------------" if proc else ""
        raise AssertionError(msg + extra)


def wait_ready(pr):
    check(pr.wait_screen(["Welcome", "Quick start"]), "app did not become ready", pr)


def scenario_basic():
    pr = Proc(110, 32, {"SSH_CONNECTION": "test"})
    wait_ready(pr)
    check("Welcome to shiori" in pr.screen.text(), "note body not rendered", pr)
    check("Explorer" not in pr.screen.text(), "unexpected sidebar", pr)
    pr.send(b"ll")
    # 17 cells of left margin, two movements, and one-based terminal coordinates.
    check(pr.wait_raw(lambda raw: b"\x1b[3;20H" in raw and b"\x1b[?25h" in raw),
          "terminal cursor did not move right twice", pr)
    pr.send(b"hh")
    pr.send(b"vll")
    check(pr.wait_screen(["VISUAL"]), "missing visual mode", pr)
    pr.send(b"y")
    check(pr.wait_raw(lambda raw: b"\x1b]52;c;" in raw), "missing clipboard request", pr)
    pr.send(b"q")
    code = pr.wait_exit()
    check(code == 0, f"exit code {code}")
    raw = pr.raw
    check(b"\x1b[?1049h" in raw, "alternate screen not entered")
    check(b"\x1b[?1049l" in raw, "alternate screen not left on exit")
    check(b"\x1b[?2004h" in raw, "bracketed paste not enabled")
    check(b"\x1b[?2004l" in raw, "bracketed paste not disabled on exit")
    check(b"\x1b[?2026h" in raw and b"\x1b[?2026l" in raw, "synchronized output not used")
    check(raw.rfind(b"\x1b[?2026h") < raw.rfind(b"\x1b[?2026l"), "synchronized update left open")
    # Alternate screen is left after the last frame has been drawn.
    check(raw.rfind(b"\x1b[?1049l") > raw.rfind(b"\x1b[?2026l"), "alt screen left before the final frame closed")
    print("pty basic ok")


def scenario_ctrl_c():
    pr = Proc(100, 28)
    wait_ready(pr)
    pr.send(b"\x03")
    code = pr.wait_exit()
    check(code == 0, f"ctrl+c exit {code}")
    check(b"\x1b[?1049l" in pr.raw, "alt screen not left on ctrl+c")
    print("pty ctrl+c ok")


def scenario_modals():
    pr = Proc(104, 30)
    wait_ready(pr)
    pr.send(b"?")
    check(pr.wait_screen("Quit shiori"), "'?' did not open help", pr)
    check(pr.wait_screen("Show all key bindings"), "help bindings missing", pr)
    pr.send(b"\x1b")
    check(pr.wait_screen("Quit shiori", absent=True), "Esc did not close help", pr)
    pr.send(b"/")
    check(pr.wait_screen("Find notes"), "'/' did not open finder", pr)
    pr.send(b"link")
    check(pr.wait_screen("Linking"), "finder results missing after typing", pr)
    pr.send(b"\r")
    check(pr.wait_screen("Backlinks in practice"), "Enter in finder did not open the note", pr)
    check(pr.wait_screen("Find notes", absent=True), "finder modal stayed open", pr)
    pr.send(b"?")
    check(pr.wait_screen("Quit shiori"), "help not shown after navigation", pr)
    pr.send(b"q")  # closes help, must not quit
    check(pr.wait_screen("Quit shiori", absent=True), "'q' did not close help", pr)
    time.sleep(0.25)
    check(pr.p.poll() is None, "'q' in help quit the app instead of closing the modal")
    pr.send(b"q")
    code = pr.wait_exit()
    check(code == 0, f"exit {code}")
    print("pty modals ok")


def scenario_resize():
    pr = Proc(30, 8)
    check(pr.wait_screen("Terminal too small"), "too-small state missing", pr)
    check(pr.wait_screen("need 44"), "too-small state does not name needed size", pr)
    check(pr.wait_screen("have 30"), "too-small state does not name actual size", pr)
    pr.resize(110, 30)
    check(pr.wait_screen(["Welcome", "Quick start"], timeout=6.0), "did not recover after resize", pr)
    pr.send(b"q")
    code = pr.wait_exit()
    check(code == 0, f"exit {code}")
    print("pty resize ok")


def scenario_editor():
    marker = os.path.join(TMP, "edited.txt")
    script = "sh -c 'echo EDITOR_STARTED; echo \"$1\" > " + marker + "; exit 0' _"
    pr = Proc(104, 30, env_extra={"EDITOR": script})
    wait_ready(pr)
    enters_before = pr.raw.count(b"\x1b[?1049h")
    pr.send(b"\x05")  # Ctrl+E
    check(
        pr.wait_raw(lambda r: os.path.exists(marker) and r.count(b"\x1b[?1049h") >= enters_before + 1, timeout=10.0),
        "editor did not run or terminal was not re-entered",
        pr,
    )
    check(pr.wait_screen(["Welcome", "Quick start"], timeout=6.0), "app not redrawn after editor", pr)
    content = open(marker).read().strip()
    check(content.endswith("Welcome.md"), f"editor got wrong file: {content!r}")
    raw = pr.raw
    check(b"EDITOR_STARTED" in raw, "editor output not visible on the main screen")
    i_start = raw.find(b"EDITOR_STARTED")
    i_leave = raw.rfind(b"\x1b[?1049l", 0, i_start)
    i_reenter = raw.find(b"\x1b[?1049h", i_start)
    check(i_leave != -1 and i_reenter != -1 and i_leave < i_start < i_reenter, "terminal handoff sequence wrong")
    check(b"\x1b[?2004l" in raw[:i_start], "bracketed paste not disabled during editor handoff")
    check(b"\x1b[?2004h" in raw[i_reenter:], "bracketed paste not re-enabled after editor")
    pr.send(b"q")
    code = pr.wait_exit()
    check(code == 0, f"exit {code}")
    check(b"\x1b[?1049l" in pr.raw[raw.find(b"\x1b[?1049h", i_start):], "alt screen not left after editor")
    print("pty editor ok")


def scenario_suspend():
    pr = Proc(100, 28)
    wait_ready(pr)
    leaves_before = pr.raw.count(b"\x1b[?1049l")
    pr.send(b"\x1a")  # ctrl+z
    check(
        pr.wait_raw(lambda r: r.count(b"\x1b[?1049l") > leaves_before, timeout=4.0),
        "terminal not released for suspend",
        pr,
    )
    try:
        os.kill(pr.p.pid, signal.SIGCONT)
    except ProcessLookupError:
        raise AssertionError("process died on suspend")
    check(
        pr.wait_raw(lambda r: r.count(b"\x1b[?1049h") >= 2, timeout=5.0),
        "terminal not re-entered after resume",
        pr,
    )
    check(pr.wait_screen(["Welcome", "Quick start"], timeout=5.0), "UI not redrawn after resume", pr)
    pr.send(b"q")
    code = pr.wait_exit()
    check(code == 0, f"exit {code}")
    print("pty suspend ok")


def main():
    try:
        scenario_basic()
        scenario_ctrl_c()
        scenario_modals()
        scenario_resize()
        scenario_editor()
        scenario_suspend()
    finally:
        shutil.rmtree(TMP, ignore_errors=True)


main()
