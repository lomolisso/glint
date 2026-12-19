#!/bin/sh
# Installs glint from a finished `cargo build --release`. Starts nothing.
# Usage: sudo dist/install.sh [remove]
set -eu
cd "$(dirname "$0")/.."

files="/usr/bin/glint /usr/bin/glintd
/etc/systemd/system/glintd.service /etc/systemd/system/glint-sleep.service
/etc/sysusers.d/glint.conf /etc/modules-load.d/glint.conf"

if [ "${1:-}" = remove ]; then
    systemctl disable --now glint-sleep.service glintd.service || true
    rm -f $files
    systemctl daemon-reload
    echo "Removed. /etc/glint and /var/lib/glint are still there."
    exit
fi

install -Dm755 target/release/glint target/release/glintd -t /usr/bin
install -Dm644 dist/systemd/glintd.service dist/systemd/glint-sleep.service -t /etc/systemd/system
install -Dm644 dist/sysusers.d/glint.conf -t /etc/sysusers.d
install -Dm644 dist/modules-load.d/glint.conf -t /etc/modules-load.d
systemd-sysusers /etc/sysusers.d/glint.conf
modprobe i2c-dev
systemctl daemon-reload
# Not started: it runs by itself when the computer sleeps, and only if the daemon runs.
systemctl enable glint-sleep.service
echo "Installed. Next: sudo glint setup"
