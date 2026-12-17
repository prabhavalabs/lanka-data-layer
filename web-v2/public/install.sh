#!/bin/sh
# Installs the `lanka` command-line tool of the Lanka Data Layer.
#
#   curl -fsSL https://lanka-data-layer.prabhavalabs.com/install.sh | sh
#
# Downloads the newest `cli-v*` release from GitHub for this OS and CPU,
# verifies its SHA-256 against the release's SHA256SUMS, and installs the
# binary to ~/.local/bin (or $LANKA_INSTALL_DIR).
#
# Environment:
#   LANKA_INSTALL_DIR   where to put `lanka` (default: $HOME/.local/bin)
#   LANKA_VERSION       a version to install instead of the newest (e.g. 0.1.0)
#
# Builds: macOS arm64 and x86_64; Linux x86_64 and arm64 (glibc 2.35+).

set -eu

REPO="prabhavalabs/lanka-data-layer"
INSTALL_DIR="${LANKA_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

fetch() { # fetch URL [OUTPUT]
  if have curl; then
    if [ $# -eq 2 ]; then curl -fsSL --retry 3 -o "$2" "$1"; else curl -fsSL --retry 3 "$1"; fi
  elif have wget; then
    if [ $# -eq 2 ]; then wget -q -O "$2" "$1"; else wget -q -O - "$1"; fi
  else
    die "needs curl or wget"
  fi
}

sha256() {
  if have sha256sum; then sha256sum "$1" | awk '{print $1}'
  elif have shasum; then shasum -a 256 "$1" | awk '{print $1}'
  elif have openssl; then openssl dgst -sha256 "$1" | awk '{print $NF}'
  else die "needs sha256sum, shasum or openssl to verify the download"
  fi
}

os="$(uname -s)"
arch="$(uname -m)"
case "$arch" in
  x86_64 | amd64) arch=x86_64 ;;
  arm64 | aarch64) arch=aarch64 ;;
  *) die "no build for CPU $arch (builds: x86_64, arm64)" ;;
esac
case "$os" in
  Darwin) target="$arch-apple-darwin" ;;
  Linux)
    if ldd --version 2>&1 | grep -qi musl; then
      die "this system uses musl libc; the Linux builds need glibc 2.35+ (build from source: cargo build --release -p lanka-cli in engine/)"
    fi
    target="$arch-unknown-linux-gnu"
    ;;
  *) die "no build for $os (builds: macOS, Linux)" ;;
esac

if [ -n "${LANKA_VERSION:-}" ]; then
  tag="cli-v${LANKA_VERSION#cli-v}"
else
  # Releases are listed newest first; take the first CLI tag.
  tag="$(fetch "https://api.github.com/repos/$REPO/releases?per_page=100" \
    | grep -o '"tag_name": *"cli-v[^"]*"' | head -n 1 | sed 's/.*"\(cli-v[^"]*\)"$/\1/')" || true
  [ -n "$tag" ] || die "no cli-v* release found at https://github.com/$REPO/releases"
fi
version="${tag#cli-v}"
asset="lanka-$version-$target"
base="https://github.com/$REPO/releases/download/$tag"

tmp="$(mktemp -d 2>/dev/null || mktemp -d -t lanka)"
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT TERM

say "Downloading lanka $version for $target"
fetch "$base/$asset.tar.gz" "$tmp/$asset.tar.gz" || die "download failed: $base/$asset.tar.gz"
fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "download failed: $base/SHA256SUMS"

want="$(awk -v f="$asset.tar.gz" '$2 == f || $2 == "*" f {print $1}' "$tmp/SHA256SUMS")"
[ -n "$want" ] || die "$asset.tar.gz is not listed in SHA256SUMS"
got="$(sha256 "$tmp/$asset.tar.gz")"
[ "$want" = "$got" ] || die "checksum mismatch for $asset.tar.gz (expected $want, got $got)"
say "Checksum verified (sha256 $got)"

tar -xzf "$tmp/$asset.tar.gz" -C "$tmp"
[ -f "$tmp/$asset/lanka" ] || die "the archive has no $asset/lanka"
mkdir -p "$INSTALL_DIR"
cp "$tmp/$asset/lanka" "$INSTALL_DIR/lanka.tmp.$$"
chmod 755 "$INSTALL_DIR/lanka.tmp.$$"
mv -f "$INSTALL_DIR/lanka.tmp.$$" "$INSTALL_DIR/lanka"
if [ "$os" = Darwin ] && have xattr; then
  xattr -d com.apple.quarantine "$INSTALL_DIR/lanka" 2>/dev/null || true
fi

say "Installed $("$INSTALL_DIR/lanka" --version 2>/dev/null || echo "lanka $version") to $INSTALL_DIR/lanka"
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    say ""
    say "$INSTALL_DIR is not on your PATH. Add it, e.g.:"
    say "  echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> ~/.profile"
    ;;
esac
cat <<'EOF'

Next steps (these read the public REST API; no key needed):
  lanka lookup nugegoda
  lanka reverse 6.9271 79.8612
  lanka area LK11 --md
  lanka search population
  lanka series census24.pop_total --geo LK11,LK21

geocode-csv reads a database: set DATABASE_URL and LANKA_STORE_DIR (the grid
files) for full speed; without them it calls the API at 10 requests a second.
  lanka geocode-csv clinics.csv --lat lat --lon lon -o clinics.pcoded.csv

lanka --help lists every command.
EOF
