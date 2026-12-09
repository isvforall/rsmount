import os, pexpect, sys
c = pexpect.spawn("./target/debug/rsmount", ["menu"], encoding="utf-8", timeout=15, dimensions=(40,100),
                  env=dict(os.environ, NO_COLOR="1"))  # no ANSI colours: the expect() patterns match plain text
c.expect("Command: ")
# wrong passphrase first
c.sendline("2m"); c.expect("Passphrase for /dev/sdc1: "); c.sendline("wrong")
c.expect("ERROR: (.*)\r?\n"); print("WRONG PASS ->", c.match.group(1).strip())
c.expect("Command: ")
c.sendline("2m"); c.expect("Passphrase for /dev/sdc1: "); c.sendline("hunter2")
c.expect("==> (.*)\r?\n"); print("RIGHT PASS ->", c.match.group(1).strip())
c.expect("Command: ")
# unlocked container should now show as one merged entry with the cleartext label
c.sendline("r"); c.expect("SECRET.*\r?\n"); print("LISTING   ->", c.match.group(0).strip())
c.expect("Command: ")
c.sendline("2u"); c.expect("==> (.*)\r?\n"); print("UNMOUNT   ->", c.match.group(1).strip())
c.expect("Command: "); c.sendline("q"); c.expect(pexpect.EOF)
