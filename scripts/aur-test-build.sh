#!/usr/bin/env bash
# Build an AUR package in a clean Arch Linux container, the way an Arch user would,
# then sanity-check the result.
#
# usage: bash scripts/aur-test-build.sh DIR
#
# DIR must contain a PKGBUILD. Any other files in it (for example a local source
# tarball named exactly as the PKGBUILD expects) are copied into the build directory;
# makepkg uses such files instead of downloading them. Requires docker.
#
# Checks: makepkg builds and runs check(), .SRCINFO can be generated, the package
# contains usr/bin/rsmount, and namcap reports no errors (warnings are only shown).
#
# Used by .github/workflows/aur.yml (before publishing) and packaging.yml (on pull
# requests). Set AUR_TEST_IMAGE to use a different image than archlinux:base-devel.
set -euo pipefail

dir=${1:?usage: aur-test-build.sh DIR}
if [ ! -f "$dir/PKGBUILD" ]; then
  echo "error: $dir/PKGBUILD not found" >&2
  exit 1
fi
dir=$(realpath -- "$dir")

read -r -d '' script <<'EOF' || true
set -eux
pacman -Syu --noconfirm namcap
useradd -m builder
echo "builder ALL=(ALL) NOPASSWD: ALL" > /etc/sudoers.d/builder
cp -r /src /home/builder/pkg
chown -R builder:builder /home/builder/pkg
su builder -c "cd ~/pkg && makepkg --syncdeps --noconfirm --clean --cleanbuild"
su builder -c "cd ~/pkg && makepkg --printsrcinfo"

cd /home/builder/pkg
pkg=$(ls ./*.pkg.tar.zst | grep -v -- '-debug-' | head -n 1)
echo "== package contents: $pkg"
bsdtar -tf "$pkg"
if ! bsdtar -tf "$pkg" | grep -qx 'usr/bin/rsmount'; then
  echo "usr/bin/rsmount is missing from $pkg" >&2
  exit 1
fi

echo "== namcap"
namcap PKGBUILD "$pkg" | tee /tmp/namcap.log || true
if grep -q ' E: ' /tmp/namcap.log; then
  echo "namcap reported errors" >&2
  exit 1
fi
EOF

docker run --rm -v "$dir:/src:ro" "${AUR_TEST_IMAGE:-archlinux:base-devel}" bash -c "$script"
