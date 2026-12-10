# Pending: restrictions SAIO imposes on its own

Temporary list, to be removed once each item is either made a user setting or accepted.

The aim: SAIO imposes no behaviour restriction of its own, and each user configures theirs.
Push, pull request and merge already work this way. These do not yet.

"Partly" means the user can influence it but cannot turn it off.

## Chat

| Restriction | Where | User control |
| --- | --- | --- |
| Shell wrappers (`sh -c`, `cmd /c`, `pwsh -c`) are denied | `src/run/session/gate.rs` | None |
| Command and process substitution (`$(...)`, backticks) is denied | `src/run/session/gate.rs` | None |
| An unmapped tool call asks even in Auto | `src/run/session/gate.rs` | Partly: assign it as a tool |
| `.git/` and `.saio/` writes and deletes are denied | `src/run/session/paths.rs` | None |
| Codex terminal input, root grants, MCP elicitation and dynamic tool calls are refused | `src/run/session_codex.rs` | None |
| Multi-file patches and moves in Codex always ask | `src/run/session_codex.rs` | None |
| Push and Open pull request buttons always ask for confirmation | `src/run/thread/git.rs` | None |
| Git buttons are refused for Local threads | `src/run/thread/git.rs` | None |
| Chat needs Windows and Claude Code `2.1.x` or Codex `0.172.x` | `src/run/backend.rs` | None |

## Agent permissions in workflows

| Restriction | Where | User control |
| --- | --- | --- |
| Claude Code gets a shell only with read, write, delete, open network and no denied path | `src/run/agent/controls.rs` | Partly: grant all of it |
| A profile that can write cannot use custom tools without the shell | `src/run/agent/controls.rs` | Partly: grant the shell |
| Codex is refused with denied paths, denied commands, write without delete, or Git read off | `src/run/agent/controls.rs` | Partly: change the profile or policy |
| `allowlist` and `restricted` network, path lists and secrets are refused | `src/run/agent/controls.rs` | None |
| The default tool policy denies paths and commands, so a shell is refused out of the box | `src/model/providers.rs` | Yes: empty the lists |
| `git.push` off is not held on Codex, whose sandbox has no rule about push (not verified with a real client) | `src/run/agent/controls.rs` | None |
| Read-only roles need a write override, and push counts as writing | `src/flow.rs` | Yes: override |

## Client launch and environment

| Restriction | Where | User control |
| --- | --- | --- |
| The user's client settings, MCP servers, hooks, rules and slash commands are not loaded | `src/run/agent/plan.rs`, `src/run/session_claude.rs` | None |
| Codex features (hooks, plugins, apps, browser, computer use, multi-agent, images) are off | `src/run/agent.rs` (`CODEX_OFF`) | None |
| Codex sandbox is `read-only` or `workspace-write`, with no extra writable roots | `src/run/agent/plan.rs`, `src/run/session_codex.rs` | None |
| Codex agents may be unable to commit or push from a worktree inside that sandbox (not verified) | `src/run/agent/plan.rs` | None |
| Clients get an environment allowlist: no tokens, provider keys, `GIT_*` or `NODE_OPTIONS` | `src/run/backend.rs` | Partly: push adds the SSH agent and `gh` paths |

## Git done by SAIO

| Restriction | Where | User control |
| --- | --- | --- |
| Repository hooks and commit signing are off, and push uses `--no-verify` | `src/run/git/exec.rs`, `src/run/git/vcs.rs` | None |
| Push is never forced, and only `origin` is used | `src/run/git/vcs.rs` | None |
| Merge is a merge commit only | `src/run/git/config.rs` | None |
| The pull request always targets the default branch, so a run started from another branch carries its commits along when merged | `src/run/git/config.rs` | None |
| Push, pull request and merge approvals never expire, because the editor drops `expiry_hours` for this step | `src/ui/workflows/form.rs` | None |

## Fixed limits

| Restriction | Where | User control |
| --- | --- | --- |
| Flow concurrency at most 8, rework loops 1 to 10, budget above zero | `src/flow.rs` | Partly: within the range |
| One active run per project, one active Local turn | `src/run/mod.rs`, `src/run/thread/turns.rs` | None |
| 3 questions per agent, 16 plan items, 8 rework notes | `src/run/report.rs`, `src/model/runs.rs` | None |
| 10 queued messages, 8 attachments, 10 minute idle close | `src/model/threads.rs`, `src/run/thread.rs` | None |
