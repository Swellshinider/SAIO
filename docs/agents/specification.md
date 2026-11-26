# SAIO specification

## Intent

SAIO helps a solo developer coordinate AI agents on software projects on their own
machine. Each project has its own configuration. A developer can reuse settings from
another project and keep several projects open at once, each in its own process.

## Current deliverable

A native Rust desktop app. `saio [path]` opens a project folder, stores its data in
`.saio/`, and lets the developer manage tasks, agent profiles, workflow definitions,
providers, budget and tool policy. Agents do not run yet. The
[desktop app specification](desktop-app.md) defines behavior and acceptance criteria.

## Accepted decisions

- One local operator and one project per SAIO process, each with its own data directory.
- The UI is native egui. There is no browser, WebView or local server
  ([ADR-0008](../adr/0008-native-rust-desktop-app.md)).
- Project configuration starts from defaults or from settings copied from another
  project. Each copy changes independently.
- Execution, provider sign-in, Git effects and external task sources belong to future
  runtime work.

See the [architecture](../architecture.md), [security model](../security.md) and
[local solo projects decision](../adr/0007-local-solo-projects.md).

## Feature specifications

| Specification | Status |
| --- | --- |
| [Desktop app](desktop-app.md) | Current |
| [Team platform contracts](contracts.md) | Historical |

## Open questions

- The first real workflow, and its runner and provider adapters.
- How a run is started, observed and recovered after a crash.
- Packaging and installation beyond `cargo install --path .`.
