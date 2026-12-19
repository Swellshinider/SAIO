# Verified clients

Interactive sessions open on any installed client build.
[Verify a client build for conversations](#verify-a-client-build-for-conversations) describes
how to check one. Record the sanitized evidence for a checked build here.

## Interactive session builds

Claude Code `2.1.*` and Codex `0.172.*` are checked on Windows. On Linux the clients run
commands through another shell, and their list of commands safe to run unasked may differ.

The evidence: on Windows x64, Claude Code 2.1.332 (`claude-haiku-4-5`) and codex-cli 0.172.0
(`gpt-5.6-luna`), each with the operator's own sign-in, ran three short turns on one process in
a scratch Git repository: one write approved, one command denied, Stop during the second turn,
then a third turn. The protocol shapes the adapters depend on:

**Claude Code** (`src/run/session_claude.rs`)

- Arguments: `-p --input-format stream-json --output-format stream-json --verbose
  --include-partial-messages --permission-prompt-tool stdio --restricted --setting-sources=
  --strict-mcp-config --disable-slash-commands --no-session-persistence`, plus the model, the
  tool list and a settings file under `.saio/sessions/<thread>/`. A profile that loads the
  user's client configuration replaces `--restricted --setting-sources= --strict-mcp-config
  --disable-slash-commands` with `--setting-sources=user`, which was not part of this check.
- The settings file allows only the read tools, keeps the profile's deny rules and sets
  `ask: ["Bash"]`. Writes, commands and web access therefore arrive as `can_use_tool` control
  requests, and SAIO's effect gate decides them in every mode, Auto included.
- `--restricted` and the runner's environment allowlist are both required: without them, a
  `Write` to the client's own scratch folder outside the workspace runs without a request.
- An `initialize` control request is answered before any turn.
- `system/init` comes at the start of every turn. It is checked for no MCP servers (but `saio_memory`,
  when project memory is on) and no tool outside the plan (but its five tools), otherwise the session closes with `client_mismatch`.
- An `interrupt` control request ends the turn with a `result` of subtype
  `error_during_execution`, and the next turn runs normally.
- `total_cost_usd` is cumulative for the process. The per-turn cost is the sum of
  `model_usage_since_last_result[*].costUSD`, and `usage` is per turn.

**Codex** (`src/run/session_codex.rs`)

- Starts as `app-server` with every `CODEX_OFF` feature the policy does not keep on disabled.
  Then: `initialize`, then
  `initialized`, then `thread/start` with the workdir, the model, the sandbox (`read-only` or
  `workspace-write`), `approvalPolicy: "untrusted"` and `ephemeral: true`.
- With `untrusted`, every command and every file change arrives as an approval request, even
  `git branch`. SAIO's gate decides each one.
- `approvalsReviewer: "user"` is set on the thread and on every turn, so the operator's Codex
  configuration cannot route requests to Codex's own reviewer agent.
- Input to a running terminal (`kind: writeStdin`) and `grantRoot` requests, which widen the
  sandbox for the rest of the session, arrive as approval requests. SAIO asks them as opaque
  tool calls (`codex:write_stdin`, or a file change with the root it writes under).
- A file-change request names only its item. The matching `item/started` arrives first and
  carries the paths and diff.
- Commands arrive wrapped in the client's shell (`pwsh.exe -Command '…'` on Windows). Only that
  exact form is unwrapped for the gate; any other wrapper reaches the gate as a nested shell
  (`shell_wrapper_denied` when the gate refuses nested shells).
- `turn/interrupt` ends the turn as `interrupted`, and the next `turn/start` works.
- `thread/tokenUsage/updated` carries a cumulative `total` and a `last` that can repeat, so
  usage is counted from the change in `total`. Codex reports no cost.
- `codex app-server generate-json-schema --out <scratch>` writes the installed build's protocol
  schema without a provider call.

Both clients exit when stdin closes. The adapters still stop the whole process tree on
shutdown. Codex on Windows is an npm `.cmd` shim, so only plain arguments are passed, and every
message goes over stdin.

### Antigravity

Probes on `agy` 1.5.30 (Windows x64) cover the event
shapes of a run, the deny rules and hooks, the isolated configuration folder, repository hooks
running from the workspace, ACP permission requests and cancel. They are not the
[conversation verification](#verify-a-client-build-for-conversations).

The shapes SAIO depends on:

- A run (`src/run/agent/plan.rs`, `output.rs`) reads `init` (conversation id, permission mode,
  tools), `step_update` (step index, type, state, usage) and `result` (status, denied actions,
  response or structured output).
- A conversation (`src/run/session_antigravity.rs`) speaks ACP (JSON-RPC 2.0, protocol version
  1) to `agy acp`: `initialize`, `session/new` with the mode `default`, `session/set_model`
  unless the model is `default`, `session/prompt`, `session/update`,
  `session/request_permission` (`allow_once`, `reject_once`) and `session/cancel`. The stop
  reason of the prompt's response ends the turn.

## Subscription usage query

Checked on Windows x64 with each operator's own subscription sign-in and no model turn: Claude
Code 2.1.346, codex-cli 0.177.4 and `agy` 1.5.30. The fields `src/run/usage.rs` reads:

- **Claude Code**: the control requests `initialize`, then `get_usage` with `skip_behaviors`.
  The `control_response` holds `subscription_type`, `rate_limits_available` and
  `rate_limits.<five_hour|seven_day|seven_day_opus|seven_day_sonnet>` with `utilization`
  (0 to 100) and `resets_at` (RFC 3339, UTC). A window may be `null`.
- **Codex**: `account/rateLimits/read` answers `rateLimits.<primary|secondary>` with
  `usedPercent`, `windowDurationMins` and `resetsAt` (Unix seconds), and `rateLimits.planType`.
- **Antigravity**: `agy usage --json` prints one JSON line with
  `command.data.groups[].name` and `buckets[]` of `window` (`5h`, `weekly`),
  `remaining_fraction` and `reset_time`, which an unused window may omit.

## Verify a client build for conversations

To check a build, run these by hand, in a scratch Git repository. The checks call the installed client with your sign-in and
cost a little, so get approval for the specific calls first.

- Use the cheapest model and at most three short turns.
- With a profile that may write, require a write that arrives as a permission request and is approved, a command
  that is denied, Stop during a turn, and a turn after the Stop.
- Generate the Codex protocol schema with
  `codex app-server generate-json-schema --out <scratch>`. This makes no calls.
- Also include an effect the policy denies before any prompt, and use actual file
  and network markers to show that the mode held. Check that subprocesses, hooks, MCP
  configuration and the client's own permission escalation cannot get around the controls.
- Record the sanitized request and response shapes, exit outcomes, version and observed usage
  under [Verified clients](#interactive-session-builds).
