# 0011. Agents ask the operator by ending the step and resuming the client session

- Status: Superseded by [0012](0012-durable-agent-questions.md)
- Date: 2026-11-29

See [ADR-0012](0012-durable-agent-questions.md) for durable questions and the manual
client measurements.

## Context

Agents run headless: the prompt goes in on standard input once, the clients run with no
permission prompts (`--permission-prompts none`, `approval_policy=never`) and without a session
(`--no-session-persistence`, `--ephemeral`), and the [runner](../agents/runner.md) kills a
client that stops making progress. An agent that needs a decision only the operator can make
(which database, which of two readings of the task) has to guess or fail. Nothing can be
written to a running client, so the question has to leave the process and the answer has to
come back to a process that remembers what it was doing.

## Decision

- **A question ends the step.** An agent whose profile has `can_ask` (off by default,
  `AgentPermissions.can_ask`) answers with `{question, report}`, exactly one set. The
  engine records the question on the node (`awaiting_answer`) and the run waits for the
  operator like for an approval. No client process stays open while it waits.
- **The answer continues the client's session**, not a new conversation: `claude -p --resume
  <id>` and `codex exec resume <id>`, with the same permissions, schema and limits. The
  alternative, a new start with the answer written into the prompt, costs the whole prompt and
  the agent's work again on every question. The operator chose to continue the session.
- **The work is kept with it.** The step that asked is committed as any step is, and the
  continued step builds its worktree on the node's worker branch, so the files match what the
  conversation remembers. Starting from the run branch would silently drop the agent's work.
- **Only plain session ids are passed on**, checked (letters, digits, hyphens, at most 64,
  not starting with a hyphen), and a client that names none cannot be continued.
- **Bounded.** One instance per node, three questions per start, a question of at most 1000
  characters, an answer of at most 4000, and each turn counts as an agent run against the
  budget. The question is untrusted text like a plan item.
- **Documents without a migration.** The new fields are `#[serde(default)]`, as in
  [ADR-0010](0010-custom-tools.md), and the schema version is unchanged.

## Consequences

- A step that may ask leaves the client's own record of the conversation on disk, outside
  `.saio/`, unredacted, until the operator removes it. This is the price of continuing a
  session, it applies only to agents the operator opted in, and it is in the
  [security model](../security.md). Without `can_ask` nothing changes.
- A retry, a resume after the app closed and a rework start over in a new session, so an
  answer is lost with them. A pending question does not survive the app closing.
- Both clients' resume behavior was checked against their help text, not against a run: Codex's
  `exec resume` takes no `--sandbox`, so the sandbox is passed as `-c sandbox_mode=`. A client
  update that changes either has to be caught by the next manual run, because no automated
  check may call a real client.
- A fan-out or per-item node with several instances cannot ask. Per-instance sessions would
  lift that.
- Limits apply per turn, so a step with three questions can use up to four times a limit. Files
  Git ignores do not survive into the continued turn, though the conversation may remember
  them. A question cannot be dismissed, only answered, or the run cancelled.
- Whether Claude Code's reported cost is cumulative over a resumed session is unverified, and
  could count the earlier turns twice.
