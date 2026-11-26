# Step 2: contracts

> Historical design for the earlier team platform. References to the team mock
> and role matrix describe the earlier revisions of those documents. The active
> local direction is in [ADR-0007](../adr/0007-local-solo-projects.md).

## Intent

Review the complete mocked UI and agree versioned API, event, authorization and
artifact contracts from its domain models, before any backend is built
([ADR-0003](../adr/0003-mock-first-implementation-order.md)). The input is
the Angular mock specification and the models in `apps/web/src/app/core/models.ts`, both removed by [ADR-0008](../adr/0008-native-rust-desktop-app.md) and kept in git history.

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

### Contract location

- Contract-first files in a top-level `contracts/` directory are the source of truth:
  OpenAPI 3.1 for REST, JSON Schema 2020-12 for events and artifacts. Each app generates
  and commits its own types from them, and `task contracts:check` fails on drift
  ([ADR-0006](../adr/0006-contract-source-of-truth.md)).

### Session

- `GET /api/v1/session` returns the `Session` shape: `user` (with the organization role),
  `organization` and the actor's own project `memberships`. It is read-only and describes
  the actor for the UI; it grants nothing. Every other request re-derives the actor and
  access from the server-side session cookie, never from this response or any client field.
- Without a valid session every endpoint, including this one, answers `UNAUTHENTICATED`
  (HTTP 401), a new error code. Sign-in and sign-out (`POST` and `DELETE /session`) are
  specified with the authentication work at step 3.

### Resource fields

- **`WorkflowTransition.artifact_id: string | null`**: the artifact version the transition
  produced or was decided on (for example the `ExecutionPlan` behind `AWAITING_APPROVAL`);
  `null` when none. One id, matching `agent_run_id`; the artifact's own provenance links the rest.
- **`Approval.decision_authority`**: `{ organization_role: Role; project_role: Role | null;
  permissions: string[] } | null`, a snapshot taken when the decision is made. `permissions`
  lists what the decision relied on (`approval.grant`, plus `project.manage` for a persistent
  grant). `null` while pending. A later role change never rewrites it; the audit event
  records the same snapshot.
- **`Model.availability: 'available' | 'unavailable' | 'unknown'`**: from the provider's
  model listing and connection status. Routing selects only `available` models (fail closed).
  A model past `retires_at` is `unavailable`; deprecation stays in `retires_at`. A model of a
  disabled connection is `unavailable` too; a rate-limited connection does not change it.
- **`ProjectMember.role: 'developer' | 'reviewer' | 'viewer'`** (`ProjectRole`). Owner and
  Admin are organization roles, never project roles. `GET /projects/{id}/members` also lists the
  Owners and Admins who reach the project, as `{ role: null, organization_role: Role, ... }`;
  every entry carries `organization_role`. The per-member approval switch exists only where
  `role` is `developer`.

### Paging and filters (audit and notifications)

- Keyset paging with an opaque `cursor`. Request: `limit` (default 50, 1 to 200) and
  `cursor`. Response: `{ items, next_cursor }`, where `next_cursor` is `null` on the last page.
  The same envelope is used by any other list that adopts paging.
- Order is fixed and stable: newest first by (`occurred_at`, `id`) for audit and
  (`created_at`, `id`) for notifications. Those keys never change, so a page never repeats
  or skips an item; new items appear only before the first page.
- A cursor is bound to the filters it was issued with; reusing it with other filters, or a
  malformed one, answers `VALIDATION_FAILED`.
- Filters apply after authorization scoping, so they never widen access. A filter naming a
  project the actor cannot read returns an empty page.
- `GET /audit` filters: `project_id`, `actor_kind`, `actor_id`, `action`, `result`,
  `target_kind`, `target_id`, `task_id`, `workflow_run_id`, `correlation_id`,
  `occurred_after`, `occurred_before` (both inclusive), and `q`, a case-insensitive substring
  match over `action`, the actor label, the target label and `id`.
- `GET /notifications` filters: `unread` (boolean), `kind`, `project_id`. The response adds
  `unread_count`: every unread notification the actor can read, ignoring filters, so the
  shell badge needs no full list.
- `project_id=organization` selects organization-level items (`project_id` null) in both
  lists. It is a reserved value, never a project id. Owners and Admins get them; for everyone
  else the page is empty, like any project the actor cannot read.

### Notification read state and delivery

- Read state is per recipient: `read_at` is `null` while unread. `POST /notifications/read`
  takes `{ ids, read }` (1 to 200 ids) or `{ all: true, up_to }`, which marks read every own
  notification created at or before `up_to`, so one that arrived after the person looked
  stays unread.
