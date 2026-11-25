# SAIO specification

## Intent

SAIO helps a solo developer coordinate AI agents on software projects on their
own machine. Each project has its own configuration. A developer can reuse
settings from another project and run instances for different projects in
parallel once the local runtime is available.

## First deliverable

A project-centered Angular prototype with an in-memory launcher, editable
project settings and tasks, and illustrative runs. The [mock UI specification](mock-ui.md)
defines the routes, copy behavior and acceptance criteria.

## Accepted decisions

- One local operator and one project per planned SAIO process, each with a
  separate port and data directory.
- Project configuration can start from defaults or selected settings copied
  from another project. Each copy can be edited independently.
- The first deliverable validates the workspace with a mock. Storage,
  execution, provider connections and Git effects belong to future runtime
  work.

See the [architecture](../architecture.md), [security model](../security.md)
and [local solo projects decision](../adr/0007-local-solo-projects.md).

## Feature specifications

| Specification | Status |
| --- | --- |
| [Local project prototype](mock-ui.md) | Current |
| [Team platform contracts](contracts.md) | Historical |

## Open questions

- The durable local store and runtime packaging. SQLite is the proposed store.
- The first real workflow and its runner and provider adapters.
