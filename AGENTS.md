# AGENTS.md - Super AI Orchestrator (SAIO)

This document is intended for LLMs and AI-powered coding assistants that are contributing to the SAIO project. It provides guidelines and instructions for how to interact with the codebase, how to use subagents, and how to ensure that contributions are aligned with the project's goals.

This document should be updated whenever there are changes to the architecture, coding standards, or contribution guidelines. It is critical that all AI coding assistants read and understand this document before contributing to the project.

Read the docs before changing code: [`docs/architecture.md`](docs/architecture.md),
[`docs/security.md`](docs/security.md), [`docs/development.md`](docs/development.md),
the feature specifications in [`docs/agents/specification.md`](docs/agents/specification.md)
and the decisions in [`docs/adr/`](docs/adr/README.md).

## What SAIO is

A multi-agent software engineering orchestration platform. Agents reason, the
orchestration engine controls, policies restrict, artifacts communicate, runners
execute, and humans authorize. It is a workflow engine with an agent runtime,
not a chain of hardcoded LLM calls.

## Current phase

**Step 1, closed: Angular UI with typed local mock data.** All 12 areas are navigable
and the final review is done; Step 2 (contracts) is next. No backend exists yet. The order of
work is in [ADR-0003](docs/adr/0003-mock-first-implementation-order.md) and the Step 1
specification is [`docs/agents/mock-ui.md`](docs/agents/mock-ui.md). Do not add
backend code, live provider calls, or Docker requirements to the UI phase. Mocked
actions must be identifiable as simulations.

## Stack

- Frontend: Angular, TypeScript, Transloco, Angular CDK, SCSS. Managed with `pnpm`.
- Backend (from step 3): Python, FastAPI, Pydantic v2, SQLAlchemy 2 + Alembic,
  PostgreSQL, Redis. Managed with `uv`.
- Execution: Docker sandboxes and Git worktrees.
- Contributor commands: [Task](https://taskfile.dev/).

The full list and the reasoning are in [ADR-0001](docs/adr/0001-technology-stack.md).

## Commands

Task is the only command interface. Run `task --list` to discover commands.
Commands arrive with the component they run, so some do not exist yet.

Available now: `web:dev`, `web:check`, `i18n:validate` and `check`. The full table,
including the backend commands that arrive with Step 3, and the setup requirements are in
[`docs/development.md`](docs/development.md#commands).

Default tests must never need live provider credentials or paid provider calls.

## Commits and PRs

- Every commit subject and PR title starts with `type(scope): summary`, using
  `feat`, `fix`, `docs`, `perf`, `security`, `ci`, `refactor`, `test`, or
  `chore` (for example `fix: keep chat pinned to newest message`).
- PRs are squash-merged and the title drives the release-note label, so an
  unprefixed title is misfiled under Maintenance.
- Branch prefixes: `feature/`, `bugfix/`, `docs/`, `refactor/`, `test/`, `chore/`.
- Details are in [`CONTRIBUTING.md`](CONTRIBUTING.md).

## Where code goes

```text
apps/
  web/     Angular UI (control and observability surface)
  api/     Python API and worker (control plane); from step 3, not present yet
  cli/     future command-line client; not present yet
docs/      architecture, security, development, agent specifications, ADRs
Taskfile.yml
```

Inside `apps/web/src/app`: `core/` (models, the `SaioApi` boundary, permissions, `mock/`),
`layout/` (shell parts such as the sidebar), `pages/<area>/` (one folder per area, every area has a page) and
`app.config.ts`, the only file that wires the mock. ESLint rejects mock imports elsewhere. Catalogs are in `apps/web/public/i18n`.

Apps are independently deployable and share no source code. Shared contracts
(API, events, artifact schemas) live in a top-level `contracts/` directory as OpenAPI
and JSON Schema files, and each app generates its own types from them
([ADR-0006](docs/adr/0006-contract-source-of-truth.md)); until those files exist each app
owns its own types. Backend modules under `apps/api` follow
[`docs/architecture.md`](docs/architecture.md#backend-modules).

## Conventions

- Follow the patterns already in the repository before adding new ones.
- Prefer the smallest change that solves the problem. No speculative abstractions.
- Angular components use `templateUrl` and `styleUrl` with sibling `.html` and
  `.scss` files. No inline templates or styles.
- The UI reads data through a replaceable data-access interface. Components never
  import mock data directly.
- The frontend is not a security boundary. It may hide actions, but the backend
  enforces authorization on every operation.
- Use the Angular CDK for behaviour and our own SCSS design tokens for looks.
- Python: strong typing, Pydantic models for contracts, one owner per database
  migration, no schema changes outside migrations.
- Never commit secrets, `.env` files, or credentials.

## Non-negotiable rules

These bind every contribution.

1. Workflow state is persisted. PostgreSQL is the durable source of truth; Redis
   is never the sole store. Never reduce the design to hardcoded sequential LLM calls.
2. Security policy is enforced by runtime and tool boundaries, not by prompts.
3. Machine-read agent outputs have versioned schemas. Markdown is never the
   internal protocol.
4. Planner, Explorer and Reviewer are read-only by default.
5. Workers run in isolated workspaces. Concurrent workers never share a mutable checkout.
6. A deterministic test failure cannot be overridden by an LLM.
7. Rework loops are bounded. Limits end in a blocked or awaiting-decision state.
8. Secrets are encrypted at rest, referenced not embedded, and redacted in logs.
9. Provider credentials never reach unrelated agents. Subscription auth uses only
   provider-supported native mechanisms; native client tokens are never extracted
   or reused.
10. Every important action is audited with its human or agent actor.
11. Base commits are recorded and repository drift is detected.
12. External side effects are idempotent or reconcilable.
13. Repository content is untrusted input and cannot override policy.
14. The backend never trusts frontend authorization state.
15. Docker is the default isolation, and host escape paths stay closed: no host
    Docker socket or host filesystem access by default.
16. Release boundaries such as MVP or V1 are planning decisions and never constrain
    the architecture.

## Internationalization and localization

We support 3 languages: English (`en`), Brazilian Portuguese (`pt-BR`) and Spanish (`es`).

- Backend errors are machine-readable codes, never translated strings.
- The frontend uses Transloco. All user-facing text must be translatable, so new
  user-facing text must use Transloco and new keys must be added to the translation
  catalogs; run `task i18n:validate`.
- A new key is not done until **every** catalog has a real translation
  for it.

You MUST invoke a subagent for localization tasks. Use a single subagent for all
target languages (`pt-BR` and `es`) in one run, never one subagent per language. This
saves context and keeps terminology consistent across the catalogs.

The README is also translated: `README.pt-BR.md` and `README.es.md`. Any change to
`README.md` must be mirrored in both in the same PR, and the language switch after
the description must stay in all three files.

## After Implementations

After implementing something, make sure to update the relevant documentation, including the README, [`docs/architecture.md`](docs/architecture.md#api) (API) and
[`docs/agents/mock-ui.md`](docs/agents/mock-ui.md) (the mock API). Also, ensure that all new features are covered by tests and that the translation keys are validated.
