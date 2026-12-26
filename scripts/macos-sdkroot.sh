#!/usr/bin/env bash
# Print an SDKROOT for cross-compiling macOS targets on Linux with cargo-zigbuild.
#
# rustc asks `xcrun --sdk macosx --show-sdk-path` for the macOS SDK whenever
# SDKROOT is unset, and warns when xcrun is missing (always, on Linux). zodex
# links only against libSystem and libiconv, so it needs no real SDK; zig and
# cargo-zigbuild supply the libc headers and .tbd stubs.
# Pointing SDKROOT at zig's bundled Darwin libc directory satisfies rustc's
# lookup (an absolute, existing path) without changing what gets linked.
set -euo pipefail
zig_lib=$(zig env | sed -n 's/.*"lib_dir": *"\([^"]*\)".*/\1/p')
if [ -z "$zig_lib" ]; then
  zig_lib="$(dirname "$(command -v zig)")/lib"
fi
sdk="$zig_lib/libc/darwin"
if [ ! -d "$sdk" ]; then
  echo "macos-sdkroot: $sdk not found" >&2
  exit 1
fi
echo "$sdk"
