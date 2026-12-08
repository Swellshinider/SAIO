# 0014. Multi-project agent harness

- Status: Accepted, multi-project shell implemented; navigation amended by [0018](0018-chat-first-guided-workflows.md)
- Date: 2026-11-30

## Context

A developer may keep conversations and workflows going in several local repositories. A
single window should show which projects need attention and let the developer switch between
them while their work continues.

## Decision

- One egui window can own several canonical project folders. An open project has its own
  `.saio/lock`, `Workspace`, `Store`, workflow `Runner` and thread supervisor. The lock is
  exclusive across processes, including while the project is shutting down.
- `saio <path>` opens and selects the requested folder. `saio` restores the last window's
  project list and selection from the per-user registry. With an empty list the window offers
  Add Project. Adding an uninitialized folder opens the existing setup with copy-from.
- Show a locked project in the sidebar without opening its store or starting its workers.
  The operator can retry or remove the entry. Leaving the project open while switching
  views has no effect on its work.
- Ask before closing a project or the window when a run or turn is active, including while
  a run is preparing or a turn awaits approval. Shut down off the UI thread and retain the
  lock until workers that can change project state have stopped. Closing a project removes
  it from the saved window but keeps its data and its copy-from entry.
- Threads are the main view. Tasks, Runs and Settings remain project views. A run started
  from a thread appears both there and in Runs under the same run ID.

## Consequences

- This supersedes the one-project-per-process and related launch decisions in
  [ADR-0007](0007-local-solo-projects.md) and [ADR-0008](0008-native-rust-desktop-app.md).
  Exclusive project ownership, local storage, copy-from, the native UI and the absence of
  a network listener still apply.
- The window's project list and recent projects serve different purposes. Existing registries
  can load with an empty window list; their recent projects remain available during setup.
- Projects can run concurrently. Each retains its own configuration, history and approvals.
