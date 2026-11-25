# SAIO agent instructions

Read the [README](README.md), [specification](docs/agents/specification.md) and
the relevant [architecture](docs/architecture.md), [security](docs/security.md),
[development](docs/development.md) and [decision records](docs/adr/README.md)
before changing files.

## Working rules

- Inspect the affected code, callers and checks. Follow existing patterns and
  make the smallest complete change.
- Preserve unrelated work and keep credentials and private configuration out of
  source, logs and examples. Explain any required production dependency.
- Update the relevant documentation in the same change. Cover new behavior
  with focused tests and report which checks ran.
- Use one subagent for Brazilian Portuguese and Spanish localization together.
  Mirror README changes in both translations and keep the language links after
  the introduction in all three.
- Follow the branch, commit and pull request conventions in
  [CONTRIBUTING.md](CONTRIBUTING.md). Wait for manual review before committing
  implementation changes. Opening or merging a pull request needs explicit
  authorization.

## Project context

SAIO is a local workflow tool for a solo developer. The target is one process
per project. The current deliverable is an Angular prototype with typed
in-memory data. Show simulation status and keep backend code, provider calls
and agent execution out of the prototype.

- `apps/web/src/app/core/` contains the domain models, `SaioApi` data access
  and mock implementation. Components use `SaioApi`; `app.config.ts` wires the
  mock implementation.
- Use `templateUrl` and `styleUrl` with sibling HTML and SCSS files. Use Angular
  CDK for behavior and the project's SCSS tokens for styling.
- Use Transloco for user-facing text. Keep `en`, `pt-BR` and `es` catalogs in
  sync and verify them with `task i18n:validate`.
- Use Task for development commands and pnpm for web dependencies. Discover
  commands with `task --list` and see the [development guide](docs/development.md).
- Real execution must persist workflow state per project. Runtime and tool
  boundaries enforce the [security rules](docs/security.md), including isolated
  workspaces, one-time approvals, bounded retries, versioned machine-readable
  artifacts and redacted logs. No automated check requires paid provider calls.

## Agent guardrails

These rules apply even when the host skips permission prompts (for example `--dangerously-skip-permissions` or auto-approve modes) or would allow leaving the sandbox automatically.

- Before running a command, check whether it is destructive or hard to reverse: deleting or overwriting files, `rm -rf`, `git reset --hard`, `git clean`, `git push --force`, deleting branches or tags, rewriting history, dropping or migrating data, changing permissions, killing processes, installing or removing system packages, publishing, or deploying. Explain what it will do and wait for explicit user approval.
- Never leave the sandbox without explicit user approval, even if the host permits it. If a task needs network access, a tool, a path, or another resource outside the sandbox, say what is needed and why, then ask.
- Approval covers only the specific action it was given for; ask again for each new destructive action or sandbox exit.
- When unsure whether an action is destructive or leaves the sandbox, treat it as if it does.
