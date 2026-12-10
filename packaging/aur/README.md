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
| `scripts/aur-publish.sh` | manual publish from an Arch machine (supports `--dry-run`) |
| `.github/workflows/release.yml` | on a `v*` tag: build binary, create GitHub release, then call `aur.yml` |
| `.github/workflows/aur.yml` | test-builds and pushes the AUR packages; also runnable by hand |

## One-time setup

1. Create an AUR account and add an SSH public key to it.
2. Add repository **secrets** (Settings > Secrets and variables > Actions):
   - `AUR_SSH_PRIVATE_KEY`: the matching private key. Use a dedicated key for CI.
   - `AUR_USERNAME`: git commit author name for the AUR repos.
   - `AUR_EMAIL`: git commit author email.
3. License: the AUR requires one. Either add `license = "..."` to `Cargo.toml`
   (an SPDX expression such as `MIT OR Apache-2.0` becomes `'MIT' 'Apache-2.0'`)
   or set a repository **variable** `AUR_LICENSE`. If the repo has a `LICENSE`
   file it is shipped in the binary tarball and installed to
   `/usr/share/licenses/<pkgname>/`.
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
`dry_run` to test without pushing. Both need an existing tag with a published release,
so the first dry run is only possible after the first release.

## Local use (Arch machine)

    bash scripts/aur-prepare.sh --variant bin    # ./aur-out/PKGBUILD for the Cargo.toml version
    bash scripts/aur-publish.sh --dry-run        # both packages: PKGBUILD + .SRCINFO, nothing pushed
    bash scripts/aur-publish.sh --variant bin    # push rsmount-bin to the AUR

## Notes

- The release asset name `rsmount-<version>-x86_64-linux.tar.gz` is defined in three
  places: `release.yml`, `aur-prepare.sh` and `PKGBUILD-bin.in`. Keep them in sync.
- The binary is built on `ubuntu-latest` and links only glibc and libgcc_s, so it runs
  on current Arch. Only x86_64 is built; adding aarch64 means another build job and
  a `source_aarch64` entry in the template.
- `rsmount` builds with the distro `cargo`, so Arch's `rust` must satisfy
  `rust-version` in `Cargo.toml`; the CI test build fails before publishing if it
  does not. `rust-toolchain.toml` is ignored by makepkg (`RUSTUP_TOOLCHAIN=stable`).
- Checksums come from what GitHub serves for the tag archive or release asset at
  publish time. If you delete and re-create a tag or re-upload an asset, re-run **AUR**.
- For supply-chain hardening, pin `KSXGitHub/github-actions-deploy-aur` to a commit
  SHA instead of the `v4.1.3` tag; that step receives the SSH key.
