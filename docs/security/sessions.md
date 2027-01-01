# Interactive sessions

Each open project runs a `ThreadSupervisor` (`src/run/thread.rs`) under the project's
exclusive `.saio/lock`, shutting down live sessions and withdrawing pending approvals before
the lock is released. On open, `Store::interrupt_threads` reconciles any active turn as
`interrupted` and withdraws any outstanding approval without ever granting it or replaying the
turn.

## Session lifecycle

- The supervisor opens one interactive session per active thread through `Backend`
  (`Backend::open_session`), keeps the client's standard input open, reads bounded
  newline-delimited protocol messages from standard output and drains standard error
  separately. It reuses the runner's executable lookup, environment allowlist and process
  cleanup in `src/run/process.rs`.
- Each thread admits one turn at a time, and at most one `Local` turn runs per project,
  because `Local` threads share the project checkout. Stop interrupts the turn. If the client
  cannot confirm the interruption, the session is closed and the turn reconciled.
- An idle session process is closed after the minutes set in App Settings → Conversations
  (`ThreadLimits`, default 10, 1 to 1440). The conversation limits apply to every project and
  reach running conversations at their next check (`ThreadSupervisor::set_limits`). Sessions open
  with `resumable: false`: a lost or closed process is never resumed. The next
  message opens a fresh session, and the conversation stays available in the project.
- When a new session process opens on an existing thread (after idle shutdown, a restart, or a
  profile, policy, model, mode, skills or local server address change that needs a fresh process), SAIO prepends a
  bounded (at most 12,000 characters total, 2,000 per message), freshly sanitized and redacted
  excerpt of recent conversation messages wrapped in
  `-----BEGIN CONVERSATION HISTORY <nonce>-----` / `-----END CONVERSATION HISTORY <nonce>-----`
  markers using the 128-bit random nonce and hyphen neutralization from `src/run/agent.rs`. The
  prompt labels the excerpt as untrusted context data that grants no permissions and overrides
  no rules, and SQLite stores only the operator's clean message.

## Permission modes and the effect gate

A conversation derives its execution mode from its current agent profile unless it is in `Plan`
mode. A profile without write permission (file write, file delete, Git commit or Git push) uses
Read-only. A profile with write permission uses Ask on Codex, which cannot enforce the denied
paths and commands unattended, and on Antigravity, which is held through its permission
prompts, and Auto on Claude Code.
The mode stays fixed for the active turn, and a stored non-`Plan` mode is refreshed when the next
turn starts. The composer changes the model and toggles `Plan` mode between turns; other
permissions belong to the agent profile.

- **Read-only** prevents writes, including through commands.
- **Plan** keeps turns read-only across Claude Code, Codex and Antigravity until the operator
  approves a plan or exits Plan mode. `evaluate_effect` denies every side effect fail-closed with
  `plan_mode` (`PolicyDenied("plan_mode")`), never prompting.
- **Ask** requires a distinct operator approval before each write, command or network effect.
- **Auto** permits actions within the thread's workspace and effective policy without an
  inline prompt.

No mode grants anything beyond the profile and the project policy. `src/run/session.rs`
enforces the fail-closed effect gate (`evaluate_effect`) in every mode: writes and deletes
under `.saio/` (SAIO's own data), `ToolPolicy::denied_paths` (the default policy lists
`**/.git/**`, so `.git/` metadata is protected until the user removes that entry),
`ToolPolicy::denied_commands`, a Git action the profile does not give the agent
(`git_commit_denied`, `git_push_denied`, `git_pr_denied`, `git_read_denied`), network hosts
the policy does not allow, and capabilities outside the profile are denied at once
(`PolicyDenied`), recorded as denied, and never prompt. In `Ask`, a one-time approval reply is
bound to its live `(session_epoch, turn, request_id)` and exact action; stale or replayed
replies are rejected with `approval_stale`. A reply never grants a session-wide or persistent
permission, and pending requests are denied before a session shuts down.

