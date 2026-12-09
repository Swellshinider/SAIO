# 0020. Codex/Claude-style sidebar, local search, history and archive restoration

- Status: Accepted
- Date: 2026-12-09

## Context

[ADR-0018](0018-chat-first-guided-workflows.md) made the sidebar chat-first by listing
conversations under each expanded project row, with Tasks, Runs and Project settings behind the
project's `⋯` menu. With several open projects, nested conversation trees still add visual noise,
and finding an older message, task, run or archived conversation required clicking through projects
one by one. Archived conversations also had no restore path or Markdown transcript export.

## Decision

**Expandable Projects + collapsible Recents sidebar.** The sidebar opens with a compact `SAIO` header holding
**Filter** and **Search** triggers, followed by primary navigation (**New conversation**,
**Add project**, **Inbox**), an expandable **Projects** list (the selected project starts expanded
with its conversations listed cleanly beneath it while other projects stay collapsed with `>`
chevrons and live status dots, and each project's `⋯` Project options menu keeps `Tasks`, `Runs`,
`Project settings`, plus `New conversation` and `Close project`), and a dedicated collapsible
**Recents** section below (`Registry.recents_collapsed` persisted per user) with a live status dot
on the right. Filter scopes `Recents` to all open projects (default) or the selected
project and filters by status (`All`, `Active`, `Needs attention`, `Guided`, `Archived`). Inline sidebar search (`Ctrl+Shift+F` / `Cmd+Shift+F`) filters projects and
queries conversations (including archived threads and message snippets) via cached local SQLite
search.

**Bounded local search and history.** `Store::search_project` searches conversations (titles,
profiles, branches, and a bounded scan of `thread_item` text), tasks (title, description,
acceptance criteria, labels) and recent runs leniently, skipping corrupt documents. All matched
snippets pass through SAIO's redactor and control/invisible-character stripping before display.
The global Command Palette (`Ctrl+K` / `Cmd+K`) surfaces cached cross-project **Conversations**,
**Tasks** and **Runs** hits alongside commands, jumping directly to the conversation, task drawer,
or run. **Inbox** adds search, project filtering, and an **Archived** filter tab with inline
restoration. Open conversations add **Find in conversation** (`Ctrl+F` / `Cmd+F`) with match
counts and highlighting.

**Archive restoration and redacted Markdown export.** `Store::unarchive_thread` (dispatched
through `ThreadCommand::Unarchive`) restores an archived conversation to `Idle` (or
`BudgetExceeded` when its budget was exhausted). Because archiving commits worktree changes and
preserves `worktree_branch`, `base_commit` and `worktree_checkpoint`, a restored `Worktree`
conversation rebuilds its worktree safely via `resume_worktree` on its next turn.
`src/run/export.rs` formats any conversation's transcript as redacted, sanitized Markdown capped at
512 KiB (listing `@file` attachment relative paths only, never raw file contents) for clipboard
copy.

## Consequences

- Multi-project workspaces stay calm and scannable in the sidebar while recent and historical
  conversations, tasks and runs remain one shortcut away.
- All search, history and export operations stay strictly local inside `.saio/saio.db` with zero
  network calls, zero new production dependencies, and no SQLite schema version bump.
- This amends the nested per-project conversation tree layout in
  [ADR-0018](0018-chat-first-guided-workflows.md).
