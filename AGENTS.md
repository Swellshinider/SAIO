# SAIO agent instructions

Read the [README](README.md), [specification](docs/agents/specification.md) and
the relevant [architecture](docs/architecture.md), [security](docs/security.md),
[development](docs/development.md) and [documentation](docs/documentation.md) guides
before changing files.

## Working rules

- Inspect the affected code, callers and checks. Follow existing patterns and
  make the smallest complete change.
- Preserve unrelated work and keep credentials and private configuration out of
  source, logs and examples. Explain any required production dependency.
- Update the relevant documentation in the same change. Cover new behavior
  with focused tests and report which checks ran.
- Keep `/help` (`src/saio_help.rs`) and `/config` (`src/config_mcp/` tool schemas, handlers, and
  workflow schema reference) in sync with the app: whenever a change alters user-facing screens,
  settings, shortcuts, slash commands, workflow node kinds, triggers, agent/provider options, or
  configuration schemas, review and update both in the same change before finishing work.
- Clean up after running checks and tests as described in
  [Cleanup](docs/development.md#cleanup): remove scratch directories created during
  the task and leave `target/` intact for incremental Cargo builds.
- Documentation describes the current state only, in the present tense, following
  [docs/documentation.md](docs/documentation.md): no change narrative, no decision
  history, and no warnings about things that do not exist. A lasting decision goes into
  the doc that owns its area; the reasoning for a change goes in its pull request.
- Keep Rust source files at about 1000 lines and never over 1500, splitting a large
  file into a parent and cohesive children as described in
  [Source files](docs/development.md#source-files).
- Use one subagent for Brazilian Portuguese and Spanish localization together.
  Mirror README changes in both translations and keep the language links after
  the introduction in all three.
- Follow the branch, commit and pull request conventions in
  [CONTRIBUTING.md](CONTRIBUTING.md). Merge pull requests with a merge commit, never
  squash or rebase. Wait for manual review before committing
  implementation changes. Opening or merging a pull request needs explicit
  authorization.

## Project context

SAIO is a local workflow tool for a solo developer. One process can open several
projects, each with an exclusive lock. SAIO is a native Rust desktop app drawn with GPUI and GPUI Component (`gpui-kit`, zero WebView), with
real local storage in `<project>/.saio/`. Workflows run on the native Claude Code, Codex and
Antigravity clients through `src/run/`, followed in conversations and listed under Automations. Keep provider calls and network listeners out
of the app itself, start agent processes only through the runner's `Backend`, and never call
a real client from a test (use the fakes in `src/run/fake.rs` and `src/run/tests.rs`).
Dynamic nodes (fan-out, decision, spawn policies) run in `src/run/dynamic.rs`, and plan items and decisions are untrusted agent text.

- `src/store.rs` owns data access and validation, `src/project.rs` the `.saio/`
  directory, lock and copy-from, and `src/model.rs` the domain types. Screens live
  in `src/ui/`, use `Store`, and never open the database themselves.
- `src/run/` is the workflow runner. The engine thread talks to the outside world only
  through `Backend`, so it is tested with a fake. Screens read runs from `Store` and send
  `Runner` commands. `Runner::start` is the one worker that opens its own connection,
  because `prepare` waits on Git and must never run on the UI thread.
- Style with `src/theme.rs` and the shared form helpers in `src/ui/widgets.rs`.
- Confirming the operator's own action (delete, archive, discard, cancel, leaving unsaved
  changes) is a modal over the window, never inline in a header, drawer, card or page. A yes/no
  question uses `confirm::dialog` (`src/ui/confirm.rs`), returned by the screen's
  `render_confirm`. Approvals and questions from agents stay in the conversation and run streams.
- Put user-facing text in `i18n/<language>/<area>.json` for `en`, `pt-BR` and `es`.
  Errors are machine-readable codes translated as `error.<code>`. `cargo test`
  checks that the catalogs match.
- Use cargo for development commands, see the [development guide](docs/development.md).
- SAIO imposes no behaviour restriction of its own: what agents and workflows may do is each
  user's configuration. The working rules in this file (review before committing, approval to
  push or open a pull request) bind whoever develops SAIO and are not product behaviour.
- Real execution must persist workflow state per project. Runtime and tool
  boundaries enforce the [security rules](docs/security.md), including isolated
  workspaces, one-time approvals the user may turn off, bounded retries, versioned machine-readable
  artifacts and redacted logs. No automated check requires paid provider calls.

## Agent guardrails

These rules apply even when the host skips permission prompts (for example `--dangerously-skip-permissions` or auto-approve modes) or would allow leaving the sandbox automatically.

- Before running a command, check whether it is destructive or hard to reverse: deleting or overwriting files, `rm -rf`, `git reset --hard`, `git clean`, `git push --force`, deleting branches or tags, rewriting history, dropping or migrating data, changing permissions, killing processes, installing or removing system packages, publishing, or deploying. Explain what it will do and wait for explicit user approval.
  Routine cleanup of scratch directories created during the current task is exempt from this approval check.
- Never leave the sandbox without explicit user approval, even if the host permits it. If a task needs network access, a tool, a path, or another resource outside the sandbox, say what is needed and why, then ask.
- Approval covers only the specific action it was given for; ask again for each new destructive action or sandbox exit.
- When unsure whether an action is destructive or leaves the sandbox, treat it as if it does.
