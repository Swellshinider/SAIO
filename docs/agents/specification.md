# SAIO specification

## Intent

SAIO helps a solo developer coordinate AI agents on software projects on their own
machine. Each project has its own configuration, which a developer can copy to another
project. One window brings conversations, workflows and project settings for several
projects together.

## The app

A native Rust desktop app. `saio` restores the last project list and selection, and
`saio <path>` opens just the named project. The app stores each project's data in
`.saio/`, and lets the developer manage tasks, agent profiles, workflow definitions,
budget and tool policy (with custom command tools assigned to agents) per project, enable
providers and agent skills once for the whole app, and run a workflow on a task with Claude
Code or Codex, including workflows with dynamic nodes (a fan-out over a plan, a decision, and
per-item, orchestrated and conditional agents). The
[desktop app specification](desktop-app.md) defines behavior and acceptance criteria.

## Conversations

The main view is a multi-turn conversation with a native agent. A project can have several
threads (shown as conversations), with or without tasks. The operator follows streaming
messages, tool activity, changes and usage in the thread, and approves individual effects
there. There are two ways to run a workflow: the workflow engine runs orchestrated
[runs](runner.md), and [guided conversations](runner.md#guided-conversations) walk one
conversation through a linear workflow of agent and approval stages, which the same chat agent
runs one turn at a time. Runs started from a thread are also available in Runs, with the same
approvals and questions in both views, and the next chat turn sees a bounded, redacted summary
of their results.

The [desktop app specification](desktop-app.md#workspace) describes the conversation screens
and their acceptance checks, and the [interactive sessions](../security.md#interactive-sessions)
rules cover client verification and live permissions.

## Decisions

- One local operator and exclusive ownership of each open project's data directory. A window
  may own several projects ([process model](../architecture.md#process-model)).
- The UI is native GPUI + GPUI Component (`gpui-kit`). There is no browser, WebView or
  local server ([stack and UI](../architecture.md#stack-and-ui)).
- Project configuration (agents, workflows, budget and tool policy) starts from defaults or
  from settings copied from another project. Each copy changes independently.
- Providers and global agent skills are app-wide: stored in the per-user app database
  `<config_dir>/saio.db` and shared across every project
  ([providers](../architecture.md#providers), [agent skills](../architecture.md#agent-skills)).
  Agents may assign or opt out of global skills and conversations may apply per-thread skill
  overrides; workflow runs snapshot resolved skills at start time. The separate app-wide
  [Instructions library](../architecture.md#agent-instructions) has the same activation scopes,
  independent conversation overrides and immutable run snapshots.
- Agents run in the app process, each in its own Git worktree under the client's own
  sandbox. A run ends on a local branch, and pushing needs an approval
  ([workflow runner](runner.md)).

See the [architecture](../architecture.md) and the [security model](../security.md).

## Out of scope

- Provider sign-in and quota checks, and direct API providers.
- External task sources.
- Cloud execution, scheduled automation and MCP settings.
- Embedded browsing and image attachments.

## Feature specifications

| Specification | Covers |
| --- | --- |
| [Desktop app](desktop-app.md) | Launch, setup, the workspace screens and App Settings. |
| [Workflow runner](runner.md) | Runs, dynamic nodes and spawn policies, guided conversations and run results in chat. |

## Open questions

- Whether a plan with more items than a per-item node's maximum should run in waves instead
  of blocking the node (it blocks with `too_many_items`, and a Retry plans again), and
  whether a plan with no item should let the per-item nodes after it be skipped instead of
  blocking the fan-out.
- Whether the cost of each step, not only the run's total, should be recorded and shown.
- Container isolation as an option beside the client sandbox.
- Code signing and notarization certificates (Windows Authenticode and Apple Developer ID) for
  the [prebuilt packages](../releasing.md#packages).
