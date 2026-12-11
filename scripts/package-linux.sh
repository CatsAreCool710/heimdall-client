#!/bin/sh
# Builds the desktop app and the terminal client for Linux and packs them:
#
#   dist/heimdall-VERSION-linux-ARCH.tar.gz   (and a .sha256)
#
# Building needs the packages scripts/install-deps.sh installs. Running
# needs their runtime parts: GTK 3, ALSA, Speech Dispatcher and OpenSSL.
set -eu
cd "$(dirname "$0")/.."

[ -f protocol/Cargo.toml ] || git submodule update --init
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name=heimdall-$version-linux-$(uname -m)
target=${CARGO_TARGET_DIR:-target}

cargo build --locked --release -p heimdall-gui -p heimdall-cli -p heimdall-tui

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
root=$stage/$name
mkdir -p "$root"
install -m 755 "$target/release/heimdall" "$target/release/heimdall-cli" "$target/release/heimdall-tui" "$root/"
install -m 644 packaging/linux/heimdall.desktop packaging/linux/README-linux.txt "$root/"
cp README.md CHANGELOG.md "$root/"

mkdir -p dist
tar -C "$stage" --owner=0 --group=0 -czf "dist/$name.tar.gz" "$name"
(cd dist && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
echo "Made dist/$name.tar.gz"
