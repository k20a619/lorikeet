#!/bin/sh
# Builds one package into dist/. Runs as root in a clean container of the distribution it is for:
#   docker run --rm -v "$PWD:/src" archlinux:latest /src/packaging/package.sh archlinux
#   docker run --rm -v "$PWD:/src" debian:13        /src/packaging/package.sh deb
#   docker run --rm -v "$PWD:/src" fedora:44        /src/packaging/package.sh rpm
set -eu
format=$1
NFPM=2.49.2
cd "$(dirname "$0")/.."

case $format in
archlinux)
    pacman -Syu --noconfirm --needed base-devel curl qt6-base qt6-declarative qt6-webengine >/dev/null
    file=lorikeet-x86_64.pkg.tar.zst ;;
deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -qq --no-install-recommends build-essential ca-certificates curl qt6-base-dev qt6-declarative-dev \
        qt6-pdf-dev qt6-webengine-dev >/dev/null
    file=lorikeet-amd64.deb ;;
rpm)
    dnf install -yq curl gcc gcc-c++ make qt6-qtbase-devel qt6-qtdeclarative-devel qt6-qtpdf-devel qt6-qtwebengine-devel >/dev/null
    file=lorikeet-x86_64.rpm ;;
*)
    echo "usage: $0 archlinux|deb|rpm" >&2
    exit 1 ;;
esac

work=$(mktemp -d)
export HOME="$work" CARGO_TARGET_DIR="$work/target" STAGE="$work/stage"
mkdir -p "$STAGE" "$work/ui" dist
curl -fsSL https://sh.rustup.rs | sh -s -- -yq --profile minimal
curl -fsSL "https://github.com/goreleaser/nfpm/releases/download/v$NFPM/nfpm_${NFPM}_Linux_x86_64.tar.gz" | tar xz -C "$work" nfpm

"$HOME/.cargo/bin/cargo" build --release --locked --manifest-path engine/Cargo.toml
qmake=$(command -v qmake6 || command -v qmake-qt6)
"$qmake" -o "$work/ui/Makefile" ui/lorikeet.pro
make -s -j"$(nproc)" -C "$work/ui"

install -s "$CARGO_TARGET_DIR/release/lorikeet-engine" "$work/ui/lorikeet" "$STAGE/"
for f in lorikeet.desktop lorikeet.service; do
    sed 's|@LIB@|/usr/lib/lorikeet|' "packaging/$f" > "$STAGE/$f"
done

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' engine/Cargo.toml | head -1)
GLIBC=$(getconf GNU_LIBC_VERSION | cut -d' ' -f2)
export ARCH=amd64 VERSION GLIBC
"$work/nfpm" package -f packaging/nfpm.yaml -p "$format" -t "dist/$file"
chown --reference=. dist "dist/$file"
rm -rf "$work"
