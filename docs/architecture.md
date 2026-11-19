# Architecture

SAIO is a set of cooperating subsystems. This document describes them and the
rules that hold the design together. Security and permissions are in
[security.md](security.md). Decisions and their reasoning are in [adr/](adr/README.md).

This is the target design. Only `apps/web` (mocked UI, step 1) exists today; backend
sections describe the plan. Feature specifications are in
[agents/specification.md](agents/specification.md).

Items marked **Proposed** are defaults awaiting review.

## Principles

> Agents reason. The orchestration engine controls. Policies restrict. Artifacts
> communicate. Runners execute. Humans authorize.
>
> No agent is trusted because of its role. Every action is constrained by explicit
> permissions, validated inputs, structured outputs, execution boundaries and
> auditable state transitions.

1. **Deterministic control, probabilistic reasoning.** Transitions, permission
   checks, retry limits, persistence, concurrency limits and approval requirements
   are plain code. LLMs recommend; the control plane validates.
2. **Structured contracts.** Important agent outputs follow versioned schemas.
   Markdown is generated from them, never parsed as a protocol.
3. **Least privilege.** Each agent gets the minimum permissions for its operation.
4. **Explicit state.** Every workflow transition is persisted and auditable.
5. **Isolation.** Concurrent workers never share a mutable checkout.
6. **Provider independence.** Roles are not coupled to a provider API or model id.
7. **Resumability.** A backend restart does not destroy workflow state.
8. **Human control.** Destructive or externally visible operations support approval gates.
9. **Observable execution.** Meaningful events are visible and stored.
10. **Fail closed.** If permission, policy, provider state or workflow state is
    ambiguous, stop or ask. Never assume permission.

When two designs compete, prefer the one that improves, in order: deterministic
control, auditability, recoverability, explicit permissions, provider independence,
testability, structured contracts, isolation, observability, extensibility. Do not
add abstractions for hypothetical futures; extend along known boundaries.

## System overview

```text
                 Angular UI
                     |
             REST / WebSocket
                     |
+--------------------v---------------------+
|              Python backend              |
|  Project & Task API   Workflow Engine    |
|  Policy Engine        Agent Runtime      |
|  Provider Gateway     Artifact Service   |
|  Sandbox Manager      Git / SCM Gateway  |
+------+----------------------+------------+
       |                      |
  PostgreSQL               Redis
       |
 Artifact storage

           Execution plane
+------------------------------------------+
|        Sandbox / runner pool             |
|  explorer, planner, worker, tester,      |
|  reviewer runtimes (containers/worktrees)|
+------------------------------------------+
```

The control plane and execution plane are logically separate. The backend owns
state and policy. Agents reason about the next action but never own workflow state.

### Backend modules

`apps/api` arrives with step 3 and is not present yet. It will have one module per
concern:

```text
api  auth  projects  tasks  agents  providers  workflows  policies
execution  sandboxes  artifacts  scm  testing  reviews  approvals
knowledge  observability  audit  common
```

Backend work is split by workstream with separate module ownership: identity and
projects; tasks and source control; providers and agents; workflows and approvals;
execution and artifacts. Each database migration has one owner.

## Domain concepts

| Concept | Meaning |
| --- | --- |
| Organization | Top-level tenant. One per installation for now. |
| Project | A managed software project. Has members with project-scoped roles. |
| Repository | A Git repository belonging to a project. A project may have several. |
| Task | Normalized work, from SAIO or an external source. |
| Agent Profile | A versioned, reusable agent configuration. |
| Workflow Definition | A versioned DAG describing how work is done. |
| Workflow Run | One execution of a task through a workflow. |
| Agent Run | One invocation or session of an agent. |
| Artifact | A versioned, hashed product of a workflow stage. |
| Approval Request | A required human decision. |
| Execution Environment | The sandbox, container and worktree used for a run. |
| Policy | Allowed and denied behaviour. |

