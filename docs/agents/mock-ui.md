# Step 1: mocked UI

## Intent

Build every user-facing area of the control and observability surface against typed
local mock data, so the product shape is reviewed before backend cost is spent and the
mock models can become the Step 2 contracts. No backend, no live provider calls, no
Docker. Nothing here executes an agent.

## Accepted decisions

From [ADR-0003](../adr/0003-mock-first-implementation-order.md) and the mock-data
boundary in [development.md](../development.md#the-mock-data-boundary):

- Components depend on the `SaioApi` interface, never on mock data. Only
  `app.config.ts` wires `MockSaioApi`; ESLint enforces it.
- Model fields are snake_case and map to REST resources, so Step 2 needs no mapping layer.
- Mocked actions are marked as simulations. A simulation banner is visible while the
  mock is active, with a scenario selector.
- The mock enforces permissions and conflicts like the real backend must
  (`PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT`, `VALIDATION_FAILED`). Hiding an action
  in the UI is UX only.
- Failures are `ApiError` objects with a machine-readable `code`; the UI translates it.
- State is in memory and resets on reload. Text inside mock records is not translated.

## Acceptance criteria

- All 12 areas are navigable and exercise their main interactions: dashboard,
  projects, tasks, workflows, agents, providers, approvals, artifacts, audit, team,
  notifications and platform.
- Scenarios cover solo and team use and every role: `solo`, `team-admin`,
  `team-developer-approver`, `team-developer`, `team-reviewer`, `team-viewer`, plus
  `empty`, `loading` (never resolves) and `error` (every call except `getSession` answers a
  retryable `INTERNAL_ERROR`).
- Role-restricted actions are hidden or disabled by the matrix in
  `core/permissions.ts` and refused by the mock with a real error code.
- The simulation banner is always visible; no screen implies a backend operation happened.
- No live provider calls and no secret values: only `secret://` references.
- Every user-facing key exists in `en`, `pt-BR` and `es` and `task i18n:validate` passes.
- `task check` passes: unit tests, i18n validator tests, lint and build.

## Mock API

Methods of `SaioApi` (`apps/web/src/app/core/saio-api.ts`) and the REST resource each
one maps to. Permission is the one the mock checks. Audit event is the action the mock
records on success; reads are never audited, and a dash means none. A resource that is
not readable by the actor answers `NOT_FOUND`. The Step 2 decisions in
[contracts.md](contracts.md#accepted-decisions) are applied to the mock
([follow-ups](contracts.md#mock-follow-ups-for-step-2)); lists that page take `limit` and
`cursor` and answer `VALIDATION_FAILED` for a bad one.

| Resource | Verb and path | Permission | Error codes | Audit event |
| --- | --- | --- | --- | --- |
| Session | `GET /session` | any signed-in person | - (`UNAUTHENTICATED` once there is a sign-in) | - |
| Organization members | `GET /organization/members` | any (addresses need `organization.manage`) | - | - |
| | `PATCH /organization/members/{user_id}` | `organization.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `organization_member.role_changed` |
| | `DELETE /organization/members/{user_id}` | `organization.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `organization_member.removed` |
| Invitations | `GET /organization/invitations` | `organization.manage` | `PERMISSION_DENIED` | - |
| | `POST /organization/invitations` | `organization.manage` | `PERMISSION_DENIED`, `VALIDATION_FAILED`, `CONFLICT` | `invitation.created` |
| | `DELETE /organization/invitations/{id}` | `organization.manage` | `PERMISSION_DENIED`, `NOT_FOUND` | `invitation.revoked` |
| Account | `PATCH /account` | own account | `VALIDATION_FAILED` | `account.updated` |
| | `GET /account/notification-preferences` | own account | - | - |
| | `PUT /account/notification-preferences` | own account | `VALIDATION_FAILED` | `account.notification_preferences_updated` |
| Notifications | `GET /notifications` with `limit`, `cursor`, `unread`, `kind`, `project_id` | own, readable projects | `VALIDATION_FAILED` | - |
| | `POST /notifications/read` with `{ ids, read }` or `{ all, up_to }` | own | `NOT_FOUND`, `VALIDATION_FAILED` | - |
| Agent profiles | `GET /agent-profiles`, `GET /agent-profiles/{id}` | any | `NOT_FOUND` | - |
| | `POST /agent-profiles` | `agent.manage` | `PERMISSION_DENIED` | `agent_profile.created` |
| | `PATCH /agent-profiles/{id}` | `agent.manage` | `PERMISSION_DENIED`, `NOT_FOUND` | `agent_profile.edited`, `.enabled` or `.disabled` (the new version's change) |
| Workflow definitions | `GET /workflow-definitions`, `GET /workflow-definitions/{id}` | any | `NOT_FOUND` | - |
| | `POST /workflow-definitions` | `agent.manage` | `PERMISSION_DENIED`, `VALIDATION_FAILED` | `workflow_definition.created` |
| | `PUT /workflow-definitions/{id}` | `agent.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` (template), `VALIDATION_FAILED` | `workflow_definition.updated` |
| Providers | `GET /providers`, `GET /providers/{id}` | any | `NOT_FOUND` | - |
| | `POST /providers/{id}/test` | `provider.manage` | `PERMISSION_DENIED`, `NOT_FOUND` | `provider.tested` |
| | `PATCH /providers/{id}` | `provider.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `VALIDATION_FAILED`, `CONFLICT` | `provider.updated` (when a field changed) |
| Models | `GET /models` (with `availability`) | any | - | - |
| Projects | `GET /projects`, `GET /projects/{id}` | `project.read` | `NOT_FOUND` | - |
| | `POST /projects` | `project.manage` | `PERMISSION_DENIED` | `project.created` |
| Project members | `GET /projects/{id}/members` (Owners and Admins with `role: null`) | `project.read` | `NOT_FOUND` | - |
| | `PATCH /projects/{id}/members/{user_id}` | `project.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `approval_grant.changed` |
| Repositories | `GET /projects/{id}/repositories` | `project.read` | `NOT_FOUND` | - |
| Tasks | `GET /tasks`, `GET /tasks/{id}` | `project.read` | `NOT_FOUND` | - |
| | `POST /tasks` | `task.manage` | `PERMISSION_DENIED`, `NOT_FOUND` | `task.created` |
| | `PATCH /tasks/{id}` | `task.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `task.updated` (only when something changed) |
| | `POST /tasks/{id}/sync` | `task.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `task.synced` |
| Workflow runs | `GET /workflow-runs`, `GET /workflow-runs/{id}` | `project.read` | `NOT_FOUND` | - |
| | `POST /workflow-runs` with `{ task_id }` | `workflow.execute` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `workflow_run.created` |
| | `POST /workflow-runs/{id}/pause\|resume\|cancel` | `workflow.execute` (`workflow.cancel` for cancel) | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `workflow_run.<new state, lowercase>` |
| Approvals | `GET /approvals` | `project.read` | - | - |
| | `POST /approvals/{id}/approve` with `{ persistence }` | `approval.grant` (persistent scope also needs `project.manage`; not for a Developer's own run) | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `approval.approved` |
| | `POST /approvals/{id}/reject` | `approval.grant` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `approval.rejected` |
| Artifacts | `GET /artifacts`, `GET /artifacts/{id}` | `project.read` | `NOT_FOUND` | - |
| Audit | `GET /audit` with `limit`, `cursor`, `q` and the filters in [contracts.md](contracts.md#paging-and-filters-audit-and-notifications) | `audit.read` | `PERMISSION_DENIED`, `VALIDATION_FAILED` | - |
| Platform settings | `GET /platform/settings` | any | - | - |
| | `PATCH /platform/settings` | `platform.manage` | `PERMISSION_DENIED`, `VALIDATION_FAILED` | `platform.settings_updated` |
| Secret references | `GET /secret-references` | any | - | - |
| | `POST /secret-references` | `secret.manage` | `PERMISSION_DENIED`, `VALIDATION_FAILED`, `CONFLICT` | `secret_reference.created` |
| | `DELETE /secret-references/{id}` | `secret.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `secret_reference.deleted` |
| Plugins | `GET /plugins` | any | - | - |
| | `PATCH /plugins/{id}` | `platform.manage` | `PERMISSION_DENIED`, `NOT_FOUND`, `CONFLICT` | `plugin.enabled`, `plugin.disabled` |
| Platform health | `GET /platform/health` | any | - | - |
| | `POST /platform/health/checks` | `platform.manage` | `PERMISSION_DENIED` | `platform.health_checked` |

Seeded history in `apps/web/src/app/core/mock/audit.ts` also carries `approval.requested`, agent
profile version changes, `provider.credential.updated` and `tool.call` events. Action names
are defined in `apps/web/src/app/core/mock/mock-saio-api.ts`, and for approval decisions and
grant changes (`approval.approved`, `approval.rejected`, `approval_grant.changed`) in `core/mock/audit.ts`.

### Rules the mock enforces

- **Approvals.** `approve(id, persistence = 'one_time')`. A `persistent` decision is
  allowed only when the request's own persistence is `persistent` and the person holds
  `approval.grant` and `project.manage`; the decision is stored as
  `granted_persistence`; otherwise a `persistent` decision answers `PERMISSION_DENIED`
  ([security.md](../security.md#approvals)). A decided request answers `CONFLICT`. A
  Developer cannot approve a gate in a run they started (`WorkflowRun.started_by_user_id`;
  `PERMISSION_DENIED`) but may reject it; Owners and Admins may approve their own. A
  decision stores `decision_authority`: the organization and project role and the
  permissions it relied on.
- **Team.** Addresses come only with `organization.manage`, otherwise `email: null`. An
  Admin never acts on an Owner or grants Owner (`PERMISSION_DENIED`); nobody changes or
  removes themselves (`CONFLICT`), so the last Owner stays. Removing a member also ends
  their project memberships. An invitation lasts 7 days, only an Owner invites an Owner,
  and no email is sent. A role change does not cascade to project roles.
- **Account.** A person changes only their own display name (a blank one answers
  `VALIDATION_FAILED`); the address comes from their sign-in and the role from an Owner
  or Admin.
- **Notifications.** Only the actor's own: readable projects, and organization-level
  alerts only for Owners and Admins. An id that is not theirs answers `NOT_FOUND` and
  nothing changes. Only the in-app channel has an adapter, so another channel set on
  answers `VALIDATION_FAILED`; a kind switched off in-app is no longer delivered. The list is
  keyset-paged, newest first, and `unread_count` ignores the filters; the shell badge reads it
  with `limit: 1`. `{ all, up_to }` marks read only what arrived by `up_to`.
- **Audit.** Keyset-paged newest first. Scoping runs before the filters, so a filter never
  widens access. A cursor is bound to its filters; reusing it with others, or a malformed
  one, answers `VALIDATION_FAILED`.
- **Models.** `availability` is `unavailable` for a model of a disabled connection or past
  `retires_at`, otherwise what the fixture says (`available`, `unavailable` or `unknown`).
- **Providers.** `updateProvider` accepts `enabled` and a `secret_ref` that must be a
  `secret://` reference; a pasted key answers `VALIDATION_FAILED`, a secret on a native
  client `CONFLICT`. Secret values are never part of any response. `testProvider` is
  scripted: no provider is called; a connection with a failing check keeps its status,
  any other becomes `available`.
- **Tasks and runs.** An external task accepts only a `status` change and answers
  `CONFLICT` for other fields; `sync` is for external tasks only. A run cannot start
  for a done, already running or blocked task, and a task cannot be marked done with an
  active run or in progress while blocked (`CONFLICT`).
- **Artifacts.** The list returns every version without content; the detail adds the
  structured `content` and the `markdown` view of one version. Versions of one artifact
  share a `lineage_id` and finalized versions are never edited. The version diff and
  the JSON and Markdown exports are derived in the UI from the detail.
- **Audit.** Newest first. An event names the actor (person, agent or system, with the
  name recorded at the time), action, target, result (`success`, `denied`, `failure`),
  the permission checked, the reason, and the task, workflow run, agent run, model and
  correlation id it belongs to. Sensitive details are absent and `redacted` is true. The
  log is append-only. Owners and Admins read everything, including events with no
  project; Developers and Reviewers their own projects; a Viewer gets
  `PERMISSION_DENIED`. The server filters and pages; the browser only shows.
- **Platform.** `PATCH /platform/settings` answers `VALIDATION_FAILED` for a
  non-positive limit, a threshold outside 1 to 100, a malformed host or a repeated entry.
  Hard system policy has no field there. `GET /secret-references` returns references
  only (`secret://...`, scope, the providers that use it, whether it resolves).
  `DELETE` answers `CONFLICT` while a provider uses the reference. A plugin whose
  adapter does not exist cannot be enabled (`CONFLICT`). Health checks are scripted and
  probe nothing.
- **Workflow definitions.** Live validation is shared by the UI and the mock (see
  [architecture.md](../architecture.md#editable-workflow-definitions)). Blocking errors
  from create and save answer `VALIDATION_FAILED`; flow screens show their own message
  rather than the generic one. Saving creates a new version; a template answers `CONFLICT`.

## Unresolved questions

None. Paging and server-side filters, role cascade, Developer self-approval, and the
persistent-approval and platform rules are decided in
[contracts.md](contracts.md#accepted-decisions), and the mock follows them
([follow-ups](contracts.md#mock-follow-ups-for-step-2)).
