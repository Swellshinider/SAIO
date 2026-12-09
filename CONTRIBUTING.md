# Contributing to SAIO

Read [`AGENTS.md`](AGENTS.md) and the docs it links before changing code. The
rules there apply to people and AI assistants alike.

## Workflow

1. Branch from `develop` (the default branch) with a prefix: `feature/`, `fix/`, `docs/`,
   `refactor/`, `test/`, `chore/` or `ci/`. `release/*` and `hotfix/*` follow
   [docs/releasing.md](docs/releasing.md); only they may target `main`.
2. Keep the change small and limited to the task. No unrelated refactors.
3. Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and
   `cargo test --locked` before pushing.
4. Open a pull request. Do not bypass branch protection or required checks.

## Commits and pull requests

- Subjects and PR titles use [Conventional Commits](https://www.conventionalcommits.org/):
  `type(scope): summary`, with `type` one of `feat`, `fix`, `perf`, `docs`, `security`,
  `refactor`, `test`, `chore`, `ci`, `build`, `revert`. Mark breaking changes with `!` or a
  `BREAKING CHANGE:` footer. The `PR policy` check enforces the title.
- PRs into `develop` are squash-merged, so the title becomes the commit and its release-note
  entry. PRs into `main` and back-merges use merge commits.
- A PR explains the change and the reasoning where it is not obvious. Include a
  screenshot for UI changes and link related issues.

## Tests

- Cover new behaviour with tests. Start with the narrowest relevant check, then
  run the wider one.
- Default tests never need live provider credentials or paid provider calls. Use
  mocks or recorded fixtures.
- Do not disable or weaken a failing test to make a change pass.

## Translations

User-facing text lives in `i18n/<language>/<area>.json`. A new key is not done until
`en`, `pt-BR` and `es` all have a real translation, and `cargo test` passes, which
checks keys and placeholders. Errors are machine-readable codes, never translated
strings.

`README.md` is also translated to `README.pt-BR.md` and `README.es.md`. Update all
three together, and keep the language switch after the description in each.

## Dependencies

Do not add a production dependency unless it is needed, and explain why in the PR.
Keep `Cargo.lock` committed and change it only with the dependency.

## Documentation

Documentation describes the current state only. Follow
[docs/documentation.md](docs/documentation.md).

A decision with long-term impact is written, in its current state, into the doc that owns
its area: [architecture](docs/architecture.md), [security](docs/security.md), the
[agent specifications](docs/agents/specification.md) or [releasing](docs/releasing.md).
The reasoning for the change goes in the pull request description.

## Security

Never commit secrets, `.env` files or credentials. Report vulnerabilities through
the repository's private GitHub security advisory reporting, not a public issue.

## License

By contributing you agree that your work is licensed under the
[AGPL-3.0](LICENSE).
