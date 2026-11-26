# 0006. Contract source of truth

- Status: Superseded by [0008](0008-native-rust-desktop-app.md)
- Date: 2026-11-19

## Context

Step 2 agrees the API, event and artifact contracts before any backend exists
([ADR-0003](0003-mock-first-implementation-order.md)). [ADR-0002](0002-monorepo-layout.md)
left open where shared contracts live, and requires that apps share no source code. The
backend is FastAPI with Pydantic v2, which can emit OpenAPI from code, but no backend code
exists yet and artifact schemas must also be validated outside FastAPI (strict validation
of agent output). The UI is Angular and TypeScript and today owns its own types in
`apps/web/src/app/core/models.ts`.

Code-first (Pydantic emits the schema) would make the contract depend on a backend that
is not written, and would let a backend refactor change the contract silently.

## Decision

- **Contract-first, language-neutral files are the source of truth.** They live in a
  top-level `contracts/` directory, next to `apps/` and `docs/`. It holds specifications,
  not source code, so ADR-0002's rule that apps share no source code still holds.

  ```text
  contracts/
    openapi/saio.v1.yaml              REST API, OpenAPI 3.1, served under /api/v1
    events/<EventName>.v<N>.json      domain and live-update events, JSON Schema 2020-12
    artifacts/<Schema>.v<N>.json      agent artifacts (ManagerAnalysis.v1 ...), JSON Schema 2020-12
  ```

  OpenAPI 3.1 uses JSON Schema 2020-12, so one schema dialect covers all three. Shared
  shapes are referenced with `$ref`, never copied.
- **Generation goes one way: contract to code.** Each app generates its own types from
  `contracts/` and commits the generated output inside the app (TypeScript types in
  `apps/web`, Pydantic models in `apps/api`). Generated files are never edited by hand.
  The generators are chosen and pinned in each app's lockfile when the `contracts:*` Task
  commands land.
- **Drift is a failing check.** `task contracts:check` (part of `task check`) lints the
  contract files, regenerates each app's types and fails on any difference, and fails on a
  breaking change to a published version compared with the default branch. From Step 3, an
  API test also compares the OpenAPI document FastAPI serves with `contracts/openapi`, so an
  undocumented route, field or status code fails CI.
- **Versioning.** The API, each event and each artifact schema are versioned independently.
  A breaking change creates a new version (`/api/v2`, `ApprovalRequested.v2`,
  `ExecutionPlan.v2`); a published version only gains optional fields.

## Consequences

- One reviewable diff in `contracts/` for every contract change, readable by both stacks.
- The UI can move from hand-written models to generated ones before the backend exists.
- Contracts must be written by hand in YAML and JSON Schema, which is slower than letting
  FastAPI emit them.
- A new Task namespace, `contracts:*`, joins those in ADR-0002, and `contracts/` joins the
  repository layout. ADR-0002 deferred this choice to step 2; this ADR completes it and does
  not supersede it.
