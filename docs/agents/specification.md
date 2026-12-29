# SAIO specification

## Intent

SAIO helps a solo developer coordinate AI agents on software projects on their own
machine. Global roles, agent profiles, workflows, skills, instructions and providers are
configured once and shared across projects, while each project keeps its own tasks,
conversations, runs, memory, budget and tool policy. One window brings conversations,
workflows and project settings for several projects together.

## The app

A native Rust desktop app that stores each project's data in `.saio/` and shared app-wide
configuration in `<config_dir>/saio.db`. The developer manages tasks, budget, tool policy and
memory per project, configures providers, roles, agent profiles, workflows, skills and
instructions once for the whole app, and runs work with Claude Code, Codex or Antigravity. The
[desktop app specification](desktop-app.md) covers launch and the screens.

## Conversations

The main view is a multi-turn conversation with a native agent, and workflows run on the
workflow engine. See
[Conversations](conversations.md).

## Decisions

- One local operator and exclusive ownership of each open project's data directory. A window
  may own several projects ([process model](../architecture.md#process-model)).
- The UI is native GPUI + GPUI Component (`gpui-kit`), with no browser, WebView or local
  server ([stack and UI](../architecture.md#stack-and-ui)).
- Project configuration starts from defaults or from a copy of another project's settings,
  and each copy changes independently ([setup](desktop-app.md#setup)).
- Project memory is plain files in `.saio/memory/`, reached by agents only through a stdio MCP
  server that is the SAIO executable (`saio --memory-mcp <project>`). Entries are never put in a
  prompt; it is on by default and one App Settings checkbox turns it off
  ([project memory](../architecture.md#project-memory)). In `/config` conversations, SAIO
  attaches a separate stdio MCP server (`saio --config-mcp <config_dir> <project_root>`) that
  exposes `Store`-validated tools for inspecting and updating SAIO's own configuration while the
  project workspace stays read-only ([SAIO Config and Help modes](conversations.md#saio-config-and-help-modes)).
- Providers, roles, agent profiles, workflow definitions, agent skills and instructions are
  app-wide, stored in `<config_dir>/saio.db` ([providers](../architecture.md#providers),
  [agent skills](../architecture.md#agent-skills),
  [instructions](../architecture.md#agent-instructions)). First-install starter roles, agents
  and a starter workflow are seeded once as ordinary editable records.
- Agents run in the app process, each in its own Git worktree under the client's own
  sandbox. A run ends on a local branch unless the workflow has a source control step. How far
  agents go (Git rights, shell, client configuration, approvals, merging, limits) is configured
  by the user ([workflow runner](runner.md), [agent execution](agent-execution.md#permissions)).
  SAIO refuses a permission a client cannot hold rather than weaken it, and keeps a few limits
  of its own: at most `max_concurrent_runs` active runs per project, one active Local conversation per project, Merge,
  push and pull requests only from Worktree conversations, at most 8 rework notes per run, a
  set budget limit above zero, and no answer to Codex MCP elicitations or dynamic tool calls.
  No step, agent profile, flow or project has a time, cost, token, turn, tool call or agent run
  limit unless the user sets one, except that an HTTP request step has 30 seconds and an AI Task
  Picker call at most 120 seconds.
- Per-project task automation runs locally in the app process (`src/run/automation.rs`), selecting
  open tasks by priority or with a strictly read-only AI Task Picker and starting runs of a chosen
  workflow. A workflow may start with one **Task Picker** step, which sets the check interval in
  seconds; such a workflow starts only with a task. Reopening a project with automation enabled
  keeps the loop paused until the operator clicks **Resume**.

See the [architecture](../architecture.md) and the [security model](../security.md).

## Out of scope

- Provider sign-in checks and direct API providers.
- External task sources.
- Cloud execution and MCP settings.
- Embedded browsing and image attachments.

## Feature specifications

| Specification | Covers |
| --- | --- |
| [Desktop app](desktop-app.md) | Launch, setup, shell and sidebar, Inbox, command palette, tasks, automations, agents, workflows, limits and tools, skills, instructions and App Settings. |
| [Conversations](conversations.md) | Composer, thread view, worktrees, changes and Git actions, archive and run results in chat. |
| [Workflow runner](runner.md) | Starting and following runs, node kinds, scheduling, approvals, questions, budget, reports, Git, recovery and storage. |
| [Dynamic nodes](dynamic-nodes.md) | Fan-out, decisions, spawn policies and untrusted agent text. |
| [Agent execution](agent-execution.md) | Prompt, Claude Code, Codex and Antigravity, limits, permissions, custom tools, environment, logs, test and denied commands. |

## Open questions

- Whether a plan with more items than a per-item node's maximum should run in waves instead
  of blocking the node (it blocks with `too_many_items`, and a Retry plans again), and
  whether a plan with no item should let the per-item nodes after it be skipped instead of
  blocking the fan-out.
- Behaviour that is present and incomplete is listed in [Known gaps](../pending.md).
- Whether the cost of each step, not only the run's total, should be recorded and shown.
- Container isolation as an option beside the client sandbox.
- Code signing certificate (Windows Authenticode) for the
  [prebuilt packages](../releasing.md#packages).
