#!/usr/bin/env bash
# Generate an AUR PKGBUILD for rsmount from packaging/aur/PKGBUILD.in.
#
# usage: bash scripts/aur-prepare.sh [--tag vX.Y.Z] [--pkgrel N] [--out DIR] [--tarball FILE]
#
#   --tag      release tag to package (default: v<version from Cargo.toml>)
#   --pkgrel   PKGBUILD pkgrel (default: 1; bump when re-publishing the same version)
#   --out      output directory (default: ./aur-out)
#   --tarball  hash this local file instead of downloading the tag tarball from
#              GitHub (must be byte-identical to GitHub's archive of the tag)
#
# Environment:
#   GITHUB_REPOSITORY  owner/name (default: isvforall/rsmount)
#   AUR_LICENSE        SPDX id(s), used when Cargo.toml has no `license` field
#   AUR_MAINTAINER     "Name <email>" for the "# Maintainer:" header (optional)
set -euo pipefail

die() { echo "error: $*" >&2; exit 1; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

tag=""
pkgrel=1
out="aur-out"
tarball=""
while [ $# -gt 0 ]; do
  case "$1" in
    --tag)     tag=${2:?--tag needs a value};         shift 2 ;;
    --pkgrel)  pkgrel=${2:?--pkgrel needs a value};   shift 2 ;;
    --out)     out=${2:?--out needs a value};         shift 2 ;;
    --tarball) tarball=${2:?--tarball needs a value}; shift 2 ;;
    -h|--help) sed -n '2,/^set -/p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

# Resolve user-supplied paths before changing directory.
out=$(realpath -m -- "$out")
[ -z "$tarball" ] || tarball=$(realpath -- "$tarball")
cd "$root"

[[ "$pkgrel" =~ ^[0-9]+$ ]] || die "--pkgrel must be a positive integer, got '$pkgrel'"

# Read a string field from the [package] table of Cargo.toml.
toml_field() {
  awk -v key="$1" '
    /^\[/ { in_pkg = ($0 ~ /^\[package\][ \t]*$/); next }
    in_pkg && $0 ~ "^" key "[ \t]*=" {
      v = $0
      sub(/^[^=]*=[ \t]*"/, "", v)
      sub(/".*$/, "", v)
      print v
      exit
    }
  ' Cargo.toml
}

# "MIT OR Apache-2.0" -> 'MIT' 'Apache-2.0' (PKGBUILD license array body).
license_array() {
  printf '%s\n' "$1" | tr -d '()' \
    | sed -E 's/[[:space:]]+(OR|AND)[[:space:]]+/\n/g; s#/#\n#g' \
    | sed -E "s/^[[:space:]]+//; s/[[:space:]]+\$//; /^\$/d; s/.*/'&'/" \
    | paste -sd' ' -
}

# Escape a value for use in the replacement part of `sed s|..|..|`.
esc() { printf '%s' "$1" | sed -e 's/[\\&|]/\\&/g'; }

version=$(toml_field version)
[ -n "$version" ] || die "could not read version from Cargo.toml"

[ -n "$tag" ] || tag="v$version"
case "$tag" in v[0-9]*) ;; *) die "tag must look like vX.Y.Z, got '$tag'" ;; esac
[ "${tag#v}" = "$version" ] \
  || die "tag $tag does not match version $version in Cargo.toml (checked-out commit is not the tagged one?)"

# Cargo allows '-' in versions (1.0.0-rc.1); pkgver does not.
pkgver=${version//-/_}

license=${AUR_LICENSE:-$(toml_field license)}
[ -n "$license" ] || die "no license known: add a 'license = \"...\"' field to Cargo.toml or set AUR_LICENSE (the AUR requires one)"
license_arr=$(license_array "$license")

repo=${GITHUB_REPOSITORY:-isvforall/rsmount}
maintainer=${AUR_MAINTAINER:-}

if [ -n "$tarball" ]; then
  src=$tarball
else
  src=$(mktemp)
  trap 'rm -f "$src"' EXIT
  url="https://github.com/$repo/archive/refs/tags/$tag.tar.gz"
  echo "downloading $url" >&2
  curl -fsSL --retry 5 --retry-delay 3 -o "$src" "$url" \
    || die "could not download $url (is the tag pushed?)"
fi
sha256=$(sha256sum "$src" | cut -d' ' -f1)

mkdir -p "$out"
sed \
  -e "s|@MAINTAINER@|$(esc "$maintainer")|g" \
  -e "s|@REPO@|$(esc "$repo")|g" \
  -e "s|@VERSION@|$(esc "$version")|g" \
  -e "s|@PKGVER@|$(esc "$pkgver")|g" \
  -e "s|@PKGREL@|$pkgrel|g" \
  -e "s|@LICENSE@|$(esc "$license_arr")|g" \
  -e "s|@SHA256@|$sha256|g" \
  packaging/aur/PKGBUILD.in > "$out/PKGBUILD"

[ -n "$maintainer" ] || sed -i '/^# Maintainer:/d' "$out/PKGBUILD"

if grep -n '@[A-Z0-9_]*@' "$out/PKGBUILD"; then
  die "unreplaced placeholders left in $out/PKGBUILD"
fi

echo "wrote $out/PKGBUILD (pkgver=$pkgver pkgrel=$pkgrel sha256=$sha256)" >&2
