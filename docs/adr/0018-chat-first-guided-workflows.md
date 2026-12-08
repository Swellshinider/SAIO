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
tree and are reached from a `⋯` menu on the project row ("Project options", with Tasks, Runs and
Project settings) and from the command palette. The collapsed rail keeps New conversation, Tasks
and Runs for the open project. A global App Settings screen, opened from **Settings** in the
sidebar footer or rail and from the command palette, holds Appearance (theme and language, which
leave the title bar) and Providers with recovery profiles
([ADR-0017](0017-app-wide-providers.md)). Project settings keep Agents, Workflows and Limits and
tools, and are reached from the `⋯` menu or the palette.

**Guided conversations.** A conversation can follow a workflow. The workflow qualifies only if
its nodes are all Agent or HumanApproval nodes in one linear chain, the first node is an Agent
(not a gate) and it has no rework edge.

- The conversation stores the guide in `Thread.guide`: a snapshot of the stages (so editing the
  workflow later does not change a conversation in progress), the current index and a status
  (Running, Waiting, Paused, Done or Cancelled). The `ThreadSupervisor` runs it
  (`src/run/thread.rs`, with the pure rules in `src/run/guide.rs`), not the runner engine.
- The same chat agent runs every stage, as one turn each in its native session. The stage's text
  is the node's `brief`, or the node profile's role and instructions when the brief is empty,
  under a "Stage i/n: Title" header, sanitized, redacted and capped. That text is only a prompt.
  The conversation's own profile, permission mode and budget stay in charge, and the node's
  profile grants nothing. Only the operator's own text is stored as a message.
- Stages and approval gates appear inline as stage cards ("Stage i/n", title, status).
- After a clean turn the next stage is sent. A gate waits for the operator's Approve, and the
  operator can keep chatting meanwhile. If Approve cannot send the next stage, the guide stays
  waiting.
- Stop, interrupt, a budget limit or a failure pauses a running guide, and so does reopening the
  project (an app restart). The operator chooses Continue or Cancel. A guide waiting at a gate
  keeps waiting. Cancel returns the conversation to a normal chat and is refused
  (`guide_state`) while a turn is active.
- If queued messages exist after a clean stage, the guide moves to the next stage and pauses so
  the queue runs first. After the last stage it is Done instead.
- A conversation whose guide is Done or Cancelled can start another. Starting may carry no text,
  and then the stage prompt is the whole message.
- A guided conversation creates no Task, Run, worktree per stage or branch per stage. It uses the
  conversation's own location, Worktree or Local.
- Refusals are machine-readable: `flow_not_guided`, `guide_active` and `guide_state`.
- A second default workflow, "Guided: plan, approve, build, review" (`plan`, `approve_plan`,
  `build`, `review`), is seeded in new projects that start from the defaults. Its briefs ask for
  a plan, a small change and a review, and say not to change files in the plan and review stages.
  They are text only.

**Run results in chat.** When a conversation hosts a multi-agent run card, the next chat turn gets
a bounded, redacted block of results: the flow and status, the failure cause, the plan summary and
up to 10 items, the worker summaries and up to 20 changed paths, the review verdict and up to 10
findings, and any other report as one short line. Finished runs are included when they ended
since the last turn began, or all of them when the session is newly opened, newest first, at most
3 runs, 3,000 characters per run and 6,000 in all (the body, not the preface). The block is
wrapped as untrusted data between lines that carry a code made for that turn, and is put ahead of
the operator's message without being stored. Each run still in progress adds one status line. The
run engine is unchanged.

## Consequences

- Orchestrated runs and guided conversations are two modes. Use a run for parallel agents,
  isolated worktrees and integration, and a guided conversation for one agent and ordered stages.
- A guided stage is only as strong as the conversation's own limits. The brief can ask for more
  than the profile allows, and the gate and the client still refuse it.
- Stage text comes from workflow configuration. Only the seeded guided workflow sets a `brief`
  today, because the workflow editor keeps it but does not edit it; other workflows use the node
  profile's role and instructions. Run results are agent output, so the chat agent treats them as
  data.
- Navigation is easier to find for chat and slightly further away for Tasks and Runs.
- This amends the specification line that the workflow engine "remains the orchestrated mode"
  (now orchestrated runs and guided conversations), the navigation in
  [ADR-0014](0014-multi-project-harness.md), and [ADR-0015](0015-interactive-sessions.md), which
  gains guided turns on its sessions and keeps its admission, permission and budget rules.