A project holds: repositories, rules, coding standards, architecture documents,
allowed providers, agent profiles, workflow policies, task sources, secret
references, environment definitions, build and test commands, knowledge, and the
default approval policy.

Records are scoped by `organization_id` and `project_id`; see
[security.md](security.md#tenancy) for the access rules.

### Tasks and task sources

Every external task is normalized into one internal schema. Provider-specific
fields live in `metadata`. Sources: SAIO itself, GitHub Issues, GitLab Issues,
Jira, Linear, Markdown files, and plugins, behind a `TaskSource` interface
(`list_tasks`, `get_task`, `create_task`, `update_task`, `add_comment`, `set_status`).

Normalized fields: `id`, `external_id`, `source`, `project_id`, `title`,
`description`, `acceptance_criteria`, `priority`, `status`, `labels`,
`dependencies`, `blocked_by`, `related_tasks`, `attachments`, `metadata`,
`created_at`, `updated_at`.

## Agents

Agents are reusable profiles, not rigid classes. A profile defines the role, a
model policy, instructions, permissions, limits and an output schema. Users can
create, duplicate, edit, disable and version profiles, and override them per project.
The UI models profiles with `id`, `name`, `description`, `role`, `version`, `enabled`,
`model_policy`, `instructions`, `permissions`, `limits`, `output_schema`, `updated_at`,
`versions` and `project_overrides`; project overrides are read-only in Step 1. Owners
and Admins can manage profiles. Each save or enable/disable change creates a version.

```yaml
agent_profile:
  id: backend-worker
  role: worker
  model_policy: { strategy: user_fixed, provider: openai, model: configured-model, fallbacks: [] }
  instructions: { preset: backend_worker, custom: null }
  permissions:
    filesystem: { read: true, write: true, delete: false, allowed_paths: [backend/**, tests/**] }
    shell: { execute: true }
    git: { read: true, commit: false, push: false }
    network: { mode: restricted }
    secrets: { mode: none }
  limits: { max_turns: 50, max_runtime_seconds: 1800, max_tool_calls: 200, max_instances: 2 }
  output_schema: WorkerReport.v1
```

A profile's `network.mode` and `secrets.mode` use the sets in
[security.md](security.md#capability-areas): `disabled`, `allowlist`, `restricted`,
`unrestricted` and `none`, `selected`, `runtime_injected`.

The Agents area lays out the execution flow from left to right: Manager, Orchestrator,
Explorer, Context Synthesizer, Planner, Human Approval, Worker, Integrator, Tests and
Test Agent (in parallel, as in the default template `wf-software-change`), Reviewer,
Review Synthesizer and Pull Request. Selecting a profile opens its
configuration at `/agents/:id` for its model policy, instructions, permissions
matrix, limits, version history and read-only per-project overrides. A profile with
`limits.max_instances > 1` appears as a stacked card with an `xN parallel` badge and
expands to show its instances.

### Standard roles

SAIO ships templates for these roles. Custom roles are allowed.

| Role | Does | Must not |
| --- | --- | --- |
| Manager | Inspects tasks, finds dependencies and blockers, estimates complexity, suggests or selects the next task (manual, recommendation or automatic mode), emits `ManagerAnalysis`. | Modify source, commit, push, merge or deploy. |
| Orchestrator Agent | Reasons about exploration needs, fan-out, plan decomposition, worker assignment, and responses to test and review failures. | Mutate persisted workflow state. It emits decisions the Workflow Engine validates. |
| Explorer | Read-only investigation with evidence: files, symbols, patterns, constraints, risks, existing and missing tests, open questions. Cites paths and symbols, and line ranges or commits when useful. | Write. Reports suspicious instruction-like content. |
| Context Synthesizer | Combines the task, rules, knowledge and exploration reports into a concise `TaskContext`. | |
| Planner | Produces an `ExecutionPlan`: objective, assumptions, affected areas, changes, dependencies, risks, validation, rollback, execution graph, capability needs. | Write source, mutate the repository, commit, push, run destructive commands. |
| Worker | Implements one plan node in an isolated workspace with only the context it needs. Emits `WorkerReport` and a patch or commit reference. | Share a checkout with another worker. |
| Integrator | Combines worker patches, detects overlap and conflicts, builds the candidate branch, runs fast checks. | Silently drop worker changes. |
| Deterministic Test Runner | Code, not an LLM. Runs configured commands and captures command, exit code, timing, output, reports and coverage. | |
| Test Agent | Interprets results, finds likely causes and missing tests, does exploratory validation. | Turn a deterministic failure into a pass. |
| Reviewer | Inspects the integrated candidate (quality, security, architecture, coverage, performance, accessibility, UX). Findings carry a severity. | Write source unless a workflow grants worker permissions. |
| Review Synthesizer | Merges findings, removes duplicates, identifies blockers, emits the final `ReviewReport`. | |

### Dynamic fan-out

The number and kind of agents is decided per task. A documentation fix may need
Manager, Planner, Approval, one Worker and one Reviewer. A large feature may need
several explorers, a worker DAG and several reviewers. The Orchestrator Agent
recommends; the Workflow Engine validates against maximum concurrency, budget,
available profiles, provider and model availability, project policy and workflow
constraints. SAIO avoids multi-agent overhead on simple tasks.

## Workflow engine

The Workflow Engine is deterministic backend code. It creates and persists runs,
validates transitions, schedules agent runs, enforces dependencies, concurrency,
approval gates, retry and runtime limits, recovers interrupted runs, handles
pause and cancel, coordinates rework, publishes events and computes final status.

Definitions are versioned DAGs. Node types include `agent`, `orchestrator_decision`,
`dynamic_fanout`, `human_approval`, `dynamic_dag`, `integration`, `test_pipeline`,
`review_pipeline`, `source_control` and `join`. The editor authors a subset: `agent`,
`human_approval`, `test_pipeline`, `orchestrator_decision`, `integration`,
`source_control`, `dynamic_fanout` and `join`. `dynamic_dag` and `review_pipeline` are
engine-only and not authorable in the editor. A running workflow keeps the versions it
started with unless explicitly migrated or restarted. Forward-edge cycles are
rejected; loops use separate bounded rework edges.

### Editable workflow definitions

In Step 1, users can select the read-only Default template or one of their own flows,
and duplicate a template. Owners and Admins can edit a flow by adding palette steps,
connecting them, inserting steps on edges, deleting steps, and undoing or redoing
changes. Definitions contain nodes, forward `depends_on` edges and separate bounded
`rework_edges`. Agent nodes set a spawn policy (`fixed`, `orchestrator`,
`per_plan_item` or `conditional`), minimum and maximum instances, a concurrency cap,
timeout, `on_failure` behavior and an optional approval gate. Flow settings set maximum
concurrency, budget, bounded rework loops, and manual, recommended or automatic mode.
Saving (`PUT`) creates a new definition version, and the definition can be viewed as
YAML. A template cannot be saved over and answers `CONFLICT`.

Live validation is shared between the UI and mock. It checks forward cycles,
unbounded rework edges, per-stage concurrency above the flow or organization limit,
write permissions on read-only planner, explorer or reviewer profiles without an
explicit override, disconnected steps, workers not preceded by both a planner and
approval gate, missing or disabled profiles, invalid spawn settings, and settings
out of range. The UI and mock only simulate validation, saves and runs; no agent
executes. The Workflow Engine still validates definitions and enforces policy at
runtime.

Simulate Run animates a task through spawning and approval gates, and supports pause,
resume, cancel, spawning one more instance and killing an instance. It is marked as a
simulation. Owners, Admins and Developers may run it; Reviewers and Viewers may not.

The default software-change workflow is a template, not a mandatory chain:

```text
Task source -> Manager -> Orchestrator -> Exploration strategy -> Dynamic explorers
-> Context synthesis -> Planner -> Human approval -> Execution DAG
-> Workers (parallel/sequential) -> Integrator -> Deterministic tests -> Test Agent
-> [fail: targeted rework] -> Review strategy -> Dynamic reviewers -> Review synthesis
-> [fail: targeted rework] -> Commit / push / PR -> Manager finalization -> Completed
```

### States

```text
CREATED  TRIAGED  EXPLORING  CONTEXT_READY  PLANNING  AWAITING_APPROVAL
IMPLEMENTING  INTEGRATING  TESTING  REVIEWING  READY_FOR_PR  PR_CREATED  COMPLETED
PAUSED  BLOCKED  REWORK_REQUIRED  AWAITING_USER_DECISION  FAILED  CANCELLED  ABORTED
```

**Proposed:** `AWAITING_USER_DECISION` is added to the original list because the
rework policy refers to it. It is entered when a rework limit is exhausted or an
execution outcome is unknown, and the user chooses how to continue. It differs from
`AWAITING_APPROVAL`, which gates one known action.

**Proposed** rule for choosing at a rework limit: `AWAITING_USER_DECISION` when the
user can choose how to continue (raise the limit, change the plan, accept, abort);
`BLOCKED` when progress depends on something outside the workflow, such as a blocking
task, a provider authentication problem or a missing resource.

Every transition records previous state, new state, timestamp, actor, reason,
related artifact (`artifact_id`, if any), related agent run (if any) and correlation id.
The backend rejects invalid transitions.

### Bounded rework

```yaml
rework:
  max_worker_iterations: 3
  max_test_cycles: 3
  max_review_cycles: 2
  max_total_rework_cycles: 5
```

At a limit the workflow moves to `BLOCKED` or `AWAITING_USER_DECISION` and shows
the reason, failing checks, prior attempts, relevant artifacts and recommended
actions. Rework targets the smallest responsible node, not the whole workflow.

The four limits above are the engine design. Step 1 workflow definitions use one
flow-level `settings.max_rework_loops` (1 to 10) plus a per-edge `max_loops` on each
rework edge.

### Approvals

Approval is a workflow primitive. Gate points include: before implementation,
schema migration, file deletion, network access, dependency install, commit, push,
PR creation, merge, deployment, and any command classified high risk.

Modes: **Supervised** (frequent gates), **Balanced** (plan and high-risk actions),
**Autonomous** (proceeds within granted policy). Autonomous is never unrestricted
and every mode stays under hard security policy.

A request shows the operation, requesting agent, rationale, affected resources,
permission scope, risk level, and whether approval is one-time or persistent. A
decision records the authenticated person, their effective authority
(`decision_authority`), the decision and the time. See [security.md](security.md#approvals).

`POST /approvals/{id}/approve` takes `{ persistence }`, `one_time` by default. A
`persistent` decision is allowed only when the request's persistence is `persistent`
and the person holds both `approval.grant` and `project.manage`; the decision records
`granted_persistence`. A Developer cannot approve a gate in a run they started.

### Execution plan DAG

The Planner emits nodes with a `capability` and `depends_on`, not a checklist. The
engine derives safe parallelism from it.

```yaml
execution_plan:
  objective: "Implement refresh token rotation"
  nodes:
    migration: { capability: database, depends_on: [] }
    repository: { capability: backend, depends_on: [migration] }
    api: { capability: backend, depends_on: [repository] }
    frontend_session: { capability: frontend, depends_on: [api] }
    integration_tests: { capability: testing, depends_on: [api] }
```

## Execution

### Workspaces and Git

A task workspace is created from a recorded base commit. Each worker gets its own
worktree and branch, scoped filesystem permissions and environment, an isolated
process or container, and an agent-run id. The Integrator builds the candidate
task branch from approved worker output. Default branches: `task/<task-id>` and
`worker/<task-id>/<node-id>`; the strategy is configurable.

`GitRepositoryService` handles local Git. `SourceControlProvider` handles hosts
such as GitHub and GitLab (branches, push, pull requests, comments, CI state).
Commits happen only after the configured validation stages pass.

### Repository drift

`base_branch` and `base_commit_sha` are recorded. Drift is checked before
integration and before PR creation. Policy may allow automatic rebase or merge,
revalidation, user approval, or restart from the new base. An automatic rebase
always triggers the relevant tests again.

### Sandboxes and tools

Tool-using agents run in ephemeral Docker containers with a mounted worktree and a
scoped environment. Each sandbox supports CPU, memory, process, disk and time
limits, a network policy, read-only and writable mounts, an environment allowlist,
secret injection and a cleanup policy. The host Docker socket is not mounted by
default. Details: [security.md](security.md#sandbox).

Tools share one abstraction (`filesystem.*`, `shell.execute`, `git.*`,
`database.*`, `http.request`, `browser.*`, `test.run`, `artifact.*`, `project.search`).
Effective tool availability is the intersection of the agent profile, project
policy, workflow stage and current approval grants. Each call emits an audit event.

### Testing and review

Testing has a deterministic layer (static checks, unit, integration, build) and an
agentic layer (interpretation, exploratory validation). A deterministic failure is
never converted to a pass by an agent, and agent confidence never overrides
deterministic evidence. Test result statuses: `PASSED`, `PASSED_WITH_WARNINGS`,
`FAILED`, `BLOCKED`, `NOT_APPLICABLE`, `NOT_EXECUTED` (with a reason).

Review findings carry `id`, `category`, `severity` (`BLOCKER`, `HIGH`, `MEDIUM`,
`LOW`, `INFO`), `summary`, `description`, `file`, `location`, `evidence`,
`recommended_action` and `confidence`. Project policy sets which severities block.

### Pull requests

Before PR creation: plan approved, implementation done, integration done, required
tests and reviews passed. The PR description is generated from actual execution
artifacts: objective, task reference, implementation summary, decisions, changed
areas, test results, known limitations, migration notes, risk notes, and
attribution per project policy.

### Cancellation, concurrency, idempotency

- **Cancel:** stop scheduling, signal environments, terminate after a grace period,
  keep logs, artifacts and Git changes per policy, mark state, clean temporary
  resources where safe. Forensic information is not silently deleted.
- **Concurrency limits** exist at global, organization, project, workflow, provider
  and agent-profile level, and respect provider rate limits and budgets. Two
  workflows must not modify the same protected branch without coordination.
- **Idempotency:** background operations are retry-safe. External side effects (create
  PR, push, start sandbox, publish event) use idempotency keys or reconciliation. A
  retry never creates duplicate PRs or commits.

## Providers and models

```text
Provider
  API Adapter            (OpenAI API, Anthropic API, ...)
  Native Client Adapter  (Codex CLI, Claude Code, ...)
```

The initial boundaries are OpenAI API, Anthropic API, Codex native client and
Claude Code native client. This defines adapter boundaries, not a guarantee that
every authentication method is allowed under every provider's policy.

- **Native clients** own their provider-supported auth session. SAIO verifies the
  client is installed and authenticated through supported mechanisms, runs supported
  non-interactive commands, sets the working directory and scoped environment, parses
  machine-readable output, enforces process limits and can terminate. SAIO never
  extracts tokens from official clients.
- **Authentication methods:** `API_KEY`, `NATIVE_SUBSCRIPTION`, `WORKLOAD_IDENTITY`,
  other provider-supported methods. The UI clearly separates subscription-backed
  from API-billed execution.
- **Credential isolation:** each provider execution gets its own environment.
  Credentials must not leak between providers, and environment-variable precedence
  must not silently change the billing method.
- **Model registry** holds id, provider, provider model id, capabilities, context
  limit, tool, structured-output, image and reasoning support, pricing,
  availability (`available`, `unavailable`, `unknown`; routing selects only
  `available`) and deprecation.
- **Routing strategies:** `user_fixed`, `preferred_with_fallback`,
  `strongest_available`, `cheapest_capable`, `lowest_latency`, `policy_selected`.
  Any fallback is recorded on the Agent Run.
- **Diagnostics** distinguish: configured, authenticated, available, rate-limited,
  unavailable, misconfigured.

The Providers area lists one connection per adapter with its diagnostic status, the
checks behind it (`installed`, `authenticated`, `reachable`, `quota_ok`), subscription versus
API-billed execution, the data boundary and the agent profiles that use it, plus the
model registry. Agent profiles pick their provider from the enabled connections.

## Artifacts and contracts

Machine-read outputs use versioned schemas: `ManagerAnalysis.v1`,
`ExplorationReport.v1`, `TaskContext.v1`, `ExecutionPlan.v1`, `WorkerReport.v1`,
`IntegrationReport.v1`, `TestReport.v1`, `ReviewReport.v1`, `CompletionReport.v1`.

Each important artifact also has a Markdown view. Artifacts are immutable once
finalized; a correction creates a new version. Metadata: `id`, `task_id`,
`workflow_run_id`, `agent_run_id`, `schema`, `created_at`, `content_hash`, plus
provenance (generating agent run, source artifacts, commit). Large content lives in
an `ArtifactStorage` abstraction (local filesystem, S3-compatible); PostgreSQL holds
metadata and hashes.

Schema validation of agent output is strict. On failure: store the raw output where
safe, request a correction within retry limits, then fail the node. Missing mandatory
fields are never inferred.

Agent artifact schemas, API versions and workflow definitions are versioned
independently. Agent profiles keep version history. Runs record the effective
instruction version used.

## Context and knowledge

Context is assembled on purpose, never by sending a whole repository. Layers:
system instructions, global SAIO rules, project rules, role instructions, task
instructions, relevant artifacts and files, previous run state, tool definitions.

Instruction precedence is in [security.md](security.md#instruction-hierarchy).

Project knowledge (architecture docs, ADRs, standards, summaries, historical
artifacts, known commands, schema and API docs) is version-aware. Stale knowledge is
not treated as current truth, and conflicts with repository evidence are surfaced.
`pgvector` may help retrieval but complements exact search and does not replace it.

## Events, state and infrastructure

PostgreSQL is the durable source of workflow truth. It stores users, projects,
repositories, provider configuration, profiles, workflow definitions and runs,
nodes, agent runs, tasks, approvals, policies, artifact metadata, audit events,
costs, usage, knowledge metadata and source control metadata.

Redis handles distributed locks, short-lived coordination state, rate-limit state,
cached provider metadata and WebSocket fan-out. It is never the only source of
truth, and jobs are claimed from PostgreSQL rather than a Redis queue. The reasoning
is in [ADR-0004](adr/0004-postgres-authority-and-job-dispatch.md).

Major state changes emit domain events (for example `WorkflowCreated`,
`ApprovalRequested`, `WorkerCompleted`, `TestsFailed`, `ReworkRequested`,
`PullRequestCreated`, `WorkflowBlocked`). Events feed live updates, audit history,
background processing, integrations, recovery and metrics. A transactional outbox
prevents losing events between a database commit and publication.

Live updates will use WebSocket ([ADR-0001](adr/0001-technology-stack.md)). They are a
convenience: after reconnecting, the UI requests authoritative state from the backend.

### Failure and recovery

Failure categories: `PROVIDER_ERROR`, `RATE_LIMITED`, `AUTHENTICATION_ERROR`,
`MODEL_UNAVAILABLE`, `INVALID_AGENT_OUTPUT`, `POLICY_DENIED`, `SANDBOX_FAILURE`,
`COMMAND_FAILURE`, `TEST_FAILURE`, `REVIEW_FAILURE`, `MERGE_CONFLICT`,
`REPOSITORY_CHANGED`, `TIMEOUT`, `BUDGET_EXCEEDED`, `USER_REJECTED`,
`DEPENDENCY_BLOCKED`, `INTERNAL_ERROR`. A failure carries its category, a readable
summary, safe technical detail, a retryable flag, the originating node and a
correlation id. Retry policy separates transient from deterministic failures.

Workflows survive backend, worker and Redis restarts, browser disconnects and
provider timeouts. After a restart the backend rebuilds state from PostgreSQL and
reconciles execution resources. An unknown outcome (for example a vanished
container) is `UNKNOWN`, never assumed successful: inspect persisted artifacts and
Git state, then recover, retry or ask the user.

### Budgets

```yaml
budget:
  max_cost_per_task: 20.00
  max_agent_runs: 20
  max_total_tokens: 2000000
  max_runtime_minutes: 90
```

On a threshold: `warn`, `pause_for_approval` or `stop`. Estimated cost is shown
before implementation when pricing data allows. Subscription-backed native clients
may not report cost; the UI shows usage as provider-native or unknown, never a
fabricated price.

### Observability

Each Agent Run records profile and version, role, provider, connection, model,
timing, status, token counts, estimated and actual cost, tool calls, files read and
written, commands executed, artifacts created, workspace and failure reason.
Application logs are structured (`timestamp`, `level`, `service`, `correlation_id`,
`workflow_run_id`, `task_id`, `agent_run_id`, `event`, `message`) and redacted.
Metrics cover durations, success and rework rates, provider failures, cost and tokens
per task, parallelism, queue wait, sandbox startup and approval wait, without
exposing prompt or repository content by default.

## API

Versioned REST under `/api/v1`: `session`, `projects`, `projects/{id}/members`,
`projects/{id}/repositories`, `tasks`, `agent-profiles`, `workflow-definitions`,
`workflow-runs`, `providers`, `models`, `approvals`, `artifacts`, `audit`,
`organization` (members and invitations), `account` (including
`account/notification-preferences`), `notifications`, `platform/settings`,
`platform/health`, `secret-references` and `plugins`. `GET /session` describes the
signed-in actor, organization and project memberships for the UI; it grants nothing.
Without a valid session every endpoint answers `UNAUTHENTICATED`. The contract files are
the source of truth ([ADR-0006](adr/0006-contract-source-of-truth.md)); field-level
decisions are in [agents/contracts.md](agents/contracts.md#accepted-decisions).

State-changing commands that CRUD cannot express use explicit endpoints, for example
`POST /workflow-runs/{id}/pause|resume|cancel`, `POST /approvals/{id}/approve|reject`,
`POST /providers/{id}/test`, `POST /tasks/{id}/sync` (refresh an external task from its
source) and `POST /workflow-runs` with a `task_id` (start a run). Saving a workflow
definition is `PUT /workflow-definitions/{id}`. An external task accepts only a `status`
change through `PATCH /tasks/{id}`; the rest of its fields belong to its source. A
Developer's `approval.grant` switch changes through `PATCH /projects/{id}/members/{user_id}`,
allowed to Owners and Admins only; an Admin never changes an Owner. Team-scoped requests
derive the actor and access from the backend session, never from client-submitted role
claims.

Secret values are never part of any response; only `secret://` references are. The audit
log is append-only, so there is no endpoint to change or delete an event.

Everyone in the organization can read platform configuration; editing needs
`platform.manage` ([security.md](security.md#roles-and-permissions)).

The Step 1 `SaioApi` mock implements these resources and records audit events for
successful changes: team, account and notification-preference changes, platform
settings, secret references, plugins, health checks, approval decisions, approval-grant
changes and run commands, as well as project and task creation and edits, agent profile
and workflow definition saves, and provider tests and updates. The verb, path,
permission, error codes and audit event of each call are in
[agents/mock-ui.md](agents/mock-ui.md#mock-api). Audit and notifications use keyset
paging with an opaque cursor and server-side filters
([agents/contracts.md](agents/contracts.md#paging-and-filters-audit-and-notifications)),
and the mock does the same, so the UI never filters or counts those lists itself.

## Frontend

Angular and TypeScript. The UI is a control and observability surface and holds no
authoritative security logic. Areas: dashboard, projects, tasks, workflow view
(graph, timeline, events, costs, errors), agents (profiles, workflow definitions and
simulated runs), providers, approvals (approve
once, deny, and approve a persistent policy scope only for a persistent request when
the role holds both `approval.grant` and `project.manage`), artifacts
(structured view, Markdown view, version diff, export), audit, team and account,
notifications and settings, and platform configuration (cost limits, tool permissions,
secret references, plugins, diagnostics).

Step 1 builds all of it against typed local mocks, and every area has a page. Mock
scenarios cover solo and team use, role-restricted actions, pending approvals,
concurrent runs, and empty, loading, success and error states. The data-access boundary
is an interface the real API later replaces without rewriting screens. See
[development.md](development.md) and [agents/mock-ui.md](agents/mock-ui.md).

## Extensibility

Extension points: `ProviderAdapter`, `NativeClientAdapter`, `TaskSource`,
`SourceControlProvider`, `ArtifactStorage`, `SandboxProvider`, `ToolProvider`,
`NotificationProvider`, `KnowledgeProvider`, `WorkflowNodeType`. Plugins declare the
capabilities and permissions they need and get no unrestricted backend access by
being installed. Custom workflows (bug investigation, security audit, dependency
upgrade, and so on) reference capabilities and roles, never a hardcoded provider.
Configuration (projects, profiles, workflows, rules) is exportable without secrets,
for example as `saio-project.yaml` with `agents/`, `workflows/` and `rules/`, so
orchestration configuration can be versioned in Git.

## Project rules

Projects hold explicit rules, categorized as `security`, `architecture`,
`code_style`, `testing`, `dependencies`, `database`, `frontend`, `backend`, `git` or
`release`. A rule is either advisory or mandatory and machine-enforced. Examples:
backend authorization never trusts frontend state; schema changes need versioned
migrations; failing tests are never disabled to pass a task; new dependencies need
justification; security-sensitive code requires security review.

## Notifications

Internal notifications cover: approval required, workflow blocked, failed or
completed, budget threshold reached, provider authentication required, merge
conflict and pull request created. `NotificationProvider` allows later adapters
(email, Slack, Discord, webhook, desktop).

The backend creates notifications from outbox events, at most one per recipient, source
event and kind. The stored notification is the in-app channel, with per-recipient read
state, and is pushed over WebSocket; other channels are idempotent adapter jobs. The
contract is in [agents/contracts.md](agents/contracts.md#notification-read-state-and-delivery).

## Health

The system reports health for PostgreSQL, Redis, artifact storage, the job queue,
the Docker/sandbox runtime, source control integrations, provider connections and
native clients.

## Deployment

Logical services: `frontend`, `backend`, `worker`, `postgres`, `redis` and artifact
storage. Agent execution containers are separate from these long-running services.
Single-server Docker deployment is supported, with room for distributed deployment
and horizontal worker scaling. Persistent resources (PostgreSQL, artifact storage,
workspaces, secret storage) live outside ephemeral containers. Images use non-root
users where practical, embed no secrets, define health checks, use reproducible
dependency definitions and separate development from production. Schema changes
use migrations only; upgrades preserve project configuration, workflow and audit
history, artifacts, provider references and agent profiles.

## Implementation order

Four dependency-ordered steps: the mocked UI, then API, event, authorization and artifact
contracts, then the Python backend, then real provider and runner integrations. This is
a dependency order, not a release taxonomy, and runtime parallelism is a product
requirement. See
[ADR-0003](adr/0003-mock-first-implementation-order.md).

## Open questions and proposed defaults

The table of open questions and proposed defaults is in
[agents/specification.md](agents/specification.md#open-questions-and-proposed-defaults).
