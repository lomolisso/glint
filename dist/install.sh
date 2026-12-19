#!/bin/sh
# Installs or updates glint from a finished `cargo build --release`. Starts nothing.
# Usage: sudo dist/install.sh [remove]
set -eu
cd "$(dirname "$0")/.."

files="/usr/bin/glint /usr/bin/glintd
/etc/systemd/system/glintd.service /etc/systemd/system/glint-sleep.service
/etc/sysusers.d/glint.conf /etc/modules-load.d/glint.conf"

case "${1:-install}" in
install) ;;
remove)
    systemctl disable --now glint-sleep.service glintd.service || true
    rm -f $files
    systemctl daemon-reload
    echo "Removed. /etc/glint, /var/lib/glint and the group glint are still there."
    exit
    ;;
*)
    echo "Usage: sudo dist/install.sh [remove]" >&2
    exit 2
    ;;
esac

for program in glint glintd; do
    if [ ! -x "target/release/$program" ]; then
        echo "target/release/$program is missing. Run: cargo build --release" >&2
        exit 1
    fi
done
newer=$(find crates devices Cargo.lock \( -path '*/tests*' -o -name '*.snap' \) -prune \
    -o -type f -newer target/release/glintd -print -quit)
if [ -n "$newer" ]; then
    echo "Note: some sources are newer than the build. Run cargo build --release to include them."
fi

install -Dm755 target/release/glint target/release/glintd -t /usr/bin
install -Dm644 dist/systemd/glintd.service dist/systemd/glint-sleep.service -t /etc/systemd/system
install -Dm644 dist/sysusers.d/glint.conf -t /etc/sysusers.d
install -Dm644 dist/modules-load.d/glint.conf -t /etc/modules-load.d
systemd-sysusers /etc/sysusers.d/glint.conf
systemctl daemon-reload
# Not started: it runs by itself when the computer sleeps, and only if the daemon runs.
systemctl enable glint-sleep.service
modprobe i2c-dev || echo "i2c-dev is not loaded. Restart the computer to use memory and graphics cards."

if systemctl is-active --quiet glintd.service; then
    echo "Updated. The old version still runs. Next: sudo systemctl restart glintd"
else
    echo "Installed. Next: sudo glint setup"
fi
