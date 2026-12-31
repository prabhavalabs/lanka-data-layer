#!/usr/bin/env bash
# The engine's Linux binaries (x86_64, glibc 2.41 as in Debian trixie), built
# on this Mac with cargo-zigbuild into engine/target/x86_64-unknown-linux-gnu/release.
# Only what changed is compiled again.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT/engine"
for t in zig cargo-zigbuild; do
  command -v "$t" >/dev/null || { echo "missing $t: brew install zig && cargo install cargo-zigbuild --locked" >&2; exit 1; }
done
rustup target list --toolchain 1.94 --installed | grep -qx x86_64-unknown-linux-gnu || rustup target add x86_64-unknown-linux-gnu --toolchain 1.94

# OpenSSL (reqwest native-tls, for old government servers) is linked
# dynamically against the libssl3 of the runtime images, so the headers and
# libraries come from the same Debian release, pinned by hash. Bump both
# lines together from https://packages.debian.org/trixie/amd64/libssl-dev
V=3.5.9-1~deb13u1
SSL=$ROOT/engine/target/openssl-$V
if [[ ! -f $SSL/ok ]]; then
  rm -rf "$SSL"; mkdir -p "$SSL/root" "$SSL/include"
  while read -r f sha; do
    curl -fsSL -o "$SSL/$f" "https://snapshot.debian.org/archive/debian/20261215T000000Z/pool/main/o/openssl/$f" ||
      curl -fsSL -o "$SSL/$f" "https://deb.debian.org/debian/pool/main/o/openssl/$f"
    echo "$sha  $SSL/$f" | shasum -a 256 -c - >/dev/null
    (cd "$SSL" && ar p "$f" data.tar.xz | tar -xJf - -C root)
  done <<DEBS
libssl-dev_${V}_amd64.deb 9988be213bb31bb87b07a61e6e201b1b570b500a607e4449725442add3a4d3e8
libssl3t64_${V}_amd64.deb ffefb9af363e0e4592251b2533eb06453c8e470f7772e40263c4b2129251a6d5
DEBS
  cp -R "$SSL/root/usr/include/openssl" "$SSL/include/"
  cp -R "$SSL/root/usr/include/x86_64-linux-gnu/openssl/." "$SSL/include/openssl/"
  touch "$SSL/ok"
fi
export X86_64_UNKNOWN_LINUX_GNU_OPENSSL_LIB_DIR=$SSL/root/usr/lib/x86_64-linux-gnu
export X86_64_UNKNOWN_LINUX_GNU_OPENSSL_INCLUDE_DIR=$SSL/include

# jemalloc's configure looks for `<host>-ar` and `<host>-ranlib` first, and
# would otherwise use macOS's own, which write an archive of Linux objects
# that no linker can read
TOOLS=$ROOT/engine/target/linux-tools
mkdir -p "$TOOLS"
for t in ar ranlib; do
  printf '#!/bin/sh\nexec zig %s "$@"\n' "$t" >"$TOOLS/x86_64-unknown-linux-gnu-$t"
  chmod +x "$TOOLS/x86_64-unknown-linux-gnu-$t"
done
export PATH=$TOOLS:$PATH

# Without the release profile's whole-program optimisation (thin LTO, one
# codegen unit): the final link then takes minutes on one core after every
# change. Measured on the server on 2026-12-31, both builds answer alike (p50
# within 1 ms; the 350 kB OpenAPI document 3 to 5 ms slower).
cargo +1.94 zigbuild --config 'profile.release.lto="off"' --config profile.release.codegen-units=16 --release --locked -p lanka-cli -p lanka-extractd --target x86_64-unknown-linux-gnu.2.41
