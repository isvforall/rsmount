#!/usr/bin/env bash
# Package the release binary into the tarball that rsmount-bin installs.
#
# usage: bash scripts/package-release.sh [--tag vX.Y.Z] [--out DIR] [--bin FILE]
#
#   --tag  release tag (default: v<version from Cargo.toml>); must match Cargo.toml
#   --out  output directory (default: ./dist)
#   --bin  binary to package (default: target/release/rsmount)
#
# Writes rsmount-<version>-x86_64-linux.tar.gz and a matching .sha256 file to DIR and
# prints the tarball path. The asset name is also hard-coded in scripts/aur-prepare.sh
# and packaging/aur/PKGBUILD-bin.in; keep the three in sync.
#
# Used by .github/workflows/release.yml (to build the release asset) and by
# .github/workflows/packaging.yml (to test rsmount-bin on pull requests).
set -euo pipefail

die() { echo "error: $*" >&2; exit 1; }

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

tag=""
out=dist
bin=""
while [ $# -gt 0 ]; do
  case "$1" in
    --tag) tag=${2:?--tag needs a value}; shift 2 ;;
    --out) out=${2:?--out needs a value}; shift 2 ;;
    --bin) bin=${2:?--bin needs a value}; shift 2 ;;
    -h|--help) sed -n '2,/^set -/p' "${BASH_SOURCE[0]}" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

# Resolve user-supplied paths before changing directory.
out=$(realpath -m -- "$out")
bin=$(realpath -m -- "${bin:-$root/target/release/rsmount}")
cd "$root"

[ "$(uname -m)" = x86_64 ] || die "only x86_64 is packaged (this machine is $(uname -m))"
[ -f "$bin" ] || die "$bin not found; run 'cargo build --release --locked' first"

version=$(awk '
  /^\[/ { p = ($0 ~ /^\[package\][ \t]*$/); next }
  p && /^version[ \t]*=/ { v = $0; sub(/^[^=]*=[ \t]*"/, "", v); sub(/".*$/, "", v); print v; exit }
' Cargo.toml)
[ -n "$version" ] || die "could not read version from Cargo.toml"
if [ -n "$tag" ] && [ "${tag#v}" != "$version" ]; then
  die "tag $tag does not match version $version in Cargo.toml"
fi

name="rsmount-$version-x86_64-linux"
stage="$out/$name"
rm -rf "$stage"
mkdir -p "$stage"

install -m755 "$bin" "$stage/rsmount"
strip "$stage/rsmount"
cp README.md config.example.toml "$stage/"
shopt -s nullglob
for f in LICENSE* COPYING*; do
  cp "$f" "$stage/"
done

tar -C "$out" --sort=name --owner=0 --group=0 --numeric-owner \
  -czf "$out/$name.tar.gz" "$name"
rm -rf "$stage"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")

echo "$out/$name.tar.gz"
