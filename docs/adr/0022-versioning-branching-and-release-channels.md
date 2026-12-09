# 0022. Versioning, branching and release channels

- Status: Accepted
- Date: 2026-12-09

## Context

[ADR-0021](0021-packaging-distribution-and-auto-update.md) added packaged GitHub Releases and an
in-app updater, but no rule for what a version means, which branch releases come from, or how a
pre-release differs from a stable one. SAIO is entering Alpha, so pre-releases will be the norm
for a while. The updater read `/releases/latest`, which GitHub fills only with stable releases, so
alpha users would never be offered an update. Plain SemVer also sorts `dev` after `rc`, and a
Debian version `0.1.0-alpha.1` sorts after `0.1.0`.

## Decision

- **SemVer 2.0** with one source of truth, `version` in `Cargo.toml`, starting at
  `0.1.0-alpha.1`. Tags are `vX.Y.Z` or `vX.Y.Z-(dev|alpha|beta|rc).N`; stable versions have no
  suffix. Stages rank `dev < alpha < beta < rc < stable`.
- **Branches:** permanent `main` (stable only) and `develop` (default, integration); short-lived
  `feature/*`, `fix/*`, `release/*` and `hotfix/*`. Squash into `develop`, merge commits into
  `main`. A `PR policy` check enforces Conventional Commit titles and that only `release/*` and
  `hotfix/*` reach `main`.
- **Releases** come only from tag pushes. Pre-releases are published at once as GitHub
  Pre-releases and never marked Latest. Stable tags must be on `main` and are created as a Draft
  that the maintainer publishes, which is the explicit approval and the moment it becomes Latest.
  Environment required reviewers were not used because they need a public repository or
  GitHub Enterprise.
- **Changelog:** git-cliff (`cliff.toml`) turns Conventional Commits into categorized release
  notes. GitHub Releases are the changelog.
- **Immutability:** a tag ruleset blocks updating or deleting `v*` tags with no bypass,
  Immutable Releases is enabled, and the workflow refuses to touch a published release. Rollback
  is fix-forward with a new version.
- **Update channels:** the updater reads `/releases?per_page=10`, skips drafts, and offers the
  newest release whose stage is at least as stable as the installed build. Stable builds also
  skip anything GitHub flags as a pre-release.
- Packages keep the full version in file names; Debian writes `~` for the suffix and the macOS
  bundle uses the numeric core.

The process is documented in [`docs/releasing.md`](../releasing.md).

## Consequences

- Alpha testers get alpha, beta, rc and stable updates; stable users never see pre-releases.
- One new CI-only dependency (`orhun/git-cliff-action`, pinned by commit). No production
  dependency, no Docker.
- Every stable release needs a manual publish step, and every mistake costs a version number.
- The updater only works while the repository is public, since it calls the API without
  credentials.