- **Nested shells and substitution.** A nested shell (`sh`, `bash`, `zsh`, `dash`, `fish`,
  `cmd`, `pwsh`, `powershell`; `shell_wrapper_denied`) and command or process substitution
  (`$(...)`, backticks, `<(...)`, `>(...)`; `denied_command`) are refused only when they could
  hide something: the policy denies commands, a Git right (read, commit, push, pull request) is
  not the agent's, or the profile has a guarded shell. Otherwise they run like any command.
- **Git rights.** Each of Commit, Push and Open pull request is Manual or Autonomous on the
  profile (`git.commit`, `git.push`, `git.pull_request`), and Git read is a switch. Autonomous
  lets the agent run `git add` or `git commit`, an unforced `git push`, or `gh pr create` as one
  plain command, even without `shell_execute`: no expansion, redirection, second command or
  leading `NAME=value` or wrapper. A forced push is an ordinary shell command. The permission
  mode still applies: asked in `Ask`, at once in `Auto`. Manual leaves the action to the
  operator's buttons, which are separate operator [Git jobs](git.md#git-and-gh).
- **Opaque tool calls.** A tool call SAIO cannot check against the file, command and network
  rules (a Codex multi-file patch, move or root grant, terminal input, an Antigravity folder search, any
  unmapped tool) asks
  in `Ask` and is denied in Read-only and Plan. In `Auto` an assigned custom tool whose command clears
  the policy runs, and anything else follows the tool policy's escalation default ("When a
  request is outside the policy"): allow, deny (`tool_denied`) or ask, which is the default.
- **Guarded shell.** A profile with "Shell with best-effort rules" (`guarded_shell`) is told
  in its preamble not to run destructive actions without the operator's approval, and every
  command SAIO recognizes as destructive asks the operator, in `Auto` as in `Ask`: `rm`, `del`,
  `erase`, `rmdir`, `rd`, `Remove-Item`, `ri`, `format`, `shred`, `git clean`,
  `git reset --hard` and `git checkout --`. The match is by program name in each part of the
  command (split at `;`, `&`, `|` and line breaks), best effort: a wrapper such as `xargs rm` or
  a script is not seen. The gate does this for every client.

