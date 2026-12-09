import pexpect, pyte, time
ROWS, COLS = 20, 100
scr = pyte.Screen(COLS, ROWS); stream = pyte.Stream(scr)
c = pexpect.spawn("./target/debug/rsmount", ["tui"], encoding="utf-8", timeout=10, dimensions=(ROWS, COLS))
def pump(t=0.6):
    end = time.time()+t
    while time.time() < end:
        try: stream.feed(c.read_nonblocking(65536, timeout=0.1))
        except pexpect.TIMEOUT: pass
        except pexpect.EOF: break
def show(title):
    pump()
    print(f"\n##### {title}")
    for l in scr.display:
        if l.strip(): print(l.rstrip())
def key(k, t=0.6): c.send(k); pump(t)

show("initial render")
key("j"); key("k")                       # move down and back
key("\r"); show("after Enter on sdb1 (mount) -> status + bullet")
key("i"); show("info popup")
key("x"); pump()                          # any key closes popup
key("j"); key("m"); show("m on locked LUKS -> passphrase popup")
for ch in "hunter2": c.send(ch)
pump(); show("passphrase typed (must be masked)")
key("\r", 1.0); show("after unlock+mount")
key("g"); key("1", 0.8)                   # custom command -> suspends the TUI
pump(1.0); show("custom command ran (TUI suspended, waiting for Enter)")
key("\r", 1.2); show("TUI restored after custom command")
key("?"); show("help popup"); key("x")
key("q", 1.0)
c.expect(pexpect.EOF, timeout=5); print("\nTUI exited cleanly, exit status:", c.wait() if c.isalive() else c.exitstatus)
