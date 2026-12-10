# AUR packaging

The `rsmount` AUR package builds from the GitHub tag tarball (`vX.Y.Z`).

| File | Purpose |
| --- | --- |
| `packaging/aur/PKGBUILD.in` | PKGBUILD template with `@PLACEHOLDERS@` |
| `scripts/aur-prepare.sh` | Fills in version, license and sha256 and writes `PKGBUILD` |
| `scripts/aur-publish.sh` | Manual publish from an Arch machine (also supports `--dry-run`) |
| `.github/workflows/aur.yml` | Publishes automatically on every `v*` tag |

## One-time setup

1. Create an AUR account and add an SSH public key to it.
2. Add repository **secrets** (Settings > Secrets and variables > Actions):
   - `AUR_SSH_PRIVATE_KEY`: the matching private key. Use a dedicated key for CI.
   - `AUR_USERNAME`: git commit author name for the AUR repo.
   - `AUR_EMAIL`: git commit author email.
3. License: the AUR requires one. Either add `license = "..."` to `Cargo.toml`
   (an SPDX expression such as `MIT OR Apache-2.0` becomes `'MIT' 'Apache-2.0'`)
   or set a repository **variable** `AUR_LICENSE`. If the repo has a `LICENSE`
   file it is installed to `/usr/share/licenses/rsmount/`.
4. Optional repository variable `AUR_MAINTAINER` (`Name <email>`) fills the
   `# Maintainer:` header.
5. The AUR creates the package on the first push, so no separate registration
   is needed. Run the workflow once with `dry_run` enabled first to check the
   setup (workflow_dispatch, tag = an existing tag).

## Releasing

1. Bump `version` in `Cargo.toml` (and `Cargo.lock`) and merge to `main`.
2. `git tag vX.Y.Z && git push origin vX.Y.Z` (the tag must equal the Cargo version).
3. The workflow generates the PKGBUILD, test-builds it in `archlinux:base-devel`,
   and pushes `PKGBUILD` and `.SRCINFO` to the AUR.

To re-publish the same version after a packaging-only change, run the workflow
manually with the same tag and `pkgrel` incremented.

## Local use

    bash scripts/aur-prepare.sh                # writes ./aur-out/PKGBUILD for the Cargo.toml version
    bash scripts/aur-publish.sh --dry-run      # PKGBUILD + .SRCINFO, nothing pushed (Arch only)
    bash scripts/aur-publish.sh                # push to ssh://aur@aur.archlinux.org/rsmount.git

## Notes

- The build uses the distro `cargo`, so Arch's `rust` must satisfy
  `rust-version` in `Cargo.toml`. The CI test build fails before publishing if
  it does not. `rust-toolchain.toml` is ignored by makepkg (the PKGBUILD sets
  `RUSTUP_TOOLCHAIN=stable`).
- The sha256 is taken from GitHub's generated tag archive. If you delete and
  re-create a tag, re-run the workflow so the checksum is recomputed.
- For supply-chain hardening, pin `KSXGitHub/github-actions-deploy-aur` to a
  commit SHA instead of the `v4.1.3` tag; this step receives the SSH key.
