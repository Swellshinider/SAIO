# SAIO specification

## Intent

SAIO helps a solo developer coordinate AI agents on software projects on their own
machine. Each project has its own configuration, which a developer can copy to another
project. The harness will bring conversations and workflows for several projects into one
window. The multi-project shell already brings workflows and project settings together.

## Current deliverable

A native Rust desktop app. `saio` restores the last project list and selection, and
`saio <path>` opens just the named project. The app stores each project's data in
`.saio/`, and lets the developer manage tasks, agent profiles, workflow definitions,
budget and tool policy (with custom command tools assigned to agents) per project, enable
providers once for the whole app, and run a workflow on a task with Claude Code or Codex,
including workflows with dynamic nodes (a fan-out over a plan, a decision, and per-item,
orchestrated and conditional agents). The
[desktop app specification](desktop-app.md) defines behavior and acceptance criteria.

## Accepted decisions

- One local operator and exclusive ownership of each open project's data directory.
  A window may own several projects under [ADR-0014](../adr/0014-multi-project-harness.md).
- The UI is native GPUI + GPUI Component (`gpui-kit`). There is no browser, WebView or
  local server ([ADR-0008](../adr/0008-native-rust-desktop-app.md),
  [ADR-0016](../adr/0016-gpui-desktop-ui.md)).
- Project configuration (agents, workflows, budget and tool policy) starts from defaults or
  from settings copied from another project. Each copy changes independently.
- Providers and global agent skills are app-wide: stored in the per-user app database
  `<config_dir>/saio.db` and shared across every project ([ADR-0017](../adr/0017-app-wide-providers.md),
  [ADR-0023](../adr/0023-global-agent-skills.md)). Agents may assign or opt out of global skills
  and conversations may apply per-thread skill overrides; workflow runs snapshot resolved skills
  at start time.
- Agents run in the app process, each in its own Git worktree under the client's own
  sandbox. A run ends on a local branch, and pushing needs an approval
  ([ADR-0009](../adr/0009-workflow-runner.md)).
- Provider sign-in and external task sources belong to future work.

See the [architecture](../architecture.md), [security model](../security.md) and
[local solo projects decision](../adr/0007-local-solo-projects.md), whose per-project
providers were superseded by [ADR-0017](../adr/0017-app-wide-providers.md).

## Harness deliverable

The main view becomes a multi-turn conversation with a native agent. A project can have
several threads (shown as conversations), with or without tasks. The operator follows
streaming messages, tool activity, changes and usage in the thread, and approves individual
effects there. The workflow engine is the orchestrated mode, and guided conversations are the
second one: a conversation follows a linear workflow of agent and approval stages, which the
same chat agent runs one turn at a time
([ADR-0018](../adr/0018-chat-first-guided-workflows.md)). Runs started from a thread are also
available in Runs, with the same approvals and questions in both views, and the next chat turn
sees a bounded, redacted summary of their results.

The [desktop requirements](desktop-app.md#delivered-harness) describe delivered behavior
and acceptance checks. [ADR-0015](../adr/0015-interactive-sessions.md) governs
client verification and live permissions. All four harness phases are delivered: the multi-project
shell and interactive threads foundation (domain model, SQLite persistence, crash recovery,
policy/mode gate, stream redaction, `ThreadSupervisor`, unified Threads/Chat UI, Inbox/Fleet/close-guard
integration), verified native Claude Code and Codex session adapters, per-thread Git worktrees
with the Changes view and operator Git actions, task-to-thread prefill with live inline
workflow run cards synced with Runs, and persisted FIFO queued follow-up messages (editable,
removable, auto-dispatched on clean turn completion, and paused on Stop, failure, budget limits or
restart). The chat-first shell, app-wide providers with App Settings, guided conversations and
run results in chat context followed. Provider login, direct APIs, cloud, scheduled automation,
MCP settings, embedded browsing and image attachments are outside this deliverable.

## Feature specifications

| Specification | Status |
| --- | --- |
| [Desktop app](desktop-app.md) | Current |
| [Workflow runner](runner.md) | All six phases built, dynamic nodes and spawn policies included |
| [Team platform contracts](contracts.md) | Historical |

## Open questions

- Whether a plan with more items than a per-item node's maximum should run in waves instead
  of blocking the node (it blocks with `too_many_items` today, and a Retry plans again), and
  whether a plan with no item should let the per-item nodes after it be skipped instead of
  blocking the fan-out.
- Whether the cost of each step, not only the run's total, should be recorded and shown.
- Container isolation as an option beside the client sandbox.
- Code signing and notarization certificates (Windows Authenticode and Apple Developer ID) for
  the prebuilt packages delivered under [ADR-0021](../adr/0021-packaging-distribution-and-auto-update.md).
