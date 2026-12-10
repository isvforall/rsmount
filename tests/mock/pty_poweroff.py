"""TUI: eject one volume of a USB drive while another volume on it is unlocked and mounted."""
from tui_driver import Tui

t = Tui()
t.wait("sdb1")

t.key("\r")                                  # mount sdb1
text = t.wait("/dev/sdb1 mounted at")
print("mount sdb1  ->", [l for l in text.splitlines() if "mounted at" in l][0].strip())

t.key("j"); t.key("m")                       # unlock + mount sdc1 (same drive)
t.wait("Passphrase for /dev/sdc1")
t.type("hunter2"); t.key("\r")
text = t.wait("/dev/sdc1 mounted at")
print("unlock sdc1 ->", [l for l in text.splitlines() if "mounted at" in l][0].strip())

# Ejecting sdb1 must first unmount/lock everything on the shared drive.
t.key("k"); t.key("e")
text = t.wait("/dev/sdb1 ejected / powered off")
print("eject sdb1  ->", [l for l in text.splitlines() if "ejected" in l][0].strip())

t.quit()
