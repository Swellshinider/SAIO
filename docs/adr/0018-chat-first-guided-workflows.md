# 0018. Chat-first shell and guided conversations

- Status: Accepted
- Date: 2026-12-08

## Context

[ADR-0014](0014-multi-project-harness.md) made threads the main view, but the sidebar still
lists Tasks and Runs for each project beside them, and theme and language sit in the title bar.
A developer mostly talks to one agent. The workflow engine ([ADR-0009](0009-workflow-runner.md))
suits orchestrated work, with a worktree, a run and a branch per agent. Some work only needs one
agent to go through ordered stages with a human check between them, in the conversation that
already has the context. Separately, when a conversation hosts a multi-agent run, the chat agent
knows nothing about its results.

## Decision

**Chat-first shell.** The sidebar lists the conversations of each project (the UI says
"conversation" in English for what the code calls a thread). Tasks and Runs leave the sidebar
tree and are reached from a menu on the project row and from the command palette. A global App
Settings screen, opened from the sidebar footer and the command palette, holds Appearance (theme
and language, which leave the title bar) and Providers with recovery profiles
([ADR-0017](0017-app-wide-providers.md)). Project settings keep Agents, Workflows and Limits and
tools.

**Guided conversations.** A conversation can follow a workflow. The workflow qualifies only if
its nodes are all Agent or HumanApproval nodes in one linear chain, the first node is not a
gate and it has no rework edge.

- The same chat agent runs every stage, as one turn each in its native session. The stage's text
  is the node's `brief`, or the node profile's role and instructions when the brief is empty. That
  text is only a prompt. The conversation's own profile, permission mode and budget stay in
  charge, and the node's profile grants nothing.
- Stages and approval gates appear inline as stage cards ("Stage i/n", title, status).
- After a clean turn the next stage is sent. A gate waits for the operator's Approve, and the
  operator can keep chatting meanwhile.
- Stop, interrupt, a budget limit, a failure or an app restart pauses the guide. The operator
  chooses Continue or Cancel. Cancel returns the conversation to a normal chat.
- If queued messages exist after a stage, the guide advances its position and pauses so the queue
  runs first.
- A guided conversation creates no Task, Run, worktree per stage or branch per stage. It uses the
  conversation's own location, Worktree or Local.
- Refusals are machine-readable: `flow_not_guided`, `guide_active` and `guide_state`.
- A second default workflow, "Guided: plan, approve, build, review", is seeded in new projects.

**Run results in chat.** When a conversation hosts a multi-agent run card, the next chat turn gets
a bounded, redacted block of results: the flow and status, the plan summary and up to 10 items,
the worker summaries and up to 20 changed paths, and the review verdict and up to 10 findings. At
most 3 runs, 3,000 characters per run and 6,000 in all are included. The block is wrapped as
untrusted data with a code made for that turn. An active run adds one status line. The run engine
is unchanged.

## Consequences

- Orchestrated runs and guided conversations are two modes. Use a run for parallel agents,
  isolated worktrees and integration, and a guided conversation for one agent and ordered stages.
- A guided stage is only as strong as the conversation's own limits. The brief can ask for more
  than the profile allows, and the gate and the client still refuse it.
- Stage text comes from workflow configuration the operator wrote. Run results are agent output,
  so the chat agent treats them as data.
- Navigation is easier to find for chat and slightly further away for Tasks and Runs.
- This amends the specification line that the workflow engine "remains the orchestrated mode"
  (now orchestrated runs and guided conversations), the navigation in
  [ADR-0014](0014-multi-project-harness.md), and [ADR-0015](0015-interactive-sessions.md), which
  gains guided turns on its sessions and keeps its admission, permission and budget rules.
