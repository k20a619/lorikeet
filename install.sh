#!/bin/sh
# Builds Lorikeet and installs it for the current user only. No root needed.
# "./install.sh --uninstall" removes it again and keeps the mail in ~/.local/share/lorikeet.
set -eu
cd "$(dirname "$0")"
PATH="$HOME/.cargo/bin:$PATH"
LIB="$HOME/.local/lib/lorikeet"
SHARE="${XDG_DATA_HOME:-$HOME/.local/share}"
UNITS="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

if [ "${1:-}" = --uninstall ]; then
    systemctl --user disable --now lorikeet.service || true
    rm -rf "$LIB"
    rm -f "$HOME/.local/bin/lorikeet" "$UNITS/lorikeet.service" "$SHARE/applications/lorikeet.desktop" \
        "$SHARE/icons/hicolor/scalable/apps/lorikeet.svg"
    systemctl --user daemon-reload
    echo "Removed Lorikeet. Your mail is still in $SHARE/lorikeet."
    exit
fi

(cd engine && CARGO_TARGET_DIR=target/real cargo build --release --locked) & engine=$!
mkdir -p ui/build
(cd ui && qmake6 -o build/Makefile lorikeet.pro && make -s -j"$(nproc)" -C build)
wait $engine

mkdir -p "$LIB" "$SHARE/applications" "$SHARE/icons/hicolor/scalable/apps" "$UNITS" "$HOME/.local/bin"
# install replaces files instead of writing into a running program.
install -m755 engine/target/real/release/lorikeet-engine ui/build/lorikeet "$LIB/"
install -m644 packaging/lorikeet.svg "$SHARE/icons/hicolor/scalable/apps/"
# An icon list left by another installer hides new icons, and a running desktop remembers a missing one.
if [ -f "$SHARE/icons/hicolor/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q -f -t "$SHARE/icons/hicolor" || true
fi
sed "s|@LIB@|$LIB|" packaging/lorikeet.desktop > "$SHARE/applications/lorikeet.desktop"
sed "s|@LIB@|$LIB|" packaging/lorikeet.service > "$UNITS/lorikeet.service"
ln -sf "$LIB/lorikeet" "$HOME/.local/bin/lorikeet"
if command -v dbus-send >/dev/null; then
    dbus-send --session --type=signal /KIconLoader org.kde.KIconLoader.iconChanged int32:0 || true
fi
systemctl --user daemon-reload
systemctl --user enable lorikeet.service
systemctl --user restart lorikeet.service
echo "Installed $("$LIB/lorikeet" --version)"
