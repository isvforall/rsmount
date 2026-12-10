"""Minimal harness for driving rsmount's TUI in a pty (used by the mock tests).

Spawns ./target/debug/rsmount, feeds its output to a pyte terminal emulator and
lets tests wait for text to appear on the emulated screen.
Needs: pexpect, pyte. Run from the repo root, inside tests/mock/run-mock.sh.
"""
import os
import time

import pexpect
import pyte


class Tui:
    def __init__(self, rows=24, cols=100):
        self.screen = pyte.Screen(cols, rows)
        self.stream = pyte.Stream(self.screen)
        env = dict(os.environ, TERM="xterm-256color")
        self.child = pexpect.spawn(
            "./target/debug/rsmount", ["tui"], encoding="utf-8", timeout=10,
            dimensions=(rows, cols), env=env,
        )

    def pump(self, seconds=0.1):
        end = time.time() + seconds
        while time.time() < end:
            try:
                self.stream.feed(self.child.read_nonblocking(65536, timeout=0.05))
            except pexpect.TIMEOUT:
                pass
            except pexpect.EOF:
                break

    def text(self):
        return "\n".join(line.rstrip() for line in self.screen.display)

    def wait(self, needle, timeout=8):
        """Block until `needle` is on screen; return the screen text at that moment."""
        end = time.time() + timeout
        while True:
            self.pump()
            text = self.text()
            if needle in text:
                return text
            if time.time() > end:
                raise AssertionError(f"timed out waiting for {needle!r}; screen was:\n{text}")

    def key(self, k):
        self.child.send(k)

    def type(self, s):
        for ch in s:
            self.child.send(ch)

    def quit(self):
        self.child.send("q")
        self.child.expect(pexpect.EOF)
