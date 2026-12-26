#!/usr/bin/env bash
# Builds, signs and publishes the Mac download of a release, for Apple silicon.
#   scripts/release-mac.sh X.Y.Z --cli FILE
# GitHub Actions runs it on a Mac runner. Run it on your own Mac when no runner is available: it signs
# with the same key, from the login Keychain. It builds the pushed tag, never the working tree, and
# never replaces a Mac download that is already published.
# FILE is the CLI that the cli job of release-macos.yml cross-compiled from the same tag.
set -euo pipefail

repo='amxv/zodex'
cli='zodex'
app='Zodex.app'
workflow=release-macos.yml
die() { echo "release-mac: $*" >&2; exit 1; }
say() { echo "release-mac: $*"; }

[[ $# -eq 3 && "$2" == --cli ]] || { sed -n '2,3p' "$0" >&2; exit 2; }
version="${1#v}"
prebuilt="$(cd "$(dirname "$3")" && pwd)/$(basename "$3")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "expected a version like 1.2.3"
[[ "$(uname -s)" == Darwin ]] || die "this needs a Mac"
tag="v$version"
cd "$(dirname "$0")/.."
name=zodex-aarch64-apple-darwin
archive="$name.tar.gz"

published() {
  local names
  names="$(gh release view "$tag" --repo "$repo" --json assets --jq '.assets[].name')" ||
    die "there is no $tag release yet; the other platforms' build creates it"
  grep -Fxq "$archive" <<<"$names"
}
if published; then say "$tag already has its Mac download"; exit 0; fi

temporary="$(mktemp -d)"
work="$temporary/source"
cleanup() {
  git worktree remove --force "$work" >/dev/null 2>&1 || true
  rm -rf "$temporary"
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

git fetch --quiet --force origin "refs/tags/$tag:refs/tags/$tag" || die "$tag is not pushed"
git worktree add --quiet --detach "$work" "$tag"
grep -Fxq "version = \"$version\"" "$work/Cargo.toml" || die "Cargo.toml in $tag has another version"

# The key is a base64 PKCS#8 key: a secret in GitHub Actions, a login Keychain item on a Mac.
key="$temporary/key.pem"
encoded="${MACOS_SIGNING_KEY_BASE64:-}"
if [[ -z "$encoded" ]]; then
  [[ -z "${GITHUB_ACTIONS:-}" ]] || die "the MACOS_SIGNING_KEY_BASE64 secret is missing. Run node scripts/provision-signing.mjs on the Mac that has the key. Never create a new one"
  encoded="$(security find-generic-password -s "$repo release signing key" -w 2>/dev/null)" ||
    die "this Mac's Keychain has no \"$repo release signing key\""
fi
(umask 077; { echo '-----BEGIN PRIVATE KEY-----'; fold -w 64 <<<"$encoded"; echo '-----END PRIVATE KEY-----'; } >"$key")
unset encoded MACOS_SIGNING_KEY_BASE64
certificate="$work/apps/menubar/signing/release.pem"
[[ -f "$certificate" ]] || die "$tag has no release certificate. Never create a new one; restore apps/menubar/signing/release.pem from Git history"
[[ "$(/usr/bin/openssl pkey -in "$key" -pubout 2>/dev/null)" == "$(/usr/bin/openssl x509 -in "$certificate" -noout -pubkey)" ]] ||
  die "the signing key does not belong to the certificate in $tag"
leaf="$(/usr/bin/openssl x509 -in "$certificate" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g' | tr 'A-F' 'a-f')"
grep -Fxq "certificate='$leaf'" "$work/scripts/install.sh" || die "install.sh in $tag does not pin the release certificate"

out="$temporary/out"
mkdir "$out"
stage="$temporary/stage/$name"
mkdir -p "$stage"
install -m 755 "$prebuilt" "$stage/$cli"
MACOS_SIGNING_KEY="$key" "$work/apps/menubar/build.sh" "$stage/$app" "$stage/$cli"
rm -f "$key"
# The published Keychain helpers ship unchanged and name the GitHub runner that once built them.
if LC_ALL=C grep -raFq --exclude='zodex-keychain-v1-*' -e "$HOME/" -e "$work/" "$stage/$app"; then
  die "the build contains a path from this computer"
fi
# The CLI is in the archive twice: inside the app, and beside it for the updaters of releases before
# 1.3.1, which have their installer compiled in and look for it there. Anyone can still update from
# such a release, so keep both.
cp "$stage/$app/Contents/Helpers/$cli" "$stage/$cli"
[[ "$("$stage/$cli" --version)" == "zodex $version" ]] || die "the CLI does not report version $version"
"$stage/$cli" local setup --help >/dev/null
COPYFILE_DISABLE=1 tar --uid 0 --gid 0 -czf "$out/$archive" -C "$temporary/stage" "$name"
(cd "$out" && shasum -a 256 "$archive" >"$archive.sha256")

# Install the result the way a user would, in a throwaway home: first from scratch, then as an update.
home="$temporary/home"
mkdir "$home"
for _ in fresh update; do
  env -u XDG_CONFIG_HOME -u XDG_STATE_HOME HOME="$home" ZODEX_INSTALL_DIR="$home/.local/bin" \
    ZODEX_ASSET_URL="file://$out/$archive" bash "$work/scripts/install.sh" >/dev/null
done
installed="$(HOME="$home" "$home/.local/bin/$cli" --version)"
[[ "$installed" == "zodex $version" ]] || die "the installed CLI reports \"$installed\", not $version"

if [[ -z "${GITHUB_ACTIONS:-}" ]]; then
  # A runner that turns up now must not publish a second build.
  for run in $(gh run list --repo "$repo" --workflow "$workflow" --branch "$tag" --json databaseId,status \
      --jq '.[] | select(.status != "completed") | .databaseId'); do
    say "cancelling the waiting GitHub Actions run $run"
    gh run cancel "$run" --repo "$repo" >/dev/null || true
    for _ in {1..60}; do
      [[ "$(gh run view "$run" --repo "$repo" --json status --jq .status)" != completed ]] || continue 2
      sleep 2
    done
    die "GitHub Actions run $run did not stop; nothing was published"
  done
fi
if published; then say "$tag got its Mac download in the meantime; nothing was replaced"; exit 0; fi
# The checksum goes first, so an archive that is there can always be installed.
gh release upload "$tag" "$out/$archive.sha256" --repo "$repo" --clobber
gh release upload "$tag" "$out/$archive" --repo "$repo"

# GitHub can answer "not found" for a while after an upload. Finish when users can download it.
url="https://github.com/$repo/releases/download/$tag/$archive"
for _ in {1..40}; do
  if curl --proto '=https' -fsSIL -o /dev/null "$url" 2>/dev/null &&
    [[ "$(curl --proto '=https' -fsSL "$url.sha256" 2>/dev/null | awk '{ print $1 }')" == "$(gh release view "$tag" --repo "$repo" --json assets \
      --jq ".assets[] | select(.name == \"$archive\") | .digest" | sed 's/^sha256://')" ]]; then
    say "published the Mac download of $tag"
    exit 0
  fi
  sleep 5
done
die "$archive is uploaded, but GitHub does not serve it with a matching checksum; check $url"
