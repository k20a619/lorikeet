#!/bin/sh
# Installs a package from dist/ and starts the app off screen. Runs as root in a clean container:
#   docker run --rm -v "$PWD:/src:ro" debian:13 /src/packaging/check.sh deb
set -eu
cd "$(dirname "$0")/.."

case $1 in
archlinux) pacman -Syu --noconfirm >/dev/null && pacman -U --noconfirm dist/*.pkg.tar.zst >/dev/null ;;
deb) apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -qq --no-install-recommends ./dist/*.deb >/dev/null ;;
rpm) dnf install -yq ./dist/*.rpm >/dev/null ;;
*) echo "usage: $0 archlinux|deb|rpm" >&2; exit 1 ;;
esac

export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run QT_QPA_PLATFORM=offscreen QT_QUICK_BACKEND=software \
    QTWEBENGINE_DISABLE_SANDBOX=1 QT_FORCE_STDERR_LOGGING=1
mkdir -p "$HOME" && mkdir -pm700 "$XDG_RUNTIME_DIR"
want=$(sed -n 's/^version = "\(.*\)"/\1/p' engine/Cargo.toml | head -1)
lorikeet --version | grep -F "$want"
test -e /usr/lib/systemd/user/graphical-session.target.wants/lorikeet.service

/usr/lib/lorikeet/lorikeet-engine & engine=$!
sleep 1
code=0
timeout 15 lorikeet 2>/tmp/window.log || code=$?
kill $engine
# 124 means the window was still running when the time was up.
if [ $code -ne 124 ] || grep -E 'qrc:.*\.qml|is not installed' /tmp/window.log; then
    cat /tmp/window.log
    echo "The window did not start cleanly (exit $code)." >&2
    exit 1
fi
echo "$1: installed and started"
