# Architecture

SAIO helps one developer coordinate AI workflows on local software projects.
The [Angular prototype](agents/mock-ui.md) demonstrates the project workflow
with typed in-memory data. The local runtime described below is planned.
[ADR-0007](adr/0007-local-solo-projects.md) records the direction.

## Frontend

The project launcher at `/projects` lists projects and starts project creation.
The workspace at `/projects/:projectId` brings together Tasks, Runs and Settings.
Each view is scoped to the project in its URL. The workspace displays the
active project so the operator can distinguish projects open in different tabs.

Angular components inject `SaioApi` for data access. In the prototype the
implementation owns the in-memory fixtures and simulated mutations. Settings
and tasks can be edited, and run actions illustrate how the operator will
interact with real workflows. Reloading resets the fixtures.

## Projects and configuration

Each project has its own identity and local working directory, with settings
for agents, workflow definitions, enabled providers, operational limits and tool
policy. Settings may refer to agents and workflows within the same project.

When creating a project, the operator may select another project as a source and
choose which settings to copy. A workflow definition depends on its agents, so
copying definitions also requires copying agents. Nested settings are copied by
value. IDs inside settings keep their relationships within the destination
project, and configuration versions start over. The new project has a new ID and
its own path. Tasks, runs, approvals, artifacts, audit history, credentials,
credential references and provider diagnostic state are excluded from the copy.

## Local runtime

The intended runtime starts one process for each project. Each process binds
to loopback, uses its own port and owns a separate data directory for settings,
run state and artifacts. Different projects can run concurrently. Startup
must reject a second writer to the same project data or an occupied port.

Workflow state and transitions must survive browser and process restarts.
SQLite is the proposed durable store for a project. Storage format, migrations,
startup commands and process management will be settled with the first real
local workflow. A separate database service, shared queue and distributed
worker deployment are unnecessary for this architecture.

## Workflow engine

A workflow defines stages, agent profiles, transitions, limits and human
approval gates. A run records the configuration it used, transitions, agent
activity, artifacts and decisions. Keep retries and rework bounded. A
deterministic test failure blocks progression until it is resolved. After a
crash, reconcile unknown outcomes before repeating external side effects.

Agents use project-enabled providers and models through adapters. An agent's
tools and environment are constrained by the runtime. Planner, Explorer and
Reviewer profiles are read-only by default. Running agents need isolated
workspaces, recorded base commits and conflict checks before applying work.
Concurrent writers use separate Git worktrees. Creating and merging pull
requests and other sensitive effects require the applicable approval.

## Artifacts and contracts

Machine-read outputs use versioned schemas and are validated before driving
workflow state. Artifacts and run history are scoped to the owning project.
Design each runtime interface with the local workflow that consumes it.

## API

The `SaioApi` abstract class defines the TypeScript data-access interface.
Its methods cover in-memory project settings, tasks and run views, as
described in the [mock UI specification](agents/mock-ui.md). The local HTTP API
is planned. The [earlier contract design](agents/contracts.md) records the
historical team model.

See the [security model](security.md) for runtime boundaries and the
[development guide](development.md) to run the prototype.
