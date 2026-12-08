# 0007. Local solo projects

- Status: Accepted, per-project providers superseded by [0017](0017-app-wide-providers.md)
- Date: 2026-11-25

## Context

SAIO's mock explored a team control plane with organization roles, a shared
platform, and distributed services. The intended operator is now one developer
working locally, sometimes on several projects at the same time. The mock is the
only implementation, so this direction requires no production data migration.

## Decision

- Design the product around one local operator and one project per runtime
  process. Each local instance will bind to loopback, use its own port and own a
  separate data directory. Different projects may run concurrently.
- Give every project its own agents, workflow definitions, enabled providers,
  limits and tool policy. A new project can copy selected settings from another
  project. The copy has its own project identity and working directory.
- Start with a project launcher and a project workspace in the Angular prototype.
  Configuration and tasks live in memory and runs illustrate runtime behavior.
- Design future runtime contracts for the first local workflow that needs them.
  Continue validating machine-readable artifacts against versioned schemas.
- Keep tool policy enforcement, isolated agent workspaces, one-time human
  approvals and a durable workflow history as requirements for real execution.

## Consequences

- Platform installation, team accounts, organization tenancy and role grants
  drop out of the product scope.
- The future runtime needs durable local storage and exclusive ownership of each
  project's state. SQLite is a candidate to evaluate with the runtime.
- This supersedes [ADR-0003](0003-mock-first-implementation-order.md),
  [ADR-0004](0004-postgres-authority-and-job-dispatch.md) and
  [ADR-0005](0005-identity-tenancy-roles.md). The frontend and Task decisions in
  [ADR-0001](0001-technology-stack.md) and the repository layout in
  [ADR-0002](0002-monorepo-layout.md) still apply. PostgreSQL, Redis and the team
  backend stack cease to be requirements. The up-front REST and event
  generation step in [ADR-0006](0006-contract-source-of-truth.md) is deferred.
