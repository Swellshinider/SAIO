# Versioning and releases

How SAIO is versioned, packaged, released and rolled back. Working branches and commit
conventions are in [CONTRIBUTING.md](../CONTRIBUTING.md).

## Versions

SAIO follows [Semantic Versioning 2.0](https://semver.org/). The **only** source of the
version is `version` in [`Cargo.toml`](../Cargo.toml). The binary (`saio --version`), the
packaging scripts and the release workflow all read it from there, so a release never
needs a second edit.

| Stage | Version | Tag | GitHub Release |
| --- | --- | --- | --- |
| dev | `0.2.0-dev.1` | `v0.2.0-dev.1` | Pre-release |
| alpha | `0.1.0-alpha.1` | `v0.1.0-alpha.1` | Pre-release |
| beta | `0.1.0-beta.1` | `v0.1.0-beta.1` | Pre-release |
| rc | `0.1.0-rc.1` | `v0.1.0-rc.1` | Pre-release |
| stable | `0.1.0` | `v0.1.0` | Latest (after approval) |

- The exact form is `MAJOR.MINOR.PATCH` with an optional `-(dev|alpha|beta|rc).N`, where
  every number is written without leading zeros. The release workflow rejects anything else,
  and stable versions never carry a suffix.
- Stages rank `dev < alpha < beta < rc < stable` for the same `MAJOR.MINOR.PATCH`. Plain
  SemVer would sort `dev` after `rc`, so the updater ranks the stage first.
- While the major version is `0`, a breaking change bumps `MINOR`; afterwards it bumps
  `MAJOR`. Features bump `MINOR`, fixes bump `PATCH`.
- The Debian package writes `0.1.0~alpha.1`, which Debian sorts before `0.1.0`.

## Packages

Every release builds these from one tag, on Windows and Linux:

| Platform | Packages |
| --- | --- |
| Windows x64 | An Inno Setup installer, `saio-<version>-x86_64-setup.exe` (`packaging/windows/saio.iss`), and a portable `saio-<version>-x86_64-pc-windows-msvc.zip`. |
| Linux x64 | `saio_<version>_amd64.deb`, built with `dpkg-deb` (the binary, `packaging/linux/saio.desktop`, hicolor icons, AppStream metainfo, the AGPL-3.0 copyright and the GPU and windowing runtime dependencies), and a portable `saio-<version>-x86_64-unknown-linux-gnu.tar.gz`. |

- The Linux packages are built on Ubuntu 24.04 and need glibc 2.39 or later, which the `.deb`
  declares.
- The Windows installer runs with `PrivilegesRequired=lowest` and
  `PrivilegesRequiredOverridesAllowed=dialog`, so the operator chooses a per-user install
  (no UAC) or an all-users install (UAC), with an optional `PATH` entry. An upgrade keeps the
  earlier choice (`UsePreviousPrivileges=yes`, `UsePreviousAppDir=yes`).
- `build.rs` bakes the short Git commit SHA into the binary (`SAIO_GIT_SHA`), printed by
  `saio --version`, and on Windows embeds `assets/icons/saio.ico` and the version resource
  with `winresource` (a build-only dependency).
- Windows release builds use the GUI subsystem, so a Start Menu launch opens no console; the
  binary attaches to the parent console only to print CLI output or a startup error.
- Every release ships `SHA256SUMS.txt`, `saio-update-manifest.json` and GitHub SLSA build
  provenance attestations (`actions/attest-build-provenance`). The binaries are unsigned, so
  Windows SmartScreen may ask for confirmation on first launch.

The [auto-update rules](security.md#auto-updates-and-packaged-releases) say how the app checks,
verifies and applies these packages.

### Local packaging

The release workflow builds the release artifacts (see [Cutting a release](#cutting-a-release)),
and the local scripts build the same packages:

- **Regenerate icons** (zero external Python dependencies): `python scripts/generate-icons.py`
  updates `assets/icons/saio-{128,256,512}.png` and `saio.ico` from the vector design
  in `assets/icons/saio.svg`. The transparent SVG contains solid-color paths with absolute
  `M`, `L`, `Q` and `Z` commands. The READMEs and the in-app brand emblem use the same SVG.
  The Windows ICO fits the logo to its canvas with uniform scaling and transparent gaps;
  PNG assets keep the SVG canvas margins.
  Run `python -B scripts/test_generate_icons.py` to check transparency and packaged icons.
- **Windows**: `cargo build --release --locked` then `pwsh ./scripts/package-windows.ps1` produces
  `dist/saio-<ver>-x86_64-pc-windows-msvc.zip` and, when Inno Setup 6 (`ISCC.exe`) is installed,
  `dist/saio-<ver>-x86_64-setup.exe` (supporting both per-user and global installation).
- **Linux (x64)**: `cargo build --release --locked` then `bash ./scripts/package-linux.sh` produces
  `dist/saio_<ver>_amd64.deb` and `dist/saio-<ver>-x86_64-unknown-linux-gnu.tar.gz`.

## Branches

| Branch | Lifetime | Purpose |
| --- | --- | --- |
| `main` | permanent | Stable releases only. Every commit on it is a released or about-to-be-released stable version. |
| `develop` | permanent | Default branch. Ongoing integration; dev and alpha tags are cut here. |
| `release/X.Y` | short | Stabilizes `X.Y.0` (beta, rc, final version bump), from `develop`, merged into `main`. |
| `hotfix/X.Y.Z` | short | Urgent fix of a stable release, from `main`, merged into `main`. |

- Every pull request and the back-merge of `main` into `develop` use a **merge commit**, so
  the history the release notes read stays intact.
- The `PR policy` check refuses any PR into `main` that does not come from `release/*` or
  `hotfix/*`.

## Release notes

Release notes are generated from the
[Conventional Commits](../CONTRIBUTING.md#commits-and-pull-requests) subjects by
[git-cliff](https://git-cliff.org/) (`orhun/git-cliff-action`, pinned by commit, CI only) with
[`cliff.toml`](../cliff.toml): breaking changes first, then Features, Bug fixes, Performance,
Security and Documentation. Other types are left out unless breaking. The GitHub Releases are
the changelog.

## Cutting a release

Every release follows the same steps: set the version, merge, tag. Pushing the tag runs
[`.github/workflows/release.yml`](../.github/workflows/release.yml), which checks that the tag
matches `Cargo.toml`, builds and smoke-tests Windows and Linux, writes
`SHA256SUMS.txt` and `saio-update-manifest.json`, attests build provenance and
creates the release.

To bump the version, edit `version` in `Cargo.toml` and run `cargo check` so `Cargo.lock`
follows. Commit as `chore(release): X.Y.Z-stage.N`.

### dev and alpha (from `develop`)

```sh
git switch -c chore/release-0.1.0-alpha.2 develop   # bump Cargo.toml, PR into develop
# after the PR merges:
git switch develop && git pull
git tag -a v0.1.0-alpha.2 -m "SAIO 0.1.0-alpha.2"
git push origin v0.1.0-alpha.2
```

The workflow publishes it directly as a **Pre-release**. It never becomes Latest.

### beta and rc (on `release/X.Y`)

```sh
git switch -c release/0.1 develop
# bump Cargo.toml to 0.1.0-beta.1 and commit on the release branch
git tag -a v0.1.0-beta.1 -m "SAIO 0.1.0-beta.1"
git push origin release/0.1 v0.1.0-beta.1
```

Only fixes land on the release branch (PRs from `fix/*` into `release/0.1`). Bump to
`-beta.N` or `-rc.N` and tag again as needed.

### stable

1. On `release/X.Y`, bump to `X.Y.0` (no suffix) and open a PR into `main`. Merge it with
   a merge commit once CI is green.
2. Tag the merge commit on `main`:

   ```sh
   git switch main && git pull
   git tag -a vX.Y.0 -m "SAIO X.Y.0" && git push origin vX.Y.0
   ```

   The workflow refuses a stable tag that is not on `main`.
3. **Approval.** The workflow creates the release as a **Draft**. Review the notes and the
   assets on GitHub, then publish it, keeping **Set as the latest release** checked:

   ```sh
   gh release edit vX.Y.0 --draft=false --latest
   ```

   Nothing reaches users until this step. The Draft is the approval gate.
4. Merge `main` back into `develop` (merge commit) and delete `release/X.Y`. Bump `develop`
   to the next pre-release (for example `X.(Y+1).0-alpha.1`) when work on it starts.

### hotfix

Branch `hotfix/X.Y.Z` from `main`, fix, bump to `X.Y.Z`, PR into `main` (merge commit),
then tag and approve as for a stable release, and merge `main` back into `develop`.

### Dry run

Run the **Release** workflow by hand (`gh workflow run release.yml --ref <branch>`). It
builds everything and creates a Draft from that branch without a tag. Delete the Draft
afterwards (`gh release delete vX.Y.Z-stage.N`); drafts are not published and can be
deleted.

## Immutability

- Version tags (`refs/tags/v*`) are protected by a repository ruleset that blocks updates
  and deletion for everyone. A pushed tag is final.
- Immutable Releases are enabled on the repository: once published, a release's tag and
  assets cannot change. The workflow also refuses to touch a published release, and only
  updates a Draft.
- A mistake is never fixed by moving a tag or replacing assets; it is fixed by a new
  version.

## Update channels

The in-app updater ([auto-updates](security.md#auto-updates-and-packaged-releases)) reads
the 10 newest entries of the repository's `/releases` API, ignores drafts, and offers the
newest release whose stage ranks at least as high as the installed one:

- a stable build sees only stable releases (and never one GitHub flags as a pre-release);
- an alpha build sees alpha, beta, rc and stable; a beta build sees beta, rc and stable;
- a dev build sees everything.

GitHub's `/releases/latest` lists only stable releases, so the updater picks the channel from
the list itself. It calls the API without credentials, so the repository must be public.

## Rollback

Published versions are immutable, so a rollback is a **fix forward**:

1. Edit the bad release's notes with a warning at the top (notes stay editable), so
   anyone reading it or the in-app Release Notes knows to skip it.
2. Revert or fix the change (`hotfix/*` for a stable release, `fix/*` into `develop` or
   the release branch for a pre-release).
3. Release the next version (`X.Y.Z+1`, or the next `-stage.N`). The updater offers it to
   everyone on that channel, including users who already installed the bad one.

Users who need the previous build right away can download it from its release page; every
old release and its checksums stay available. Never delete a published release or its tag.

## Repository settings

These are configured on GitHub:

- Default branch `develop`; merge commits only at repository level, automatic head-branch
  deletion after merge, and the update-branch button enabled.
- Ruleset on `main`: no deletion or force-push, changes through a pull request with merge
  commits only, required `CI` checks and `PR policy` passing on the latest base branch (strict
  status checks), and all review threads resolved. Repository admins may bypass for emergencies.
- Ruleset on `develop`: no deletion or force-push, changes through a pull request with merge
  commits only, required `CI` checks and `PR policy` green, and all review threads resolved.
  Repository admins may bypass for emergencies.
- Ruleset on `release/*` and `hotfix/*`: blocks force-pushes while stabilization branches are
  active.
- The tag ruleset (no bypass) and Immutable Releases described under
  [Immutability](#immutability).
- [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) runs on `main`, `develop`,
  `release/**`, and `hotfix/**` pushes and on pull requests, including `cargo-deny`
  (`deny.toml`) for advisories, licenses, bans, and sources.
- Supply-chain and vulnerability controls: Dependabot security and version updates
  ([`.github/dependabot.yml`](../.github/dependabot.yml)), Secret Scanning with Push Protection,
  Private Vulnerability Reporting ([`SECURITY.md`](../SECURITY.md)), and OpenSSF Scorecard
  ([`.github/workflows/scorecard.yml`](../.github/workflows/scorecard.yml)).