All streaming fragments, reasoning summaries, tool I/O, diffs, approval descriptions and
queued follow-up messages pass through boundary-aware redaction and ANSI and bidirectional
control stripping before storage. Native routing IDs are kept apart from display text. Agent
messages and expanded reasoning render as [safe Markdown](../security.md#safe-markdown); tool I/O, diffs,
approvals, errors and operator and queued messages render as plain text. Queued messages are
bounded per thread by App Settings → Conversations (default 10, 1 to 100, `queue_full` past
it), pop atomically only when a turn is admitted,
and never auto-dispatch after Stop, turn failure, budget exhaustion or crash and restart
recovery (`Store::interrupt_threads`).

The first turn of every new interactive session process includes the sanitized, redacted
profile identity, role, preset and custom instructions (each instruction field bounded to 4,000
characters), plus its active mode and effective permission and capability boundaries (listing
only enabled, policy-permitted assigned custom commands in `Ask` and `Auto`, as operator text).
The preamble forbids effects in Read-only and Plan modes, warns about disabled writing and shell
execution, and states that operator chat cannot override permissions. This is model guidance;
the runtime and client controls still enforce permissions. Switching to or from `Plan` mode
(`ThreadCommand::SetPermissionMode`, `ThreadCommand::ApprovePlan`, `ThreadCommand::DismissPlan`)
requires an idle, unarchived thread and closes any live client session whose adapter cannot switch
between those modes in place. `ApprovePlan` verifies that the target profile has write permission
(`plan_profile_read_only` otherwise), atomically records approval and switches the thread to the
profile's default execution mode, denies pending approvals while closing the read-only session,
and opens a fresh session with the bounded conversation history excerpt before sending the build
turn. SQLite stores only the clean operator message, without the preamble or conversation-history
wrapper. Reused live sessions receive only that message.

## Thread budget

A thread starts with the project's run budget as its allowance
(`ThreadBudget::from_project_budget`): cost, turns (the project's `max_agent_runs`), tokens and
active runtime. A dimension the project leaves unset is unlimited for the thread too. Admitted operator turns count as turns. Observed tokens, USD and active time are
charged, including usage reported before a stop or a failure, and time waiting on an operator
approval is not counted. Cumulative counters are normalized only where their meaning is
verified (see [Verified clients](verified-clients.md#verified-clients)), and unavailable cost is shown apart from
measured usage. Hard limits apply before another turn is admitted and as soon as reported usage
or elapsed time reaches one during a turn. At the warning threshold the configured action
applies once: `warn` records it, and `pause_for_approval` and `stop` stop the turn and hold the
next send for the operator. **Extend limit** (`ThreadCommand::ExtendBudget`) raises the thread's
persisted allowance for the exhausted dimension and keeps the consumption already recorded.
Accounting from client events can arrive after the spending it reports.

## Worktree threads

A `Worktree` thread works in `.saio/worktrees/<thread>/<thread>`, made and verified with the
runner's Git layer. The effect gate resolves paths against that folder, so an absolute path inside
it is judged by its part below the folder (`.saio` there stays protected, and `.git` as the
denied paths say) and any path
outside it, the project's own checkout included, is denied. A tree whose registration, `.git`
file or branch does not match what SAIO saved is refused with `worktree_failed`, and a thread
that has a branch but no saved checkpoint is never rebuilt blind. Because the folder may then
hold uncommitted work, the error asks the operator to save what they need before deleting it.
Archiving runs `git add -A` and a commit (`SAIO <saio@saio.invalid>`, no hooks and no signing unless the project's policy turns them on) in
the tree, so it saves any secret the agent wrote to a file Git does not ignore, takes
`.gitattributes` filters such as LFS as not applied, turns a nested repository into a link
without its contents, and then deletes files Git ignores along with the folder. The branch
stays. Deleting a conversation does the same unless the operator ticks the branch in the
confirmation: then the folder goes without a commit and the branch is deleted with `git branch -D`,
dropping unmerged work. A `Local` thread, the composer's preselected workspace, works in the project checkout. Its
Commit (`git add -A` and a commit) and Discard (`git reset --hard` and `git clean -fd`,
excluding `/.saio/` and keeping ignored files) act on the checkout itself. It has no branch of
its own, so Merge, Push and Open pull request need a `Worktree` thread
(`git_action_local_unsupported`).

## Client adapters

`RealBackend::open_session` starts the native adapter of the profile's provider, on any installed
build. Each adapter's startup checks close a session whose client does not come up with the controls
asked for (`client_mismatch`); the builds checked by hand are listed in
[verified clients](verified-clients.md#verified-clients). The client is found and started the way the runner starts it: the PATH lookup, plain
arguments for a `.cmd` shim, the environment allowlist (with the [local server](agent-processes.md#local-servers)
variables for a local server provider), and a process-tree kill on shutdown, close or crash. Every message goes over stdin. SAIO opens no network listener, and the only MCP servers it
offers a client are the stdio [project memory](#project-memory) server (`saio_memory`), the stdio
[subagent delegation](#delegated-subagents) server (`saio_subagents`, only in `ChatMode::Project`
parent conversations when enabled), and, exclusively in `/config` conversations, the stdio
[SAIO configuration](#saio-config-and-help-modes) server (`saio_config`). The wire format alone cannot certify a permission mode, so each adapter
checks the client's start-up controls before it accepts a turn.

- Claude Code runs with `--restricted`, no setting sources but SAIO's file, no MCP servers
  (but the project memory one, when it is on) and the host permission protocol. A profile with "Load my client configuration"
  (`load_user_config`) runs with `--setting-sources=user` instead, without `--restricted`,
  `--strict-mcp-config` and `--disable-slash-commands`: the user's settings, MCP servers, hooks,
  rules and commands load, SAIO's settings file sets `defaultMode: default`, and the start-up
  check accepts MCP servers and `mcp__*` tools. An autonomous Git permission makes Bash
  available even without general shell access; the effect gate permits only the plain Git
  actions that permission covers. Its settings file allows only the read tools, so every write,
  command and web request reaches the effect gate as a `can_use_tool` request, which
  `ThreadSupervisor` evaluates against the active `permission_mode`. A change to or from
  `ReadOnly` or `Plan` restarts the client with its narrowed or restored tool list (`READ_TOOLS` in
  `ReadOnly` and `Plan`).
- Codex runs `app-server` with the runner's disabled features (less the policy's "Codex
  features to keep on"), a `read-only` or `workspace-write` sandbox whose writable roots are the
  profile's "Extra writable folders", `approvalPolicy: "untrusted"` and
  `approvalsReviewer: "user"`. Every command and file change therefore reaches the gate as an
  approval request, and never goes to Codex's own reviewer agent. A Codex conversation runs in
  Read-only, Plan or Ask, so the gate and the operator apply the denied commands and paths. Every
  Codex mode switch starts a fresh session process.
- Codex input to a running terminal asks as the tool call `codex:write_stdin`, with the input
  as its summary. A file change that grants a writable root asks with the root it writes under.
  A multi-file patch or a move is one opaque request. Each of these is an opaque tool call (see
  above): asked in Ask and denied in Read-only and Plan. MCP elicitation requests and
  dynamic tool calls are declined, except the approval of a `saio_memory` tool call when project
  memory is on: SAIO has no form for an elicitation and registers no dynamic
  tools. Web search, which asks no one, is off in Codex conversations.

- Antigravity runs `agy acp --gemini-dir=.saio/sessions/<thread>/agy` (an absolute path), a
  configuration folder of SAIO's in place of `~/.gemini`, with `toolPermission: strict` and a
  hook that denies the tools the profile and mode do not allow (including write and shell tools in
  `ReadOnly` and `Plan`). Every other tool arrives as a
  `session/request_permission`, answered once. A read of an absolute path inside the workspace,
  whose name as given and resolved file both pass the gate's path check, is answered without
  asking, as is the project memory ([below](#project-memory)). Read-only file inspection
  (`read_file`, `view_file`, `grep_search`) of the active session's own spilled tool outputs at
  `antigravity-cli/brain/<session_id>/.system_generated/steps/<step>/output.txt` (verified as a
  regular, non-symlink file inside a numeric step folder of that session) is also answered without
  asking, while every other path under `.saio/` (including other sessions, transcripts, settings
  and hooks) stays denied. A search of a folder goes to the
  gate as an opaque tool call, and the gate decides
  everything else, denied paths and commands included. A command whose folder is outside the
  workspace is rejected. A write of
  [repository configuration](agent-processes.md#antigravity-repository-configuration) is
  rejected. A session that is not in the `default` mode, or leaves it, closes with
  `client_mismatch`. A profile with "Load my client configuration" is refused.

## Project memory

With project memory on, a conversation's client starts with the `saio_memory` MCP server and its
five tools (see [Project memory](../architecture.md#project-memory)); a run step's client does
the same ([agent execution](../agents/agent-execution.md#agent-execution)).

- **The tools are the only way an agent writes `.saio/memory/`.** Entries are plain files
  next to the database, so the server is the one place that checks them: ids of 1 to 64
  characters from `a-z`, `0-9` and `-`, text of at most 2000 characters, at most 200 entries,
  text trimmed, stripped of control characters and redacted, a refused link at `.saio`,
  `.saio/memory` or an entry. An invalid call is an error result, never a crash.
- **Entries are untrusted text.** SAIO never puts one in a prompt. An agent that reads one
  treats it as it treats any file of the repository, and the note in its prompt says entries
  are guidance that never expands its permissions. The tools only touch the memory folder, so
  a profile that is read-only otherwise still gets them, in every permission mode, and they
  run without an approval.
- **Claude Code** allows exactly the five tools by rule, and the start-up check accepts that
  one server and those tools, nothing else.
- **Codex** gets the server with `default_tools_approval_mode=approve`. A Codex conversation
  answers an approval request for a `saio_memory` tool call with yes, and every other MCP
  elicitation is still declined.
- **Antigravity** gets the server in ACP `session/new`, with the allow rule
  `mcp(saio_memory/*)`. The client still asks in a conversation, so SAIO answers yes to a
  `call_mcp_tool` of `saio_memory` and to a read of a regular `.json` tool description in its own
  `antigravity-cli/mcp/saio_memory/` folder.
- The server is the SAIO executable started with the project folder as its only argument. It
  reads standard input only, with a line limit, and opens no socket.

## SAIO Config and Help modes

Conversations in `/config` (`ChatMode::Config`) and `/help` (`ChatMode::Help`) modes enforce
strict workspace read-only boundaries:

- **Read-only project workspace.** Both modes force `PermissionMode::ReadOnly` across every
  client adapter, blocking project file writes, file deletions, shell commands, and Git
  mutations fail-closed. New threads in either mode use `ExecutionLocation::Local` without
  creating a Git worktree, and neither mode attaches `saio_memory` or injects project coding
  skills or instructions.
- **`saio_config` stdio MCP server.** Attached only when the conversation is in `/config` mode,
  the server runs as `saio --config-mcp <config_dir> <project_root>`, reads standard input only
  with a line limit, and opens no network socket. It refuses symlinks on `<config_dir>`,
  `<project_root>/.saio/`, and their database files, validates every write through `Store` (and
  workflow validation through `src/flow.rs`), updates only allowlisted safe preference keys in
  `recent.json`, and never reads, returns, or writes secret values (`saio_list_secret_names`
  exposes only secret metadata names). Per-adapter MCP approval follows the same allowlist
  pattern as `saio_memory` across Claude Code, Codex, and Antigravity.
- **`/help` context block.** The embedded SAIO Help Reference and live setup summary are
  sanitized, redacted, neutralized against delimiter spoofing with a random 128-bit per-session
  nonce (`-----BEGIN SAIO HELP REFERENCE <nonce>-----` /
  `-----END SAIO HELP REFERENCE <nonce>-----`), and labeled as reference data that grants no
  permissions.

## Delegated subagents

When **Allow agents to invoke subagents** is enabled in App Settings → Conversations, top-level
`ChatMode::Project` conversations attach the local stdio `saio_subagents` MCP server
(`saio --subagent-mcp <project_root> <thread_id> <token>`):

- **Zero sockets and symlink-safe IPC.** Requests and responses pass through atomic
  `create_new`/rename files under `.saio/sessions/<thread_id>/subagent_ipc/{req,res}/`,
  symlink-checked at every path segment and authenticated by a random 128-bit per-session token.
  When the parent client closes stdin, the MCP process exits cleanly.
- **No recursive spawning.** Subagents never receive `saio_subagents` or `saio_config`, bounding
  delegation depth to 1 and limiting concurrent active subagents per conversation to
  `max_concurrent_subagents` (default 4, 1–16).
- **Monotone permission narrowing.** A subagent's effective permissions are the intersection of
  its parent conversation's permissions, the requested `access` (`read_only` by default or
  `read_write`), any chosen `AgentProfile`'s permissions, and the project's `ToolPolicy`.
  Read-only and `Plan` conversations reject `read_write` subagents fail-closed
  (`subagent_write_denied`).
- **Concurrent writer isolation.** Multiple `read_only` subagents share the parent's `workdir` in
  parallel. At most one `read_write` subagent may share the parent's `workdir` at a time
  (`subagent_workspace_busy`); parallel writers must request `workspace: "worktree"`, giving each
  its own isolated Git worktree (`.saio/worktrees/<subagent_id>/<subagent_id>` on branch
  `saio/<parent_thread_id>/<subagent_id>`).
- **Approvals and budget rollup.** Operator approvals required by a subagent surface inline in
  the parent conversation with a subagent badge and route one-time replies to that subagent's
  session. Subagent token, cost, and runtime usage roll up into the parent thread's budget;
  exceeding a hard limit stops both the parent and its active subagents.
- **Untrusted result boundary.** Subagent outputs returned to the parent (blocking or via
  reactive wakeup) are sanitized, redacted, capped at 16,000 characters, and wrapped in
  nonce-delimited `-----BEGIN SUBAGENT RESULT <nonce>-----` / `-----END SUBAGENT RESULT <nonce>-----`
  markers that grant no permissions and override no rules.

## Attached files, skills, search and export

- **Attached workspace files (`@file`) are confined, bounded, redacted untrusted data.**
  `src/run/file_context.rs` lists readable files off the UI thread (skipping symlinks, `.git`,
  `.saio`, build and dependency folders, `ToolPolicy::denied_paths`, and paths outside the
  profile's `allowed_paths`). At turn admission, every attached path is validated again against
  the active `workdir` (the verified worktree for `Worktree` threads, or the project root for
  `Local` threads): profiles without `filesystem.read` are refused (`file_read_denied`), and
  absolute paths, traversal (`..`), `.git` and `.saio` (`protected_path`),
  `ToolPolicy::denied_paths` (`denied_path`), paths outside `allowed_paths`
  (`path_not_allowed`), directories and any symlink component (`unsafe_path`), missing files
  (`attachment_not_found`), binary or non-UTF-8 files (`attachment_binary`), and more files
  than App Settings → Conversations allows per message (default 8, 1 to 64,
  `too_many_attachments`, checked when the message is admitted and again when the files are
  read) fail closed before a turn starts or a session opens. Reads are
  capped at 64 KiB per file, sanitized and redacted to at most 12,000 characters per file and
  32,000 characters total, neutralized against delimiter spoofing with a 128-bit random per-turn
  nonce (`-----BEGIN ATTACHED FILES <nonce>-----` / `-----END ATTACHED FILES <nonce>-----`), and
  labeled as untrusted context data. Raw file contents are never stored in SQLite; only relative
  paths and truncation flags persist on `OperatorMessage`.
- **[Agent skills](../architecture.md#agent-skills) are bounded, redacted operator guidance
  (`src/skills.rs`).** SAIO turns off the native clients' skill and settings loaders (unless a
  profile loads the user's client configuration; Antigravity still reads the repository's rules
  and skills), and app-wide skills stored in `<config_dir>/saio.db` are resolved and injected by SAIO itself into
  both interactive session preambles (`ThreadSupervisor`) and workflow runs (snapshotted in
  `Run.skills` by `prepare_with_guidance`). Every skill name, description and body is sanitized
  (`sanitize_line` / `sanitize_multiline`), passed through `Redactor`, neutralized against
  delimiter spoofing with a random 128-bit per-invocation nonce
  (`-----BEGIN AGENT SKILLS <nonce>-----` / `-----END AGENT SKILLS <nonce>-----`), and capped at
  16 active skills per agent, 16,000 characters per skill, and 32,000 characters total. Skills
  are labeled as operator guidance and never expand permissions, tools, sandbox, or approval
  boundaries. Importing `SKILL.md` files from disk rejects symlinks, non-regular files, non-UTF-8
  content, and files larger than 128 KiB.
- **[Agent instructions](../architecture.md#agent-instructions) use the same bounded operator
  guidance protections as skills.** Names, descriptions and bodies are sanitized, redacted and
  protected against delimiter spoofing with a random per-invocation nonce in
  `BEGIN AGENT INSTRUCTIONS` / `END AGENT INSTRUCTIONS` markers. The independent instruction
  block allows up to 16 items, 16,000 characters per body and 32,000 characters total, with
  omitted items reported. Instructions do not expand permissions or approve actions. Their
  effective fingerprint refreshes conversation sessions before the next turn; immutable
  `Run.instructions` snapshots preserve retry and resume behavior.
- **Local search snippets and Markdown transcript export are bounded, sanitized and redacted.**
  `Store::search_project` scans bounded SQLite slices (`MAX_SEARCH_ITEM_SCAN = 500`,
  `MAX_SEARCH_RUN_SCAN = 200`, `MAX_SEARCH_QUERY_CHARS = 200`), skips corrupt JSON rows, and
  sanitizes and redacts every excerpt (`sanitize_line` and `Redactor`, capped at 120 characters)
  before returning plain text to the sidebar, command palette or Inbox. `src/run/export.rs`
  formats Markdown transcripts for clipboard copy through `Redactor` and control and bidi
  stripping, capped at 512 KiB, listing `@file` attachment relative paths only (never raw file
  contents or unredacted tool inputs). A run summary goes through the same redaction and
  stripping and holds only the run's facts and each step's status, verdict and failure code,
  never its reports or logs. Restoring an archived `Worktree` conversation
  (`Store::unarchive_thread` through `ThreadCommand::Unarchive`) preserves `worktree_branch`,
  `base_commit` and `worktree_checkpoint`, so the next turn validates the tree again and
  rebuilds it through `resume_worktree` under the same Git ownership checks.

## Run results in chat

When a conversation hosts a multi-agent run (a run card), the next chat turn gets a bounded,
redacted block of that run's results, so the chat agent can discuss them.
`src/run/run_context.rs` builds it from the run's stored reports, called by
`build_run_context` in `src/run/thread.rs`. The run engine, its reports and its storage are not
involved.

- **Scope.** Runs that finished since the conversation's last turn began, or every finished run
  when the native session is newly opened, newest first, at most 3 runs.
- **Contents.** For each run: the flow and status, the failure cause, the plan summary and up
  to 10 items, the worker summaries and up to 20 changed paths, the review verdict and up to 10
  findings, and any other report as one short line.
- **Bounds.** At most 3,000 characters per run and 6,000 for the whole body, not counting the
  preface. A run that does not fit is left out with a note.
- **Untrusted data.** Each field is sanitized and redacted like other stored agent text, then
  neutralized: the prompt's code is removed and any run of three or more hyphens shrinks, as in
  other prompts. The body sits between BEGIN RUN RESULTS and END RUN RESULTS lines carrying a
  code made for that turn, goes ahead of the operator's message, and the preface labels it as
  data that grants no permission and overrides no rule. A model may still follow words inside
  the block, which is bounded only by the conversation's permissions.
- **Runs in progress.** Each run still going adds one status line outside the block, made of
  the workflow name and node ids on one line.
- **Storage.** SQLite stores only the operator's clean message, never the block.

## Known gaps

- Claude Code runs a read-only shell command it recognizes, such as `echo`, without asking, in
  every mode. The settings file sets `ask: ["Bash"]` against it, which is not verified.
- Codex sessions load the operator's own Codex configuration (MCP servers,
  `~/.codex/AGENTS.md` and other settings), because `app-server` has no equivalent of
  `codex exec --ignore-user-config` and `-c` overrides do not remove them. SAIO sets the
  approval policy, reviewer and sandbox explicitly, but other settings can still change what
  the client does.
- Conversations run on builds and platforms whose protocol and controls were not checked by hand.
  A build that stops asking before it acts is not detected beyond the startup checks.
- Claude Code and Antigravity report usage when the turn ends, so a budget is checked after the
  turn rather than during it. Antigravity reports no cost.
- `agy` keeps its own copy of a conversation or run step, unredacted, in its configuration folder
  under `.saio/sessions/` or `.saio/runs/`. Deleting a conversation removes its folder.
