#!/usr/bin/env bash
# Builds and signs Zodex.app for Apple silicon, with the CLI inside it.
#   apps/menubar/build.sh OUTPUT.app CLI_BINARY
# With MACOS_SIGNING_KEY (a PEM file) it signs with the project's release certificate, so macOS sees
# every release as the same app and keeps its permissions. Without it, the build is ad-hoc signed and
# is for local development only.
set -euo pipefail

component_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${component_root}/../.." && pwd)"
[[ $# -eq 2 && "$1" = /*.app ]] || { sed -n '3p' "$0" >&2; exit 2; }
output="$1"
cli="$2"
binary="${output}/Contents/MacOS/zodex-menubar"
helpers="${output}/Contents/Helpers"
published="${repo_root}/apps/keychain-helper/published"
version="$(sed -n '/^\[package\]/,/^\[/ s/^version = "\([^"]*\)"/\1/p' "${repo_root}/Cargo.toml" | head -n 1)"
bundle_version="${version%%[-+]*}"
[[ -n "${version}" ]] || { echo "failed to resolve package version from Cargo.toml" >&2; exit 1; }
[[ "$(lipo -archs "${cli}")" == arm64 ]] || { echo "${cli} is not built for Apple silicon" >&2; exit 1; }

rm -rf "${output}"
mkdir -p "$(dirname "${binary}")" "${helpers}"
cp "${component_root}/Info.plist" "${output}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${bundle_version}" "${output}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion ${bundle_version}" "${output}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :ZodexVersion ${version}" "${output}/Contents/Info.plist"

swiftc -swift-version 6 -O \
  -target arm64-apple-macos13.0 \
  "${component_root}/Sources/AppDelegate.swift" \
  "${component_root}/Sources/LiveboardCopyHUD.swift" \
  "${component_root}/Sources/SystemIntegration.swift" \
  "${component_root}/Sources/main.swift" \
  -o "${binary}"
strip -S -x "${binary}"
install -m 755 "${cli}" "${helpers}/zodex"
# The Keychain helpers ship exactly as published: the login Keychain gives the tunnel key only to the
# very binary that stored it. They serve only a `zodex` in their own folder, so they sit beside the CLI.
install -m 755 "${published}"/zodex-keychain-v1-* "${helpers}/"

app_id=dev.zodex.menubar
cli_id=com.amxv.zodex.local
if [[ -n "${MACOS_SIGNING_KEY:-}" ]]; then
  # rcodesign signs with a key file, so no keychain or Apple account is involved.
  tool=0.29.0
  tool_sha256=d98372d5524226ccf9dc0eda03d4e4f5826182dabb2fc3f2bd303ed9113a748d
  tools="$HOME/Library/Caches/apple-codesign-$tool"
  rcodesign="$tools/apple-codesign-$tool-macos-universal/rcodesign"
  if [[ ! -x "$rcodesign" ]]; then
    download="$(mktemp -d)"
    trap 'rm -rf "$download"' EXIT
    curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$download/tool.tar.gz" \
      "https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign%2F$tool/apple-codesign-$tool-macos-universal.tar.gz"
    echo "$tool_sha256  $download/tool.tar.gz" | shasum -a 256 -c - >/dev/null
    mkdir -p "$tools"
    tar -xzf "$download/tool.tar.gz" -C "$tools"
  fi
  certificate="${component_root}/signing/release.pem"
  sign() {
    "$rcodesign" sign --pem-file "$MACOS_SIGNING_KEY" --pem-file "$certificate" "$@" >/dev/null 2>&1 ||
      { echo "rcodesign could not sign $output" >&2; exit 1; }
  }
  sign --binary-identifier "$cli_id" "$helpers/zodex"
  # rcodesign cannot seal the ad-hoc signed helpers into a bundle, but codesign can. So codesign makes
  # the seal, and rcodesign then signs the app's program over that same seal.
  codesign --force --sign - "$output" 2>/dev/null
  sign --binary-identifier "$app_id" --info-plist-file "$output/Contents/Info.plist" \
    --code-resources-file "$output/Contents/_CodeSignature/CodeResources" "$binary"
  leaf="$(/usr/bin/openssl x509 -in "$certificate" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g' | tr 'A-F' 'a-f')"
  codesign --verify --strict -R="identifier \"$app_id\" and certificate leaf = H\"$leaf\"" "$output"
  codesign --verify --strict -R="identifier \"$cli_id\" and certificate leaf = H\"$leaf\"" "$helpers/zodex"
  signed="release certificate"
else
  codesign --force --sign - --identifier "$cli_id" "$helpers/zodex"
  codesign --force --sign - "$output"
  signed="ad-hoc, for development only"
fi
codesign --verify --deep --strict "$output"
(cd "$helpers" && shasum -a 256 -c "$published/SHA256SUMS" >/dev/null) ||
  { echo "a Keychain helper changed; users would lose access to their tunnel key" >&2; exit 1; }
printf 'Built %s (v%s, %s)\n' "$output" "$version" "$signed"
