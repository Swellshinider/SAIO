# Local development

Task is the stable command interface. Behind it, `pnpm` runs the Angular app and
`uv` will run the Python app, each respecting its lockfile. Run `task --list` to see
what exists in the current step.

## Requirements

Current step (mocked UI):

- [Node.js](https://nodejs.org/) and [pnpm](https://pnpm.io/) (the version is pinned by
  `packageManager` in `apps/web/package.json`; dependency versions are in the lockfile);
- [Task](https://taskfile.dev/).

From the backend step (step 3), also:

- [Docker](https://www.docker.com/) with the Compose plugin;
- [Python](https://www.python.org/) and [uv](https://docs.astral.sh/uv/).

## Run from source

SAIO is not published as a package or image, so it runs from a clone.

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
task web:dev
```

`task web:dev` installs the web dependencies from the lockfile, then serves the mocked
Angular UI with the Angular dev server (by default at `http://localhost:4200`). There
is no backend and no Docker; every action is a simulation and no agent runs. Before
pushing, run `task check` (see [CONTRIBUTING.md](../CONTRIBUTING.md)).

## Commands

Commands are introduced as their component is built. This table is the single list of
them.

| Command | Purpose | Arrives with |
| --- | --- | --- |
| `task web:dev` | Run the mocked Angular UI locally, no Docker. | Step 1 |
| `task web:check` | UI tests, i18n validator tests, lint and build. | Step 1 |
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
apps/api   Python API and worker (from step 3, not present yet)
apps/cli   future command-line client (not present yet)
contracts/ OpenAPI and JSON Schema contracts (from step 2, ADR-0006)
docs/      documentation and ADRs
Taskfile.yml
```

## The mock-data boundary

Step 1 builds every user-facing area against local, typed mock data. The step's
acceptance criteria and the mock API are in [agents/mock-ui.md](agents/mock-ui.md).

- Components depend on a data-access interface, never on mock data directly. The real
  API replaces the mock implementation without screen rewrites.
- Mock models map to the versioned REST resources, live events and errors described in
  [architecture.md](architecture.md#api), because step 2 turns them into contracts.
- Mocked actions are identifiable as simulations. They never call live providers or
  imply a backend operation happened.
- Scenarios cover solo and team use, role-restricted actions, pending approvals,
  concurrent runs, and empty, loading, success and error states.
- Hiding an action for a role is UX only. The real backend enforces authorization.

### Where it lives in `apps/web`

```text
src/app/core/models.ts          typed domain models, one per REST resource
src/app/core/saio-api.ts        SaioApi: the data-access boundary components inject
src/app/core/permissions.ts     UI-only role gating (mirrors the proposed matrix)
src/app/core/flow/              pure flow layout, editing, validation, history, simulation and YAML helpers
src/app/core/mock/              MockSaioApi and scenario fixtures
src/app/layout/sidebar/         main navigation: collapsible, resizable, state saved locally
src/app/app.config.ts           the only place that wires MockSaioApi to SaioApi
src/app/pages/<area>/           one folder per area; every area has a page
public/i18n/{en,pt-BR,es}.json  Transloco catalogs
scripts/validate-i18n.mjs       catalog validator behind `task i18n:validate`
```

- Model fields are snake_case to match the REST resources, so step 2 needs no mapping layer.
- ESLint forbids importing `mock/` anywhere under `src/app` except `app.config.ts`, the
  mock itself and specs.
- The mock enforces permissions and conflicts like the real backend must, so UI gating
  is tested against real refusals.
- Failures are `ApiError` objects with a machine-readable `code`; the UI translates the
  code. The codes (`ApiErrorCode` in `models.ts`) are `PERMISSION_DENIED`, `NOT_FOUND`,
  `CONFLICT`, `VALIDATION_FAILED` and `INTERNAL_ERROR`.
- A simulation banner is always visible while the mock is active. Its scenario selector
  switches between solo and team roles, `empty`, `loading` (never resolves) and `error`,
  then reloads the app. State is in memory and resets on reload.
- The sidebar collapses to an icon rail with the toggle on its right border and resizes by
  dragging that border (200-420 px) or with the arrow, Home and End keys. Width and collapsed
  state are saved in `localStorage` under `saio.sidebar`; it is a per-browser convenience only.
  New areas get their nav entry, with an icon path, in `core/areas.ts`.
- Text inside mock records (project names, rationales) stands in for backend data and is
  not translated. Agent role ids and permission scopes are shown as identifiers.

## Frontend conventions

- Angular components use `templateUrl` and `styleUrl` with sibling `.html` and `.scss`
  files. No inline templates or styles.
- Angular CDK provides accessible behaviour; looks come from our own SCSS design tokens.
- All user-facing text uses Transloco. Catalogs: `en`, `pt-BR`, `es`. A key is done only
  when all three have a real translation and `task i18n:validate` passes. The validator
  fails on a missing or extra key, an empty or non-string value, a different set of
  `{{placeholders}}`, and a translation identical to English (unless the key is listed in
  `ALLOWED_IDENTICAL` in the script). Its own tests run in `task web:check`.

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
