"""TUI stays responsive while a slow UDisks2 call runs.

Run with MOCK_DELAY=3 (see run-mock.sh), which makes the fake Mount/Unmount
take 3 seconds:  MOCK_DELAY=3 tests/mock/run-mock.sh python3 tests/mock/pty_busy.py
"""
import os
import time

import pexpect
from tui_driver import Tui

delay = float(os.environ.get("MOCK_DELAY", "0"))
assert delay >= 2, "run this test with MOCK_DELAY=3"

t = Tui()
t.wait("sdb1")

# 1. A slow mount shows a spinner and does not freeze the UI.
t0 = time.time()
t.key("m")
t.wait("mounting sdb1")
t.key("?")
text = t.wait("Help (any key)", timeout=delay)
took = time.time() - t0
assert took < delay - 0.5, f"UI was blocked for {took:.1f}s of a {delay}s operation"
print(f"UI answered after {took:.1f}s of a {delay:.0f}s mount")
t.key(" ")  # close help
text = t.wait("mounting sdb1")  # still running: the spinner is back

# 2. Navigation works meanwhile; a second operation is ignored, not queued.
t.key("j")
t.key("e")  # eject while busy: must be ignored
text = t.wait("/dev/sdb1 mounted at", timeout=delay + 5)
print("MOUNT      ->", [l for l in text.splitlines() if "mounted at" in l][0].strip())
assert "ejected" not in text, "an action pressed while busy must be ignored"
assert "mounting" not in text, "spinner must be gone once the operation is done"
# The list changed together with the status line, with no stale frame between.
sdb1 = [l for l in text.splitlines() if "sdb1" in l and "STICK" in l][0]
assert "●" in sdb1 and "/run/media/test/sdb1" in sdb1, f"list not refreshed with the status: {sdb1!r}"

# 3. q during an operation waits for it instead of abandoning it halfway.
t.key("k")  # back to sdb1
t.key("u")
t.wait("unmounting sdb1")
t.key("q")
text = t.wait("quitting when done")
t.child.expect(pexpect.EOF, timeout=delay + 5)
t.child.close()
assert t.child.exitstatus == 0, f"exit status {t.child.exitstatus}"
print("q while busy -> waited for the unmount, then exited cleanly")
