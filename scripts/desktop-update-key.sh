#!/usr/bin/env bash
# Make and change the key that signs desktop updates. Run it on your own machine, in a
# checkout, signed in to GitHub (`gh auth status`). See "Desktop updates" in DEPLOY.md.
#
#   ./scripts/desktop-update-key.sh new [--backup FILE]
#       The first key. Stores the private key in the repository secret
#       PLOTWEB_UPDATE_SIGNING_KEY and the public one in plotweb-web/update-key.pub.
#   ./scripts/desktop-update-key.sh next --backup FILE
#       Start a rotation: a second key, kept in FILE only; its public key is added. The
#       secret stays the old key's, which installed apps know.
#   ./scripts/desktop-update-key.sh use FILE
#       Store the key in FILE as the secret: finishes a rotation, or restores a backup.
#
# GitHub never shows a secret again, so without --backup the only copy is the one there.
# The private key goes to `gh` over stdin, never as an argument, and is never printed.
set -euo pipefail
set +x
umask 077

SECRET=PLOTWEB_UPDATE_SIGNING_KEY
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PUB="${PLOTWEB_UPDATE_KEY_FILE:-$root/plotweb-web/update-key.pub}"

die() { echo "$*" >&2; exit 1; }
usage() { sed -n '2,/^set /{/^set /d;s/^# \{0,1\}//p}' "${BASH_SOURCE[0]}" >&2; exit 2; }

public_of() {
  openssl pkey -inform DER -in "$1" -pubout -outform DER 2>/dev/null | tail -c 32 | od -An -v -tx1 | tr -d ' \n'
}
known() { sed 's/#.*//' "$PUB" | grep -qiF "${1:?}"; }
store() {
  (cd "$root" && base64 -w0 "$1" | gh secret set "$SECRET") || die "gh could not store the secret."
}
make_key() { openssl genpkey -algorithm ed25519 -outform DER -out "$1" || die "openssl cannot make an Ed25519 key."; }
back_up() {
  case "$(realpath -m "$2")" in "$root"/*) die "Not inside the repository: it could be committed." ;; esac
  [ ! -e "$2" ] || die "$2 exists already; choose another file."
  base64 -w0 "$1" > "$2"
  chmod 600 "$2"
  echo "Private key backed up to $2. Move it off this computer."
}

command -v openssl > /dev/null || die "openssl is needed."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
key="$work/key"

cmd="${1:-}"
[ $# -eq 0 ] || shift
backup=
case "$cmd" in
  new | next)
    if [ "${1:-}" = --backup ]; then
      [ -n "${2:-}" ] || usage
      backup="$2"
      shift 2
    fi
    [ $# -eq 0 ] || usage
    ;;
  use) [ $# -eq 1 ] || usage ;;
  *) usage ;;
esac

has_key="$(sed 's/#.*//' "$PUB" | tr -d ' \t\r\n')"
case "$cmd" in
  new)
    [ -z "$has_key" ] || die "$PUB has a key already. To change it: next, then use."
    command -v gh > /dev/null || die "gh is needed."
    make_key "$key"
    pub="$(public_of "$key")"
    [ ${#pub} -eq 64 ] || die "Could not read the public key."
    [ -z "$backup" ] || back_up "$key" "$backup"
    store "$key"
    echo "$pub" >> "$PUB"
    echo "Done. Commit $PUB before the next desktop release."
    ;;
  next)
    [ -n "$has_key" ] || die "There is no key yet: use new."
    [ -n "$backup" ] || die "next needs --backup FILE: the new key is stored nowhere else until use."
    make_key "$key"
    pub="$(public_of "$key")"
    [ ${#pub} -eq 64 ] || die "Could not read the public key."
    back_up "$key" "$backup"
    echo "$pub" >> "$PUB"
    echo "Added. Commit $PUB and publish a release (still signed with the old key)."
    echo "Once everyone has that version: $0 use $backup"
    ;;
  use)
    command -v gh > /dev/null || die "gh is needed."
    base64 -d "$1" > "$key" || die "$1 is not a backup made by this script."
    pub="$(public_of "$key")"
    [ ${#pub} -eq 64 ] || die "$1 is not a backup made by this script."
    known "$pub" || die "The key in $1 is not in $PUB: apps would refuse what it signs."
    store "$key"
    echo "Releases are now signed with the key in $1."
    ;;
esac
