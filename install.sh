#!/usr/bin/env sh
# phonecut installer: downloads the latest release binary for this platform.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/bigwalkdoe/phonecut/main/install.sh | sh
#
# Environment:
#   PHONECUT_VERSION      install a specific tag (e.g. v0.5.0) instead of latest
#   PHONECUT_INSTALL_DIR  install location (default: ~/.local/bin)
set -eu

REPO="bigwalkdoe/phonecut"
INSTALL_DIR="${PHONECUT_INSTALL_DIR:-$HOME/.local/bin}"

need() {
    command -v "$1" >/dev/null 2>&1 || {
        echo "error: $1 is required" >&2
        exit 1
    }
}
need uname
need curl
need tar

os=$(uname -s)
arch=$(uname -m)

case "$os" in
    Linux) os_part="unknown-linux-gnu" ;;
    Darwin) os_part="apple-darwin" ;;
    *)
        echo "error: unsupported OS: $os (releases cover Linux and macOS)" >&2
        exit 1
        ;;
esac

case "$arch" in
    x86_64 | amd64) arch_part="x86_64" ;;
    aarch64 | arm64) arch_part="aarch64" ;;
    *)
        echo "error: unsupported architecture: $arch" >&2
        exit 1
        ;;
esac

target="${arch_part}-${os_part}"

version="${PHONECUT_VERSION:-}"
if [ -z "$version" ]; then
    version=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" |
        grep -o '"tag_name": *"[^"]*"' | head -n 1 | cut -d'"' -f4)
fi
if [ -z "$version" ]; then
    echo "error: could not determine the latest release version" >&2
    exit 1
fi

asset="phonecut-${version}-${target}.tar.gz"
base="https://github.com/$REPO/releases/download/$version"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

echo "Downloading $asset ..."
curl -fL "$base/$asset" -o "$tmp/$asset"
curl -fL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"

echo "Verifying checksum ..."
(
    cd "$tmp"
    grep "$asset\$" SHA256SUMS > expected.sha256
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -c expected.sha256
    else
        shasum -a 256 -c expected.sha256
    fi
)

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$INSTALL_DIR"
if command -v install >/dev/null 2>&1; then
    install -m 755 "$tmp/phonecut" "$INSTALL_DIR/phonecut"
else
    cp "$tmp/phonecut" "$INSTALL_DIR/phonecut"
    chmod 755 "$INSTALL_DIR/phonecut"
fi

echo "Installed phonecut $version to $INSTALL_DIR/phonecut"
case ":$PATH:" in
    *":$INSTALL_DIR:"*) ;;
    *) echo "note: add $INSTALL_DIR to your PATH to run 'phonecut' directly" ;;
esac