- Marking is idempotent: marking read keeps the first `read_at`, marking unread sets `null`.
  With `ids` it is all or nothing: an id that is not the actor's answers `NOT_FOUND` and
  nothing changes.
- Notifications are created by the backend from domain events in the outbox
  ([ADR-0004](../adr/0004-postgres-authority-and-job-dispatch.md)), one per recipient and
  source event, with a unique key on (recipient, source event id, kind) so a relay retry
  never duplicates one. Recipients are resolved with their current access.
- The stored notification is the in-app channel. It is pushed to the recipient's own
  WebSocket connections as `notification.created`, and read changes as
  `notification.read_changed`; push is a convenience, and after reconnect the UI refetches.
- External channels (email, Slack, Discord, webhook, desktop) are `NotificationProvider`
  jobs, at least once, keyed by (notification id, channel). A channel without an adapter
  cannot be switched on (`VALIDATION_FAILED`). Delivery status is not part of the v1 contract.

### Authorization

- **Persistent approval: Accepted.** A `persistent` decision needs a request whose
  persistence is `persistent` and an actor with both `approval.grant` and `project.manage`.
  Approving a persistent request once needs only `approval.grant`.
- **Platform configuration: Accepted.** Every organization member reads platform settings,
  secret references (references only), plugins and health. Editing needs `platform.manage`
  (`secret.manage` for references). Hard system policy has no field.
- **No role cascade.** Organization and project roles are independent. Owner and Admin are
  organization roles that reach every project; project roles are Developer, Reviewer and
  Viewer. Changing an organization role never rewrites project memberships; demoting an
  Owner or Admin removes organization-wide reach at once and leaves their explicit
  memberships. Removing a member from the organization ends all their memberships.
- **No Developer self-approval.** A Developer with `approval.grant` cannot approve a gate in
  a workflow run they started (`PERMISSION_DENIED`); they may reject it. Owners and Admins
  may, so a solo installation (a team of one Owner) still works. This needs
  `WorkflowRun.started_by_user_id: string | null` (`null` when the system started the run).
  Details in [security.md](../security.md#approvals).

## Acceptance criteria

- A versioned REST contract covers every `SaioApi` method, with resource, verb, path,
  request, response, permission and error codes (the table in the removed Angular mock specification
  was the starting point).
- An event contract covers the domain events and the live updates the UI consumes,
  including resync after reconnect ([ADR-0004](../adr/0004-postgres-authority-and-job-dispatch.md)).
- An authorization contract settles the role-to-permission matrix
  ([security.md](../security.md#roles-and-permissions)).
- Artifact schemas exist for each versioned output (`ManagerAnalysis.v1` through
  `CompletionReport.v1`) with the metadata and provenance fields in architecture.md.
- Every field the mock uses is either in a contract or explicitly dropped.
- No contract text depends on mock-only behavior (scripted tests, simulated runs).

## Mock follow-ups for Step 2

Applied to the Step 1 models and mock.

- `getSession`: documented as `GET /session`; `UNAUTHENTICATED` is in `ApiErrorCode` with its
  translation in every catalog. The mock has no sign-in, so it never raises it.
- `WorkflowTransition.artifact_id`: seeded on the transitions that produced an artifact the
  run has, and shown as a link in the run timeline.
- `Approval.decision_authority`: filled by `approve` and `reject`.
- `Model.availability`: seeded with `available`, `unavailable` and `unknown` models; the
  registry shows what the backend reports instead of deriving it from the connection.
- `listAuditEvents` and `listNotifications`: take `limit`, `cursor` and the filters, return
  `{ items, next_cursor }` (plus `unread_count` for notifications). The audit page and the
  shell badge no longer filter or count in the browser; both lists have "load older".
- `markNotifications`: accepts `{ all: true, up_to }`; the Notifications page uses it with the
  time the inbox was loaded.
- `WorkflowRun.started_by_user_id`: `approve` answers `PERMISSION_DENIED` when a Developer
  approves a gate in a run they started. The `team-developer-approver` scenario exercises it
  (the Atlas dependency gate, run `r-2`); the Approvals page disables Approve and says why.
  Run `r-9` is started by the system (`null`).
- Project member roles: `ProjectRole` is Developer, Reviewer or Viewer, and the member list
  shows Owners and Admins with `role: null` plus their `organization_role`.

## Unresolved questions

- None blocking. The rest of the role-to-permission matrix in
  [security.md](../security.md#roles-and-permissions) stays Proposed until the authorization
  contract is written; only the rules above are settled.
