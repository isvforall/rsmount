"""TUI: LUKS unlock with a wrong then the right passphrase, then unmount (which locks)."""
from tui_driver import Tui

t = Tui()
text = t.wait("[locked]")
assert "SECRET" not in text, "volume should start locked"

t.key("j")                                   # select sdc1 (the LUKS volume)
t.key("m")
t.wait("Passphrase for /dev/sdc1")
t.type("wrong"); t.key("\r")
text = t.wait("error:")
print("WRONG PASS ->", [l for l in text.splitlines() if "error:" in l][0].strip())
assert "SECRET" not in text, "a wrong passphrase must not unlock anything"

t.key("m")
t.wait("Passphrase for /dev/sdc1")
t.type("hunter2"); t.key("\r")
text = t.wait("/dev/sdc1 mounted at")
print("RIGHT PASS ->", [l for l in text.splitlines() if "mounted at" in l][0].strip())
assert "SECRET" in text and "[locked]" not in text, "unlocked volume should show its cleartext label"

t.key("u")
text = t.wait("/dev/sdc1 unmounted")
print("UNMOUNT    ->", [l for l in text.splitlines() if "unmounted" in l][0].strip())
assert "[locked]" in text and "SECRET" not in text, "unmounting must lock the volume again"

t.quit()
