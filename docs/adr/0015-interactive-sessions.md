# 0015. Native interactive sessions and live permissions

- Status: Accepted, pending client verification
- Date: 2026-11-30

## Context

The workflow runner delegates individual jobs to native clients. Conversations need a
long-lived process for streaming, interruption and approvals within a turn. The same local
operator and project policy must govern every side effect.

## Decision

- A project supervisor opens one interactive session per active thread through `Backend`.
  Keep stdin open, parse bounded newline-delimited protocol messages on stdout and drain
  stderr independently. Reuse `process.rs` and the runner's executable lookup, environment
  allowlist and process cleanup. Automated checks use fake sessions and subprocesses.
- Claude Code uses `-p --input-format stream-json --output-format stream-json` and its host
  permission protocol. Codex uses `codex app-server` over stdio. Verify each client's actual
  startup controls before accepting a turn. There is no SAIO network listener or MCP server.
- Each thread admits one turn at a time. Stop interrupts that turn. If the client cannot
  confirm the interruption, close the session and reconcile the turn. Close idle client
  processes after the project's configured timeout, initially 10 minutes. Resume a lost
  process only with the exact provider, version, OS and architecture allowed by
  [ADR-0013](0013-native-session-recovery.md), verified ownership and the current controls.
  Otherwise the operator can explicitly start a new session with bounded, delimited,
  redacted excerpts of the conversation treated as untrusted input.
- The thread inherits its mode from the profile and may change it between turns. Existing
  profiles default to Read-only when they lack write permission and to Ask otherwise.
  Read-only prevents writes, including through commands. Ask requires a distinct operator
  approval before each write, exec or network effect. Auto permits actions within the
  thread's workspace and effective policy without an inline prompt. None of the three modes
  grants permissions beyond the profile and project policy.
- Enforce denied paths and commands, network mode and allowed hosts before any effect in
  every mode. An action the policy denies is recorded as denied and never prompts. Bind a
  one-time answer to its live session, turn, request ID and exact action. Reject stale,
  ambiguous and replayed requests, persistent grants and unverified mode or policy
  combinations. Deny pending requests before shutting down. Push and PR creation use two
  separately approved Git jobs.
- Store ordered thread items as existing SQLite JSON documents. Redact text before
  saving or logging, including partial messages, reasoning summaries, tool output, approval
  descriptions and diffs. Keep native routing IDs distinct from display text. Render agent
  content as untrusted text. After a crash, reconcile an active turn as interrupted without
  replaying it or granting any outstanding approval.
- Worktree threads use an owned Git worktree with a recorded base. Local threads require an
  explicit choice and permit one Local turn per project. An adapter must enforce the
  selected workspace boundary, including protection of shared Git and SAIO state.

## Budget

Use the project's run budget as the starting allowance of each thread. Count admitted user
turns against the agent-run limit. Charge observed tokens, USD and active time, including
usage reported before a stop or failure. Normalize cumulative counters only when their
semantics have been verified. Display unavailable cost separately from measured usage.
Apply hard limits before admitting another turn and as soon as reported usage or elapsed
time reaches a bound during a turn. Apply the configured warning action at the threshold.
A pause for approval stops the turn when it cannot be safely paused and holds the next
send pending an operator decision. Extending a limit increases that thread's persisted
allowance for the exhausted dimension and preserves the consumption already recorded.
Accounting based on client events can arrive after spending. Record that delay and any
cap the client cannot enforce in its capability evidence.

## Installed-client measurements

The following were measured on Windows x64 on 2026-11-30 using version, help, argument
validation, the locally generated Codex schema and a stdio handshake from an empty
workspace with isolated, unsigned-in profiles. These checks used no provider turns.

| Client | Observed | Pending manual evidence |
| --- | --- | --- |
| Claude Code 2.1.332 | With print mode, stream JSON input and output, `--verbose` and `--permission-prompt-tool stdio`, an `initialize` control request returned `control_response` with the matching request ID and subtype `success`. Closing stdin exited with status 0. Help lists `--include-partial-messages` and `--permission-prompts host`. | Verify `can_use_tool`, two turns on one process, interrupt, enforced policy, and per-turn versus cumulative USD. |
| Codex 0.172.0 | `app-server --stdio` returned a result with the matching `initialize` request ID and exited with status 0 after stdin closed. The probe first exited with status 1 before replying when its `CODEX_HOME` directory did not exist, then succeeded with a precreated directory. The schema includes `thread/start`, `thread/resume`, `turn/start`, `turn/interrupt`, command, file-change and permissions approval requests and thread token usage. The file-change request identifies the item without carrying the patch. | Verify live approval IDs and event order, correlation with the exact patch, blocking before effects, interruption, isolation and accounting. |

The Claude probe also used `--no-session-persistence`, `--setting-sources=` and
`--strict-mcp-config`. It sent a single `control_request` with `request.subtype` set to
`initialize`. The Codex probe sent only `initialize` with `params.clientInfo` and a
request ID. Neither probe sent a user message or began a turn.

Generate the installed Codex schema with `codex app-server generate-json-schema --out <scratch>`.
Use a scratch Git repository and dedicated client profiles to verify the protocol before
implementing the adapters. Get approval for the specific authenticated calls. For both
clients, require two turns on one process, a successful turn after Stop, and evidence from
actual filesystem and network markers that the requested mode held. In Ask, include an
allowed effect, a rejected effect and an effect denied by policy before prompting. Verify
that subprocesses, hooks, MCP configuration and native permission escalation cannot bypass
the controls. Record sanitized request and response shapes, exit outcomes, versions,
observed usage and any unsupported combinations. The [recovery probe](../development.md#verify-session-recovery-by-hand)
has separate requirements for resume after process exit.

## Worktrees and operator Git jobs

The thread worktree and Changes implementation uses the runner's `Vcs` boundary. A Worktree
thread records its base commit and `base_branch`, the project's checked-out branch when its
worktree is first made. Older threads and a detached HEAD may lack `base_branch`; Merge then
refuses rather than guessing a target. Changes compares with the recorded base commit; Local
threads compare with `HEAD` and have no Git actions.

Operator commit and discard validate the owned worktree. Merge is an explicit operator action
into the recorded base branch in the project checkout, allowed only on that branch with a clean
tree and no merge/rebase in progress; a conflict is aborted without changing the checkout.
Push and PR creation are separate persisted `GitJob` items, each approved once for its thread,
branch and head and run on a worker off the supervisor and UI threads. These operator jobs do
not grant an agent turn permission to push or change the live permission decision above.
See the [security rules](../security.md#git-and-gh).

## Consequences

The wire format alone cannot certify a permission mode. The UI disables unsupported
provider, version, platform, workspace and policy combinations with a reason. The
[ADR-0013](0013-native-session-recovery.md) resume allowlist remains empty pending its own
verification. An expired session still leaves the conversation available in the project.
The workflow engine keeps its existing scheduling, approvals and budgeting.
