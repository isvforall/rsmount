#!/usr/bin/env bash
# Manually publish rsmount and/or rsmount-bin to the AUR. Run this on an Arch Linux
# machine with makepkg and git installed, and an SSH key registered in your AUR account.
#
# usage: bash scripts/aur-publish.sh [--variant source|bin|all] [--tag vX.Y.Z]
#                                    [--pkgrel N] [--tarball FILE] [--dry-run]
#
#   --variant  which package to publish (default: all = rsmount and rsmount-bin)
#   --dry-run  generate PKGBUILD and .SRCINFO and print them without touching the AUR
#
# Other options are passed through to scripts/aur-prepare.sh (--tarball needs a
# single --variant). The bin variant needs the GitHub release for the tag to exist.
#
# CI does the same after every release (.github/workflows/release.yml -> aur.yml);
# this script is for the first upload, for recovery, and for local testing.
set -euo pipefail

die() { echo "error: $*" >&2; exit 1; }

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

variant=all
dry_run=0
tarball_given=0
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) dry_run=1; shift ;;
    --variant) variant=${2:?--variant needs a value}; shift 2 ;;
    --tarball) tarball_given=1; args+=("$1" "${2:?--tarball needs a value}"); shift 2 ;;
    *) args+=("$1"); shift ;;
  esac
done

case "$variant" in
  all)         variants=(source bin) ;;
  source|bin)  variants=("$variant") ;;
  *)           die "--variant must be source, bin or all, got '$variant'" ;;
esac
[ "$tarball_given" = 0 ] || [ "${#variants[@]}" = 1 ] \
  || die "--tarball needs --variant source or --variant bin"

base=$(mktemp -d)
trap 'rm -rf "$base"' EXIT

publish_one() {
  local v=$1 pkgname=rsmount
  if [ "$v" = bin ]; then pkgname=rsmount-bin; fi
  local work="$base/$v"
  mkdir -p "$work"

  bash "$here/aur-prepare.sh" --variant "$v" ${args[@]+"${args[@]}"} --out "$work/gen"

  (cd "$work/gen" && makepkg --printsrcinfo > .SRCINFO)
  local ver rel
  ver=$(awk '$1 == "pkgver" { print $3; exit }' "$work/gen/.SRCINFO")
  rel=$(awk '$1 == "pkgrel" { print $3; exit }' "$work/gen/.SRCINFO")

  if [ "$dry_run" = 1 ]; then
    cat "$work/gen/PKGBUILD" "$work/gen/.SRCINFO"
    echo "dry run: $pkgname not pushed" >&2
    return 0
  fi

  git clone "ssh://aur@aur.archlinux.org/$pkgname.git" "$work/aur"
  cp "$work/gen/PKGBUILD" "$work/gen/.SRCINFO" "$work/aur/"
  (
    cd "$work/aur"
    git add PKGBUILD .SRCINFO
    if git diff --cached --quiet; then
      echo "$pkgname is already up to date" >&2
      exit 0
    fi
    git commit -m "Update to $ver-$rel"
    # The AUR only accepts pushes to master.
    git push origin HEAD:master
  )
}

for v in "${variants[@]}"; do
  publish_one "$v"
done
