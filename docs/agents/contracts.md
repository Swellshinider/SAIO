# Step 2: contracts

## Intent

Review the complete mocked UI and agree versioned API, event, authorization and
artifact contracts from its domain models, before any backend is built
([ADR-0003](../adr/0003-mock-first-implementation-order.md)). The input is
[mock-ui.md](mock-ui.md) and the models in `apps/web/src/app/core/models.ts`.

## Accepted decisions

- Contracts come from the mocked UI's models. Mock models map to REST resources
  (`SaioApi` in `core/saio-api.ts`; resources in [architecture.md](../architecture.md#api)).
- Machine-read agent outputs use versioned schemas; Markdown is never the protocol
  ([architecture.md](../architecture.md#artifacts-and-contracts)).
- API versions, artifact schemas and workflow definitions are versioned independently.
- Errors are machine-readable codes: `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT`,
  `VALIDATION_FAILED`, `INTERNAL_ERROR` (`ApiErrorCode` in `models.ts`).
- The backend derives the actor and access from the session and never trusts
  client-sent role claims ([ADR-0005](../adr/0005-identity-tenancy-roles.md)).

## Acceptance criteria

- A versioned REST contract covers every `SaioApi` method, with resource, verb, path,
  request, response, permission and error codes (the table in [mock-ui.md](mock-ui.md#mock-api)
  is the starting point).
- An event contract covers the domain events and the live updates the UI consumes,
  including resync after reconnect ([ADR-0004](../adr/0004-postgres-authority-and-job-dispatch.md)).
- An authorization contract settles the role-to-permission matrix
  ([security.md](../security.md#roles-and-permissions)) and the rules still marked Proposed.
- Artifact schemas exist for each versioned output (`ManagerAnalysis.v1` through
  `CompletionReport.v1`) with the metadata and provenance fields in architecture.md.
- Every field the mock uses is either in a contract or explicitly dropped.
- No contract text depends on mock-only behavior (scripted tests, simulated runs).

## Unresolved questions

- Session endpoint: `getSession` has no path. Which resource carries the actor,
  organization and project memberships?
- Where shared contracts live: OpenAPI, JSON Schema or generated types
  ([ADR-0002](../adr/0002-monorepo-layout.md)).
- `WorkflowTransition` lacks the related-artifact field that
  [architecture.md](../architecture.md#states) says every transition records.
- `Approval` lacks an explicit effective-authority field: only `decided_by_user_id`
  is stored, and the authority is captured by the audit event.
- `Model` has no availability field, although the model registry lists availability
  ([architecture.md](../architecture.md#providers-and-models)).
- Paging, cursors and server-side filters for audit and notifications.
- Read-state contract for notifications and push delivery.
- Whether an organization role change cascades to project roles.
- The Proposed rules: persistent approval needs `approval.grant` and `project.manage`;
  platform configuration is readable by everyone and editable with `platform.manage`.
