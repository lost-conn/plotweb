#!/usr/bin/env bash
# Write dist/PlotWeb-update.manifest: the signed manifest the desktop app's updater reads
# (format: plotweb-web/src/update/manifest.rs). Run by the release job, for a tag only.
#
#   PLOTWEB_UPDATE_SIGNING_KEY=... ./scripts/sign-desktop-update.sh <dist> <version> <key file>
#
# The secret is the base64 of an Ed25519 private key (PKCS#8 DER), as
# scripts/desktop-update-key.sh stores it. It is read from the environment only, never
# printed, and in no command's arguments.
#
#   key file has a key, secret set    → signed, then checked against the key file
#   key file has a key, no secret     → fails: the installed apps would miss this release
#   no key, no secret                 → no manifest, with a warning; the release goes on
#   no key, secret set                → fails: this build could never update itself
set -euo pipefail
set +x

secret="${PLOTWEB_UPDATE_SIGNING_KEY:-}"
unset PLOTWEB_UPDATE_SIGNING_KEY # not for the programs started below

[ $# -eq 3 ] || { echo "usage: $0 <dist> <version> <key file>" >&2; exit 2; }
dist="$1" version="$2" keyfile="$3"
out="$dist/PlotWeb-update.manifest"
rm -f "$out"

die() { echo "::error::$*" >&2; exit 1; }

keys="$(sed 's/#.*//' "$keyfile" | tr -d ' \t\r' | grep . || true)"
if [ -z "$keys" ] && [ -z "$secret" ]; then
  echo "::warning::No update key yet: this release has no update manifest, and the app in it will never update itself."
  exit 0
fi
[ -n "$keys" ] || die "The signing secret is set but $keyfile has no key. Commit the key file first."
[ -n "$secret" ] || die "$keyfile has a key but the secret PLOTWEB_UPDATE_SIGNING_KEY is not set."
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || die "Not a version: $version"

umask 077
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
printf '%s' "$secret" | base64 -d > "$work/key" 2>/dev/null || die "The signing secret is not base64."
unset secret

# One entry a file, in this order. File names are a contract (desktop-release.yml).
entry() {
  local path="$dist/$3"
  [ -s "$path" ] || die "$3 is missing."
  printf '{"platform":"%s","packaging":"%s","file":"%s","size":%s,"sha256":"%s"}' \
    "$1" "$2" "$3" "$(stat -c %s "$path")" "$(sha256sum < "$path" | cut -d' ' -f1)"
}
appimage="$(entry linux-x86_64 appimage PlotWeb-linux-x86_64.AppImage)"
binary="$(entry linux-x86_64 binary PlotWeb-linux-x86_64.bin)"
windows="$(entry windows-x86_64 binary PlotWeb-windows-x86_64.exe)"
printf '{"product":"plotweb-desktop","version":"%s","assets":[%s,%s,%s]}\n' \
  "$version" "$appimage" "$binary" "$windows" > "$work/manifest"

openssl pkeyutl -sign -rawin -keyform DER -inkey "$work/key" -in "$work/manifest" -out "$work/sig" \
  2>/dev/null || die "The signing secret is not a private key openssl can sign with."
[ "$(stat -c %s "$work/sig")" = 64 ] || die "The signing secret is not an Ed25519 key."

# The app must be able to check it: some key in the file has to match the secret.
good=
for key in $keys; do
  [[ "$key" =~ ^[0-9a-fA-F]{64}$ ]] || die "$keyfile has a line that is not a key."
  # The fixed DER header of an Ed25519 public key, then its 32 bytes.
  printf "$(sed 's/../\\x&/g' <<< "302a300506032b6570032100$key")" > "$work/pub"
  if openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$work/pub" \
    -in "$work/manifest" -sigfile "$work/sig" > /dev/null 2>&1; then
    good=1
  fi
done
[ -n "$good" ] || die "The signing secret does not belong to any key in $keyfile."

{
  printf 'plotweb-update-v1 %s\n' "$(od -An -v -tx1 "$work/sig" | tr -d ' \n')"
  cat "$work/manifest"
} > "$work/signed"
install -m 644 "$work/signed" "$out"
echo "Signed the update manifest for $version:"
cat "$work/manifest"
