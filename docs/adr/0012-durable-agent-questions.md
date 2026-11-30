# 0012. Agent questions survive client sessions

- Status: Accepted for fresh continuations
- Date: 2026-11-30
- Supersedes: [0011](0011-agent-questions.md)

## Context

The original runner relied on one client session per node. Closing the app could lose
questions and answers. Continuations each got the full step limits, and a node with
parallel instances could never ask. A persisted transcript contains unredacted data.

## Decision

- Each agent instance has its own pending question and bounded, redacted answer
  history. Accepting an answer or delegating the decision is a durable state change.
  A continuation carries the instance's remaining turn, tool, time and cost allowance.
- Checkpoint writer changes when the question is asked. Retain and revalidate the
  worktree when the operator resumes. Rebuild a missing tree from its worker branch.
- Continue a native session only once its transcript ownership, resume controls and
  accounting are established. The measurements below leave both providers in the
  ephemeral mode. Each continuation starts with the saved questions and answers.
- Any future persistent adapter must establish transcript ownership before launch.
  Use a verified exclusive location or a verified preassigned session ID with
  independent local ownership evidence. Only delete transcripts listed in the run's
  manifest, at node success, terminal run cleanup and project open. Keep transcripts
  required by pending continuations of interrupted runs. The manifest implementation
  is exercised with temporary directories and awaits a verified adapter.

## Manual measurements

The [two-turn probe](../development.md#try-a-question-by-hand) ran on Windows with the
installed `.cmd` shims.

- **Claude Code 2.1.332.** The default-home auth status reported a sign-in. Both
  default-home headless starts returned a sign-in error with zero tokens and USD,
  so there was no resumed turn or evidence about cumulative cost and the budget flag.
  An empty `CLAUDE_CONFIG_DIR` had a separate sign-in state. Its first turn also failed
  auth, honored the preassigned UUID in the init event, and created
  `<CLAUDE_CONFIG_DIR>/projects/<encoded-worktree>/<id>.jsonl`. The default-home
  attempts produced no matching transcript under `~/.claude`.
- **Codex 0.172.0.** Two default-home pairs exited successfully with `--json` and
  `--output-schema` enabled on resume. Each resume emitted one `thread.started`
  event with the original ID and an output matching the schema. The trace recorded
  `read-only` for both the explicit workspace-write baseline and the
  `-c sandbox_mode=read-only` resume. Neither pair produced a completed shell
  command or a write marker, so enforcement and the effect of the override remain
  inconclusive. The transcript was
  `~/.codex/sessions/YYYY/MM/DD/rollout-YYYY-MM-DDTHH-MM-SS-<id>.jsonl`.
  An empty `CODEX_HOME` had a separate sign-in state. Its first turn failed auth
  but wrote the same relative transcript path under that home.

Both clients can create a transcript on a failed start. The runner therefore keeps
Claude Code's `--no-session-persistence` and Codex's `--ephemeral` enabled for
question turns. Existing transcripts from older versions have no ownership entry.

## Consequences

An operator can reopen a run with simultaneous questions and answer each independently.
Existing runs keep their schema version. Transcript cleanup requires both a manifest
entry and independently verified ownership. Event counters can stop a client when they
observe an overage, and a provider that does not report USD usage cannot supply an
exact cost. Record the observed enforcement and accounting limits with the measurements.
