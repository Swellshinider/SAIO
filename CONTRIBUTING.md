# Contributing to SAIO

Read [`AGENTS.md`](AGENTS.md) and the docs it links before changing code. The
rules there apply to people and AI assistants alike.

## Workflow

1. Do not work on `main`. Branch with a prefix: `feature/`, `bugfix/`, `docs/`,
   `refactor/`, `test/` or `chore/`.
2. Keep the change small and limited to the task. No unrelated refactors.
3. Run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and
   `cargo test --locked` before pushing.
4. Open a pull request. Do not bypass branch protection or required checks.

## Commits and pull requests

- Subjects use `type(scope): summary`, with `type` one of `feat`, `fix`, `docs`,
  `perf`, `security`, `ci`, `refactor`, `test`, `chore`.
- PRs are squash-merged, and the title drives the release-note label.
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

## Architecture decisions

A decision with long-term impact needs an ADR in [`docs/adr/`](docs/adr/README.md).
Use the template there and add it to the index.

## Security

Never commit secrets, `.env` files or credentials. Report vulnerabilities through
the repository's private GitHub security advisory reporting, not a public issue.

## License

By contributing you agree that your work is licensed under the
[AGPL-3.0](LICENSE).
