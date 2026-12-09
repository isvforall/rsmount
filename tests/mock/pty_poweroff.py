import os, pexpect
c = pexpect.spawn("./target/debug/rsmount", ["menu"], encoding="utf-8", timeout=15, dimensions=(40,100),
                  env=dict(os.environ, NO_COLOR="1"))  # no ANSI colours: the expect() patterns match plain text
c.expect("Command: ")
c.sendline("1m"); c.expect("==> (.*)\r?\n"); print("mount sdb1   ->", c.match.group(1).strip()); c.expect("Command: ")
c.sendline("2m"); c.expect("Passphrase for /dev/sdc1: "); c.sendline("hunter2")
c.expect("==> (.*)\r?\n"); print("unlock sdc1  ->", c.match.group(1).strip()); c.expect("Command: ")
# eject sdb1: both volumes share the USB drive -> everything must be unmounted/locked first
c.sendline("1e"); c.expect("==> (.*)\r?\n"); print("eject sdb1   ->", c.match.group(1).strip()); c.expect("Command: ")
c.sendline("q"); c.expect(pexpect.EOF)
