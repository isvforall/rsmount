# AUR packaging

Two AUR packages are published:

| Package | Contents | Built from |
| --- | --- | --- |
| `rsmount` | compiled on the user's machine | GitHub tag tarball (`vX.Y.Z`) |
| `rsmount-bin` | prebuilt x86_64 binary; `provides`/`conflicts` with `rsmount` | binary tarball attached to the GitHub release |

| File | Purpose |
| --- | --- |
| `packaging/aur/PKGBUILD.in` | template for `rsmount` |
| `packaging/aur/PKGBUILD-bin.in` | template for `rsmount-bin` |
| `scripts/aur-prepare.sh` | fills in version, license and sha256 (`--variant source\|bin`) |
| `scripts/package-release.sh` | builds the release tarball (`rsmount-X.Y.Z-x86_64-linux.tar.gz` + `.sha256`) from `target/release/rsmount` |
| `scripts/aur-test-build.sh` | builds a generated PKGBUILD in an Arch container and runs namcap (needs docker) |
| `scripts/aur-publish.sh` | manual publish from an Arch machine (supports `--dry-run`) |
| `.github/workflows/release.yml` | on a `v*` tag: build binary, create GitHub release, then call `aur.yml` |
| `.github/workflows/aur.yml` | test-builds and pushes the AUR packages; also runnable by hand |
| `.github/workflows/packaging.yml` | pull-request checks for all of the above |

## One-time setup

1. Create an AUR account and add an SSH public key to it.
2. Add repository **secrets** (Settings > Secrets and variables > Actions):
   - `AUR_SSH_PRIVATE_KEY`: the matching private key. Use a dedicated key for CI.
   - `AUR_USERNAME`: git commit author name for the AUR repos.
   - `AUR_EMAIL`: git commit author email.
3. License: `Cargo.toml` has `license = "MIT"`; an SPDX expression such as
   `MIT OR Apache-2.0` becomes `'MIT' 'Apache-2.0'`. The repository variable
   `AUR_LICENSE` overrides it if set. The `LICENSE` file is shipped in the binary
   tarball and installed to `/usr/share/licenses/<pkgname>/`.
4. Optional repository variable `AUR_MAINTAINER` (`Name <email>`) fills the
   `# Maintainer:` header.
5. The AUR creates each package on its first push; no separate registration is needed.

## Releasing

1. Bump `version` in `Cargo.toml` (and `Cargo.lock`) and merge to `main`.
2. `git tag vX.Y.Z && git push origin vX.Y.Z` (the tag must equal the Cargo version).
3. `release.yml` builds `rsmount-X.Y.Z-x86_64-linux.tar.gz` (+ `.sha256`) and creates
   the GitHub release. Then `aur.yml` generates both PKGBUILDs, test-builds each in
   `archlinux:base-devel`, and pushes `PKGBUILD` and `.SRCINFO` to the AUR.

Tags containing a `-` (for example `v1.0.0-rc.1`) are marked as GitHub pre-releases,
and `-` becomes `_` in `pkgver`.

To re-publish after a packaging-only change, run **AUR** manually (workflow_dispatch)
with the same tag and `pkgrel` incremented. Use `variant` to pick one package and
`dry_run` to test without pushing. Both need an existing tag with a published release.

## Pull-request checks

`packaging.yml` runs on pull requests (and pushes to `main`) that touch workflows,
packaging, scripts, `Cargo.toml`/`Cargo.lock`, the toolchain file, or the files the
packages install. It does not need a tag or a release:

- **lint:** `actionlint` on every workflow, `shellcheck` (warnings and above) on
  `scripts/*.sh`, and a check that `aur-prepare.sh` rejects a tag that does not match
  `Cargo.toml`.
- **build (source):** `git archive HEAD` stands in for GitHub's tag tarball; the PKGBUILD
  is generated from it and built in `archlinux:base-devel`, including `check()` (cargo test).
- **build (bin):** builds the binary, packages it with `scripts/package-release.sh` (the
  same script `release.yml` uses), generates the `rsmount-bin` PKGBUILD from that tarball
  and installs it in the container.
- Both builds then check that `usr/bin/rsmount` is in the package and that `namcap`
  reports no errors (warnings are printed only).

What these checks cannot cover: the real GitHub tag archive and release asset (their
checksums are only known at publish time), and the push to the AUR itself.

## Local use

    bash scripts/aur-prepare.sh --variant bin    # ./aur-out/PKGBUILD for the Cargo.toml version
    bash scripts/aur-test-build.sh aur-out       # build it in an Arch container (needs docker)
    bash scripts/aur-publish.sh --dry-run        # both packages: PKGBUILD + .SRCINFO, nothing pushed (Arch only)
    bash scripts/aur-publish.sh --variant bin    # push rsmount-bin to the AUR

## Notes

- The release asset name `rsmount-<version>-x86_64-linux.tar.gz` is defined in three
  places: `package-release.sh`, `aur-prepare.sh` and `PKGBUILD-bin.in`. Keep them in sync;
  the `bin` job in `packaging.yml` fails if they drift apart.
- The binary is built on `ubuntu-latest` and links only glibc and libgcc_s, so it runs
  on current Arch. Only x86_64 is built; adding aarch64 means another build job and
  a `source_aarch64` entry in the template.
- `rsmount` builds with the distro `cargo`, so Arch's `rust` must satisfy
  `rust-version` in `Cargo.toml`; the test build fails before publishing if it
  does not. `rust-toolchain.toml` is ignored by makepkg (`RUSTUP_TOOLCHAIN=stable`).
- Checksums come from what GitHub serves for the tag archive or release asset at
  publish time. If you delete and re-create a tag or re-upload an asset, re-run **AUR**.
- For supply-chain hardening, pin `KSXGitHub/github-actions-deploy-aur` to a commit
  SHA instead of a version tag; that step receives the SSH key. Dependabot bumps the tag.
