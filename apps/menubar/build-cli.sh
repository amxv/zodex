#!/usr/bin/env bash
# Cross-compiles the Apple silicon CLI on Linux: apps/menubar/build-cli.sh OUTPUT
# The cli job of .github/workflows/release-macos.yml runs it, so a release needs no Mac for Rust.
set -euo pipefail
[[ $# -eq 1 ]] || { sed -n '2p' "$0" >&2; exit 2; }
[[ "$(uname -sm)" == 'Linux x86_64' ]] || { echo 'this needs Linux x86_64; see .github/workflows/release-macos.yml' >&2; exit 1; }
output="$(realpath -m "$1")"
cd "$(dirname "$0")/../.."
target=aarch64-apple-darwin

# cargo-zigbuild links with Zig, which has stubs for the system libraries. No Apple SDK is involved.
zig_version=0.13.0
zig_sha256=d45312e61ebcc48032b77bc4cf7fd6915c11fa16e4aad116b66c9468211230ea
zig="$HOME/.cache/zig-linux-x86_64-$zig_version"
if [[ ! -x "$zig/zig" ]]; then
  download="$(mktemp -d)"
  trap 'rm -rf "$download"' EXIT
  curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$download/zig.tar.xz" \
    "https://ziglang.org/download/$zig_version/zig-linux-x86_64-$zig_version.tar.xz"
  echo "$zig_sha256  $download/zig.tar.xz" | sha256sum -c - >/dev/null
  mkdir -p "$HOME/.cache"
  tar -xJf "$download/zig.tar.xz" -C "$HOME/.cache"
fi
export PATH="$zig:$PATH"
command -v cargo-zigbuild >/dev/null || cargo install --locked cargo-zigbuild --version 0.24.1
rustup target add "$target"
# rustc looks for an SDK path and only checks that it exists.
export SDKROOT="$zig/lib/libc/darwin"
# Keep the build machine's paths out of panic messages.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home --remap-path-prefix=$PWD=/src"
# The Liveboard is embedded in the binary.
(cd apps/liveboard && bun install --frozen-lockfile && bun run build)
ZODEX_LIVEBOARD_EMBED_REQUIRED=1 cargo zigbuild --locked --release --target "$target" --bin zodex
install -D -m 755 "${CARGO_TARGET_DIR:-target}/$target/release/zodex" "$output"
