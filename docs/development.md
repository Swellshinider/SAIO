# Local development

Task is the stable command interface. Behind it, `pnpm` runs the Angular app and
`uv` runs the Python app, each respecting its lockfile. Run `task --list` to see what
exists in the current step.

## Commands

Commands are introduced as their component is built.

| Command | Purpose | Arrives with |
| --- | --- | --- |
| `task web:dev` | Run the mocked Angular UI locally, no Docker. | Step 1 |
| `task web:check` | UI tests, lint and build. | Step 1 |
| `task i18n:validate` | Every key has a real value in `en`, `pt-BR` and `es`. | Step 1 |
| `task infra:up` | Start PostgreSQL and Redis with Docker Compose. | Step 3 |
| `task api:dev` | Run the backend locally against those services. | Step 3 |
| `task db:migrate` | Apply backend migrations. | Step 3 |
| `task stack:up` | Start the full stack with Docker Compose for integration checks. | Step 3 |
| `task check` | Run all checks available in the current step. | Step 1 |

UI commands use the `web:` prefix to match the `apps/web` directory
([ADR-0002](adr/0002-monorepo-layout.md)).

The mocked UI runs without Docker. Compose arrives with the backend and is hidden
behind Task. Default workflows need no live provider credentials.

## Layout

```text
apps/web   Angular UI
apps/api   Python API and worker
apps/cli   future command-line client
docs/      documentation and ADRs
Taskfile.yml
```

## The mock-data boundary

Step 1 builds every user-facing area against local, typed mock data.

- Components depend on a data-access interface, never on mock data directly. The real
  API replaces the mock implementation without screen rewrites.
- Mock models map to the versioned REST resources, live events and errors described in
  [architecture.md](architecture.md#api), because step 2 turns them into contracts.
- Mocked actions are identifiable as simulations. They never call live providers or
  imply a backend operation happened.
- Scenarios cover solo and team use, role-restricted actions, pending approvals,
  concurrent runs, and empty, loading, success and error states.
- Hiding an action for a role is UX only. The real backend enforces authorization.

## Frontend conventions

- Angular components use `templateUrl` and `styleUrl` with sibling `.html` and `.scss`
  files. No inline templates or styles.
- Angular CDK provides accessible behaviour; looks come from our own SCSS design tokens.
- All user-facing text uses Transloco. Catalogs: `en`, `pt-BR`, `es`. A key is done only
  when all three have a real translation and `task i18n:validate` passes.

## Backend conventions (from step 3)

- Pydantic models define contracts; strong typing; async I/O where appropriate.
- All schema changes use Alembic migrations, one owner per migration. Production
  startup never mutates the schema outside migrations.
- Job handlers are idempotent. Transaction boundaries are documented.
- Backend errors are machine-readable codes.

## Testing SAIO itself

| Area | Coverage |
| --- | --- |
| Frontend | component tests, state tests, permission display, workflow visualization, approval interaction, route and primary-interaction coverage for every area, translation validation. |
| Backend | unit, permission, workflow transition, schema validation, provider adapter, failure recovery, idempotency, security. |
| Integration | PostgreSQL, Redis, job dispatch, Docker sandbox, Git worktrees, provider adapter mocks. |
| End to end | A simulated `task -> plan -> approval -> worker -> tests -> review -> PR` workflow. |

The default automated suite makes no paid provider calls. Provider interactions use
mocks or recorded fixtures.

## Documentation to come

Provider adapter, agent profile and workflow development guides, artifact schemas,
production deployment, backup and restore, and troubleshooting are written together
with the code they describe.
