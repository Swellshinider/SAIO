# 0008. Native Rust desktop app

- Status: Accepted
- Date: 2026-11-26

## Context

[ADR-0007](0007-local-solo-projects.md) made SAIO a local tool for one operator, with one
process per project. The Angular prototype behind `SaioApi` kept data in memory and had no
runtime. Keeping a browser UI would add a Node toolchain beside Rust and a loopback HTTP
server, with origin protection, only to connect the UI to the runtime.

## Decision

- One Rust crate, `saio`, at the repository root. The UI is native, drawn with egui and
  eframe on the wgpu renderer. There is no WebView, web target or HTTP server.
- `saio [path]` opens the project in `path`, or in the current folder. A folder without
  `.saio/` starts at setup, where the operator creates the project.
- A project keeps its data in `<project>/.saio/`: a SQLite database (rusqlite with bundled
  SQLite), a lock file that one process holds while the project is open, and a `.gitignore`
  containing `*`. Per-user state outside any project holds the recent projects, which
  setup offers as the source of copied settings, and the chosen language.
- This slice makes tasks, agent profiles, workflow definitions, providers, budget and tool
  policy real. Agent execution, runs, approvals, artifacts and external task sources wait
  for the runner. A provider "test" only checks that a native client answers `--version`.
- Cargo is the command interface. CI runs format, clippy with warnings denied and tests on
  Linux and Windows.
- User-facing text comes from embedded JSON catalogs for English, Brazilian Portuguese and
  Spanish, one file per area and language. Tests require identical keys and placeholders.
- The Rust types and the stored documents are the contract. A `contracts/` directory waits
  for a second consumer.

## Consequences

- One process, one toolchain and no network listener to protect.
- UI tests run headless through egui. Screens are simpler than the web mock: workflows use
  a table editor rather than a canvas.
- Building needs a GPU-capable platform for wgpu. The rest of the checks run anywhere.
- Storing records as JSON documents keeps copy-from and schema changes simple. Move fields
  into columns when a query needs them.
- The recent-project list is per user, so copy-from offers only projects opened on this
  machine.
- This supersedes [ADR-0001](0001-technology-stack.md), [ADR-0002](0002-monorepo-layout.md)
  and [ADR-0006](0006-contract-source-of-truth.md). [ADR-0007](0007-local-solo-projects.md)
  still applies, with the CLI replacing the launcher page.
