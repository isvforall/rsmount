#!/bin/sh
# Try rsmount against a FAKE UDisks2 on a private D-Bus: no real disks involved.
# Needs: dbus-daemon, python3 with dbus-python + PyGObject (python3-dbus, python3-gi).
#   tests/mock/run-mock.sh                      # launches the TUI
#   tests/mock/run-mock.sh python3 tests/mock/pty_luks.py
# The fake system has: a USB stick (sdb1), a locked LUKS volume (sdc1, passphrase
# "hunter2") on the same USB drive, an optical disc (sr0) and an internal disk (sda2).
set -e
here=$(cd "$(dirname "$0")" && pwd)
dir=$(mktemp -d)
dbus-daemon --session --address="unix:path=$dir/bus" --fork --print-pid > "$dir/pid"
export DBUS_SYSTEM_BUS_ADDRESS="unix:path=$dir/bus"
python3 "$here/mock_udisks.py" > "$dir/mock.log" 2>&1 &
mock=$!
trap 'kill $mock $(cat "$dir/pid") 2>/dev/null; rm -rf "$dir"' EXIT INT TERM
sleep 1
[ $# -eq 0 ] && set -- cargo run -q -- tui
"$@"
