#!/usr/bin/env bash
# Manually publish rsmount to the AUR. Run this on an Arch Linux machine with
# makepkg and git installed, and an SSH key registered in your AUR account.
#
# usage: bash scripts/aur-publish.sh [--tag vX.Y.Z] [--pkgrel N] [--tarball FILE] [--dry-run]
#
# --dry-run generates PKGBUILD and .SRCINFO and prints them without touching the AUR.
# All other options are passed through to scripts/aur-prepare.sh.
#
# CI does the same thing on every v* tag (.github/workflows/aur.yml); this script
# is for the first upload, for recovery, and for local testing.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
pkgname=rsmount

dry_run=0
args=()
for a in "$@"; do
  case "$a" in
    --dry-run) dry_run=1 ;;
    *) args+=("$a") ;;
  esac
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

bash "$here/aur-prepare.sh" ${args[@]+"${args[@]}"} --out "$work/gen"

(cd "$work/gen" && makepkg --printsrcinfo > .SRCINFO)
ver=$(awk '$1 == "pkgver" { print $3; exit }' "$work/gen/.SRCINFO")
rel=$(awk '$1 == "pkgrel" { print $3; exit }' "$work/gen/.SRCINFO")

if [ "$dry_run" = 1 ]; then
  cat "$work/gen/PKGBUILD" "$work/gen/.SRCINFO"
  echo "dry run: nothing pushed" >&2
  exit 0
fi

git clone "ssh://aur@aur.archlinux.org/$pkgname.git" "$work/aur"
cp "$work/gen/PKGBUILD" "$work/gen/.SRCINFO" "$work/aur/"
cd "$work/aur"
git add PKGBUILD .SRCINFO
if git diff --cached --quiet; then
  echo "AUR package is already up to date" >&2
  exit 0
fi
git commit -m "Update to $ver-$rel"
# The AUR only accepts pushes to master.
git push origin HEAD:master
