# rsmount

Terminal UI for removable media in Rust, on the UDisks2 D-Bus API (zbus 6).
Mount, unmount, unlock/lock LUKS, eject/power off, with custom
commands and post-mount/unmount hooks defined in TOML and run directly, with no
shell involved.

    rsmount            # full-screen ratatui interface (same as `rsmount tui`)

## Screenshots

The full-screen TUI, with a USB stick mounted and a LUKS volume unlocked:

![rsmount TUI](docs/screenshots/tui.svg)

Device info popup (`i`):

![rsmount TUI info popup](docs/screenshots/tui-info.svg)

These are rendered from the real binary running against the fake UDisks2
service in `tests/mock/`, so the devices shown are mock devices. To regenerate
them after a UI change:

    pip install pexpect pyte
    cargo build
    tests/mock/run-mock.sh python3 tests/mock/render_screenshots.py

## Build / run

    cargo build --release
    mkdir -p ~/.config/rsmount && cp config.example.toml ~/.config/rsmount/config.toml
    ./target/release/rsmount

Edition 2024, rust-version 1.100 (see rust-toolchain.toml).

## TUI keys

    j/k, arrows   move            Enter   mount / unmount selection
    m / u         mount / unmount e       eject / power off
    i             info            o       open (file manager, else $SHELL in the mountpoint)
    1-9           custom commands a       unmount all removable/optical media
    r             refresh         ?       help        q / Esc   quit

The list also refreshes itself every 2 s.

## Behaviour notes

- Devices are grouped Removable / Optical / Internal. An unlocked LUKS
  container and its cleartext device appear as one entry. `m` on a locked one
  asks for the passphrase; `u` unmounts and locks it again.
- "Unmount all" never touches internal disks.
- Eject/power-off first unmounts everything on the drive and locks LUKS
  containers, then powers off (or ejects if the drive cannot power off).
- Mount, unmount, unlock, eject and the device refresh run on worker threads, so
  a slow disk or a polkit prompt never freezes the UI: the status line shows a
  spinner and you can still move around, open `i` / `?`, or press `r`. One
  operation runs at a time; other action keys are ignored until it is done. `q`
  during an operation waits for it to finish (Ctrl-C quits immediately).
- External commands (custom commands, file manager, shell) suspend the TUI,
  run on the real terminal, and the UI is restored afterwards. Custom commands
  wait for Enter so their output can be read. post_mount / post_unmount hooks
  run in the background with output discarded; their failure is reported in the
  status line but never undoes the operation.

## Config

See config.example.toml. Commands are argv arrays run directly; `{dev}` and
`{mountpoint}` are substituted per element. Need pipes or `&&`? Point `command`
at your own script. Custom commands are bound to the keys 1-9 in the order
they are listed; entries with `show = false` are skipped.

## Unit tests

    cargo test

No D-Bus, disks or tools needed. They cover config parsing (including that
`config.example.toml` stays valid), `{dev}`/`{mountpoint}` expansion, hooks, the
file manager and custom-command keys, "unmount all" never touching internal
disks, and device listing: UDisks2 object trees built by hand are turned into
Removable / Optical / Internal groups, with LUKS containers and their cleartext
devices merged into one entry.

## Testing without real disks

`tests/mock/` has a fake UDisks2 service and a launcher that puts it on a private
D-Bus (needs dbus-daemon, python3-dbus, python3-gi):

    tests/mock/run-mock.sh                                   # TUI against the fake system

The scripted pty tests need `pip install pexpect pyte` (or the distro packages)
and a built `target/debug/rsmount`:

    tests/mock/run-mock.sh python3 tests/mock/pty_luks.py       # wrong/right passphrase, lock on unmount
    tests/mock/run-mock.sh python3 tests/mock/pty_poweroff.py   # eject unmounts and locks the whole drive
    tests/mock/run-mock.sh python3 tests/mock/pty_tui.py        # tour of the UI, prints each screen
    MOCK_DELAY=3 tests/mock/run-mock.sh python3 tests/mock/pty_busy.py   # slow mount/unmount: UI keeps responding

The fake system: USB stick sdb1, locked LUKS volume sdc1 (passphrase `hunter2`)
on the same USB drive, optical disc sr0, internal disk sda2.

## Status

Compiled and linted (cargo check, fmt, clippy clean) with zbus 6.6 and the
toolchain pinned in rust-toolchain.toml, and exercised end to end against the
mock above: device listing and
grouping, mount/unmount, hooks, custom commands, LUKS unlock/lock with right and
wrong passphrases, error reporting, eject/power-off ordering, TUI rendering and
suspend/resume (checked in tmux).

NOT tested against a real UDisks2 daemon, real hardware, or polkit. The mock
implements only what rsmount calls, so real-world quirks (authorization prompts,
unusual devices, optical drives needing Eject, device names UDisks maps
differently) are unverified. Try it on a spare USB stick first.

Not implemented: live D-Bus signal subscription (the TUI polls every 2 s instead).
