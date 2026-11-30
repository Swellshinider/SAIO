# 0013. Resume interrupted native agent sessions

- Status: Accepted, pending client verification
- Date: 2026-11-30

## Context

A client can exit after a connection failure while a step still has work in its
worktree. An operator needs to continue the same conversation and keep that work.
[ADR-0012](0012-durable-agent-questions.md) defines the independent question history
and the requirements for owning transcripts.

## Decision

- Resume is manual and applies to one agent instance. A resumed client receives its
  original session ID, worktree, controls and remaining allowances. Finished siblings
  keep their results. Run-level Resume also works after a clean stop and reopen.
- A recovery profile is opt-in and dedicated to one native provider for the local
  user. The operator signs in with the client. The runner records launch ownership,
  verifies transcript metadata and worktree checkpoints before resuming, and rechecks
  manifest ownership before cleanup. A missing or unsafe session requires an explicit
  fresh attempt. Session references from older runs carry no new ownership proof.
- Enable a combination of provider, version, OS and architecture after a manual
  check verifies same-session context, ownership, permission enforcement and usage
  accounting, including the Claude Code resume budget. Use ephemeral execution for
  combinations outside the allowlist. [The probe](../development.md#verify-session-recovery-by-hand)
  describes the evidence required.

## Consequences

The allowlist is empty pending verification. Claude Code 2.1.332 could not sign in
for a headless turn in the previous Windows measurements. Codex 0.172.0 resumed the
same thread on Windows, but neither sandbox setting was exercised by a completed shell
command. These measurements are recorded in [ADR-0012](0012-durable-agent-questions.md).

The provider profile contains plaintext session history until cleanup or provider
retention removes it. A hard crash before a usable checkpoint can leave a session
unavailable. An operator can still explicitly restart the step.
