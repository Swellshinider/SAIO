# 0002. Monorepo layout

- Status: Superseded by [0008](0008-native-rust-desktop-app.md)
- Date: 2026-10-05

## Context

SAIO has an Angular UI and a Python backend. Operators may want to host the API and
the web app on different servers, and a command-line client is likely later.

## Decision

One repository with independently deployable apps under `apps/`:

```text
apps/web   Angular UI
apps/api   Python API and worker
apps/cli   future command-line client
docs/
Taskfile.yml
```

- Apps share no source code. Each builds and deploys on its own.
- Shared contracts (API, events, artifact schemas) are not placed in a shared package
  yet. Where they live (OpenAPI, JSON Schema, generated types) is decided at step 2.
- Task namespaces follow the app names: `web:*`, `api:*`, plus cross-cutting `infra:*`,
  `db:*`, `stack:*`, `i18n:*` and `check`.

## Consequences

- The web app can be hosted apart from the API, and a CLI can be added without moving code.
- UI Task commands use `web:*`, matching the app directory.
- Contract duplication is possible until step 2 settles the sharing mechanism.
