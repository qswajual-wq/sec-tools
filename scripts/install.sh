#!/bin/sh
# Install sec-tools from GitHub Releases. No Rust needed.
#   curl -fsSL https://raw.githubusercontent.com/qswajual-wq/sec-tools/main/scripts/install.sh | sh
# Options via env: BIN_DIR (default ~/.local/bin), VERSION (default latest, e.g. v0.1.0)
set -eu

REPO="qswajual-wq/sec-tools"
NAME="sec-tools"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
VERSION="${VERSION:-latest}"

os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
  Linux)  os_tag="unknown-linux-musl" ;;
  Darwin) os_tag="apple-darwin" ;;
  *) echo "unsupported OS: $os" >&2; exit 1 ;;
esac
case "$arch" in
  x86_64|amd64)  arch_tag="x86_64" ;;
  arm64|aarch64) arch_tag="aarch64" ;;
  *) echo "unsupported arch: $arch" >&2; exit 1 ;;
esac
target="${arch_tag}-${os_tag}"

if [ "$VERSION" = "latest" ]; then
  url="https://github.com/${REPO}/releases/latest/download/${NAME}-${target}.tar.gz"
else
  url="https://github.com/${REPO}/releases/download/${VERSION}/${NAME}-${target}.tar.gz"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $url"
curl -fsSL "$url" -o "$tmp/pkg.tar.gz"
tar -xzf "$tmp/pkg.tar.gz" -C "$tmp"
mkdir -p "$BIN_DIR"
install -m 755 "$tmp/$NAME" "$BIN_DIR/$NAME"
echo "Installed $BIN_DIR/$NAME"

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Add to PATH:  export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
"$BIN_DIR/$NAME" --version
echo "Run '$NAME' to open the tool picker."
