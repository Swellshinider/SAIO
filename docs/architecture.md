# Architecture

SAIO helps one developer coordinate AI workflows on local software projects. It is a
native desktop app written in Rust using GPUI and `gpui-component` (`gpui-kit`).
[ADR-0008](adr/0008-native-rust-desktop-app.md) records the native desktop direction,
[ADR-0016](adr/0016-gpui-desktop-ui.md) the GPUI UI toolkit,
[ADR-0007](adr/0007-local-solo-projects.md) the local direction and
[ADR-0014](adr/0014-multi-project-harness.md) the multi-project shell,
[ADR-0017](adr/0017-app-wide-providers.md) app-wide providers and
[ADR-0018](adr/0018-chat-first-guided-workflows.md) the chat-first shell and guided
conversations. The workflow runner
is wired into the Runs screen and runs on the native clients.

## Process model

`saio <path>` opens just that folder. `saio` restores the last list and selection.
One process can own several canonical project folders. A folder without `.saio/` starts
at setup. Each open project holds `.saio/lock` until its writers have stopped. A second
process can list that folder as locked and retry later.

There is no server and no network listener. The window, the data access and the
validation run in one process.

## Code layout

```text
src/main.rs       arguments (--version/--help/path), startup errors, Windows GUI console attach, GPUI application and window setup
src/app.rs        shell: title bar (with VS Code-style Update pill & hover card), chat-first workspace sidebar, command palette, App Settings, Release Notes, project-owned screens/runners, the app-level store, close guards
src/ui/           one module per screen (threads.rs, run_card.rs, changes.rs, inbox.rs, runs.rs, tasks.rs, settings.rs, app_settings.rs, release_notes.rs, ...), markdown.rs (safe Markdown renderer for agent text and release notes), command palette, plus shared widgets
src/update.rs     strictly allowlisted, SHA-256 verified GitHub Releases auto-update worker (`UpdateBackend` trait + fake for tests)
src/model.rs      domain types, serialized as the stored JSON
src/store.rs      SQLite access, validation and version history, for a project database and for the app database
src/flow.rs       workflow definition validation
src/run/          the runner: scheduler thread, thread supervisor, backend boundary, run start checks
src/run/session.rs interactive session trait, fail-closed policy/permission gate, stream redaction
src/run/session_wire.rs  one JSON line each way over a long-lived client process
src/run/session_claude.rs  Claude Code stream-json session adapter
src/run/session_codex.rs   Codex app-server session adapter
src/run/thread.rs  per-project ThreadSupervisor: turn admission, live approvals, budget, idle timeout, shutdown, archive/unarchive
src/run/export.rs  bounded, sanitized, redacted Markdown transcript export for conversations
src/run/file_context.rs  workspace file discovery, fail-closed @file validation, bounded redacted prompt blocks
src/run/guide.rs   guided conversations: which workflows qualify, the stage prompts, what follows a stage
src/run/run_context.rs  the bounded, redacted run results block for a chat turn
src/run/git.rs    the real Git and gh layer: worktrees, commits, merges, push, pull request
src/run/backend.rs the real backend: Claude Code and Codex clients, test commands, Git
src/run/agent.rs   what each client can enforce, its command line, prompt and event stream
src/run/report.rs  the versioned report formats and their schemas
src/run/dynamic.rs the dynamic nodes: what a fan-out and a decision read, and how many instances a node runs
src/run/logs.rs    reads the end of a run's redacted logs back, bounded and without following links
src/run/process.rs finding and starting programs: PATH search, timeout, stop, process tree
src/run/redact.rs  takes secret-looking values out of logs and reports
src/project.rs    .saio/ directory, lock, copy-from, recent projects, the app database path
src/defaults.rs   the default agents and workflows (including the guided one) a new project starts with
src/providers.rs  provider catalog and the client check
src/skills.rs     app-wide agent skills: deterministic local token estimator, hybrid activation resolution, bounded prompt injection, SKILL.md import/export, starter templates
src/i18n.rs       catalogs; the text lives in i18n/<language>/<area>.json
src/theme.rs      palette, styles and shared widgets
```

Screens read and write through `Store`. They hold unsaved edits in their own state and
translate every message through the catalogs. Errors are machine-readable codes that the
UI translates, so no stored or logged value carries user-facing prose.

## Projects and configuration

Each project has its own identity and folder, with settings for agents, workflow
definitions, budget and tool policy. Workflow definitions refer to agents in the same
project. Providers are not project settings: they are [app-wide](#providers).

When creating a project the operator may choose another project as a source and pick
which settings to copy. A workflow definition depends on its agents, so copying
definitions also requires copying agents. Settings are copied by value and keep their
IDs, which stay valid because the new project starts empty. Versions start over. The new
project has its own ID and folder. Tasks, credentials and credential references are never
copied, and there is no Providers section to copy. The source is read in one consistent snapshot, so a
workflow never arrives without its agents. Creation is all or nothing: a refused request
writes nothing, and a failure removes only what that attempt created.

## Storage

`.saio/saio.db` is a SQLite database in WAL mode, so another SAIO can read it while the
project is open. One table holds every record as a JSON document, in insertion order.
`PRAGMA user_version` is the schema version, and a database from a newer SAIO is refused.
Agent profiles and workflow definitions keep a version history that grows only when a
save changes something. `.saio/.gitignore` contains `*`, so project data stays out of the
repository. A link where SAIO keeps its files (`.saio/`, the database, the lock) is
refused, because a cloned repository is untrusted and could use it to redirect writes.

Per-user state lives outside any project, in the platform config directory (or
`SAIO_CONFIG_DIR`): the recent projects, which feed copy-from, the chosen language, theme
preference (`system`, `light` or `dark`), update preferences (`check_updates_on_startup`,
`show_release_notes_after_update`, `last_seen_version`), the sidebar layout (folded or open, its width, and
whether **Recents** is collapsed) and
the Runs inspector layout (collapsed or open, and its width), plus the window's open projects and
selection, cached release notes (`release-notes.json`), and staged verified updates (`updates/`). Losing it never blocks the app.

The same directory holds the app database, `<config_dir>/saio.db`, opened with the same
`Store` type and the same WAL mode and schema version rules as a project database. It holds
the provider configuration (enabled flag, client check result and version) and app-wide agent
skills (`kind = "skill"`) plus their soft token budget preferences (`skill_budget`,
[ADR-0023](adr/0023-global-agent-skills.md)). The
config directory is `SAIO_CONFIG_DIR`, else `%APPDATA%\SAIO` on Windows,
`~/Library/Application Support/SAIO` on macOS and `$XDG_CONFIG_HOME/saio` elsewhere. The
recovery profiles are per user as well, and their overlap guard (a project may not hold the
profile home or sit inside it) is enforced only at run time. Provider records an older project
database still holds are ignored, and a new project database gets none, so the operator enables
a provider again once. If the app database cannot be opened, SAIO shows the error and the
providers stay unavailable. Provider credentials are in neither database
([ADR-0017](adr/0017-app-wide-providers.md)). The app opens it with `Store::open_app` at
`project::app_db_path()`, and passes that path to each project's runner and thread supervisor.

## Workflow definitions and the engine

A workflow definition is a graph of nodes with agent profiles, spawn limits, failure
handling, approval gates and bounded rework edges. `src/flow.rs` validates it: no cycles,
a final step, bounded rework, stage concurrency within limits, read-only roles that cannot
write, workers preceded by a planner and an approval, and valid spawn settings. A
definition with errors cannot be saved.

The workflow engine that runs definitions is specified in the
[workflow runner](agents/runner.md), with the decisions in
[ADR-0009](adr/0009-workflow-runner.md). It runs on its own thread in this process, with
its own database connection, and talks to the screens through channels: `Command`s in,
`Notice`s out. A screen reads runs, events and approvals from the `Store`. A run snapshots
the configuration it used, and its transitions, decisions and approvals are stored as
`run`, `run_event` and `approval` records. The engine keeps retries and rework bounded,
blocks on a deterministic test failure, and marks a run cut short as `interrupted` when
the project opens. `src/run/mod.rs` holds `prepare`, which checks that a workflow can
run and creates the run, and the `Backend` trait for everything outside the process:
agents, test commands, the clock and, through `Backend::vcs`, the `Vcs` trait for Git and
`gh`. `src/run/engine.rs` is the scheduler. The engine is tested with a fake backend and a
fake `Vcs`, and `src/run/git.rs`, the real `Vcs`, is tested against temporary repositories
and a local bare repository as the remote.

Git never runs inside the engine's transaction. A job is a worker thread that makes the
agent's worktree, runs the agent and commits (or discards) its changes, and an Integration
or SourceControl node is a job too. It reports back through the same `Finished` message as
an agent, and the engine records what it found (a drift event, what the remote already has)
in a transaction of its own. Pushing and opening a pull request are separate jobs the engine
starts only after the operator approved that one action. Cleanup runs on a thread
and retains worktrees needed for recovery. Every branch stays. A job works only on
a worktree SAIO made, and checks before it commits that the worktree is still the one it
made. `prepare` is the one place Git is asked outside a job:
it starts `git` on its caller's thread, before its transaction, and waits up to a minute
for each answer, so the app never calls it on the UI thread: `Runner::start` runs it on a
worker thread with its own `Store` connection, and a refusal comes back as a notice. It also
refuses a workflow whose permissions the agent's client cannot enforce.

The shell (`src/app.rs`) builds one `Runner` per open project from a backend factory
(`RealBackend::new(root)` in `main`, a fake in the tests), opens/creates projects and probes
recent project folders off the UI thread (with a dedicated Windows STA `IFileOpenDialog`
worker that delivers the chosen folder before COM/Shell teardown), wakes GPUI's foreground
loop through a thread-safe `WakeSignal` whenever a runner emits a notice or background
project work finishes (including while the window is hidden or minimized), and shuts each
runner down when it drops it, which interrupts an active run.
Closing a project or window with a run active or preparing asks first. Runners shut down
on background threads and finish reconciliation before releasing each project's lock.
The engine sweeps abandoned worktrees and owned transcripts when a project opens.
It preserves and revalidates worktrees needed by pending questions and recoverable native
sessions. Native transcript checks and cleanup belong to the backend. The scheduler
records recovery and usage per instance in the run document and treats a resume as an
operator decision. [Session recovery](agents/runner.md#recovery) describes the lifecycle.
`src/ui/runs.rs` reads runs, events,
approvals and the log tail from the `Store` and `run::logs` when a notice says something
changed, when the tab is entered and about once a second while a run is live, and sends the
runner `Command`s. It reads only the newest runs and finds the active one with an SQL filter, and
a record it cannot decode is skipped and counted.

`RealBackend` (`src/run/backend.rs`) is the `Backend` the app uses: an agent job runs
the Claude Code or Codex client found on the PATH (`src/run/agent.rs` decides what the
client can enforce and builds its command line), in the agent's worktree, with the prompt
on standard input and an environment allowlist. Its output is read line by line on a
thread, redacted, logged to `.saio/runs/<run>/` and read for cost, tokens and the report
(`src/run/report.rs`), which is validated before the engine stores it on the node and the
next prompt uses it. A failed agent job still carries what it spent (`AgentFailure`), which the
engine adds to the run's totals on every path, and what a reviewer asked for at a rework is
kept on the run (`rework_notes`) for the prompts of the nodes that run again. Claude Code's
start-up event is checked against the plan, and a client that does not look as asked is
stopped. Test commands run the same way without a shell. `src/run/process.rs`
is the one place programs are found and started, shared with the Git layer. It is tested
with a fake client, a small program compiled by the test run, never a provider.

## Providers

The catalog lists Claude Code and Codex as native clients and Anthropic and OpenAI as API
providers. The operator enables the ones they use once, in App Settings, for every project, and the
choice is stored in the app database. A run or a thread reads it from there. Testing a native
client runs
`<client> --version` from a neutral folder, so files in the project are never run, and
stops it, with what it started, at a timeout. It proves the client is installed and nothing about
sign-in or quota. API providers are never contacted, so they stay "not checked".

## Agent execution

Dynamic nodes and spawn policies run on the same engine (`src/run/dynamic.rs`): a fan-out
records the items of a plan on its own state, a decision records its choice, and the agent
nodes after them start more or fewer instances, or none, while the run's node set stays fixed.
Plan items and decisions are untrusted text, bounded and delimited in prompts. Agent execution
works as described above: the project-enabled native clients through adapters, with tools and
environment constrained by the runtime. Planner, Explorer and Reviewer profiles are read-only by default. Every agent
instance gets its own Git worktree from a recorded base commit, and integration merges the
workers into a run branch, failing on a conflict and recording drift, before a run ends on a
local branch. Pushing and opening a pull request each require their own approval.
Machine-read outputs use versioned schemas validated before they drive workflow state. See
the [security model](security.md) and the [development guide](development.md).

## Interactive threads harness

Each open project runs a `ThreadSupervisor` (`src/run/thread.rs`) alongside its workflow
`Runner`. It opens a worker-side `Store` connection and manages interactive sessions behind
`Backend::open_session` (`src/run/session.rs`). The worker serializes turn admission, enforces
at most one active `Local` turn per project, evaluates profile/policy/mode gates (`ReadOnly`,
`Ask`, `Auto`) before any approval prompt is shown, binds one-time approvals to the live
`(session_epoch, turn, request_id)`, tracks per-thread budget and active runtime with
`ExtendBudget`, closes idle sessions after 10 minutes, and reconciles active turns and pending
approvals on shutdown before releasing `.saio/lock`.

`Thread` and ordered `ThreadItem` documents live in the existing SQLite `docs(kind, id, data)`
table (`thread` and `thread_item`), keeping full schema compatibility. Each `Thread` also holds a
bounded FIFO list of persisted `queued_messages` (up to `MAX_QUEUED_MESSAGES = 10`), sanitized and
redacted before storage. When a turn finishes cleanly as `Idle` with no active Git job,
`ThreadSupervisor` atomically pops the front queued message inside the same SQLite transaction that
writes the new `OperatorMessage` and marks the thread `Running`; any pre-check failure leaves the
queued item intact at the front. Stop, turn failures, budget exhaustion, session closes and
`Store::interrupt_threads` pause the queue without losing messages or auto-dispatching on reopen,
while archiving clears any remaining queue. When a project opens
under its exclusive lock, `Store::interrupt_threads` marks active turns `interrupted`, closes
open streaming items and withdraws pending approvals. `RealBackend::open_session` starts the
Claude Code or Codex adapter for client builds verified per
[ADR-0015](adr/0015-interactive-sessions.md#verified-client-protocols). Both adapters speak one
JSON value per line over `session_wire.rs`, and they turn the client's permission requests into
`ApprovalRequested` events for the supervisor's gate. Claude Code starts with identical tool and
settings files for `Ask` and `Auto`, so `ClaudeSession` reuses its live process across `Ask` ↔
`Auto` switches while `ThreadSupervisor` enforces the new mode on every `can_use_tool` request;
switches involving `ReadOnly` (and all Codex mode switches) start a fresh session process.
The first turn of every new interactive session process includes a bounded, sanitized and
redacted `Session context` preamble with the profile identity, role, preset and custom
instructions, active permission mode and effective capabilities (including any assigned custom
commands allowed by the effect gate in `Ask`/`Auto`). It warns against disabled
writing and shell execution and explains that chat cannot override permissions. Live session
reuse sends only the clean operator message, including across Claude Code `Ask` ↔ `Auto` switches.
Whenever a new session process opens on an existing thread (after an idle timeout, restart,
profile/policy/model change, or mode restart), the supervisor carries a bounded, redacted,
nonce-delimited excerpt of recent prior messages into the turn prompt while persisting only the
operator's clean message in SQLite, without the preamble or history wrapper. Supervisor and UI
tests use scripted sessions in `src/run/fake.rs`. The adapters are tested with inline protocol
lines, and through `RealBackend` with the fake client process in `src/run/backend_tests.rs`.

A `Worktree` thread gets its Git worktree from the supervisor, through the same `Vcs` as the
workflow runner: `worktree` on the first message, then `resume_worktree` with the saved checkpoint
on every later one (which verifies the tree and rebuilds it from its branch if the folder is
gone), and never `worktree` again, because that replaces a tree holding the agent's work. The
branch, base commit, `base_branch` (the project's checked-out branch when the tree is first made)
and checkpoint are saved on the `Thread` before a session can use them. `base_branch` defaults
to `None` for older threads and is absent for a detached HEAD; it is validated with
`is_safe_branch` before use. The session and the effect gate use the worktree as their working
directory, and a failed start removes the tree and its branch again. Backends that cannot open
sessions (`sessions_supported`)
are asked first, so nothing is made on disk for them. Archiving commits the tree to its branch,
removes the folder and keeps the branch; restoring an archived thread (`ThreadCommand::Unarchive`
→ `Store::unarchive_thread`) clears `archived` and returns the status to `Idle` (or
`BudgetExceeded`), and the next message rebuilds the worktree safely through `resume_worktree`
using the preserved branch and checkpoint. Local search across threads, message contents, tasks
and recent runs lives in `Store::search_project` (bounded, lenient over corrupt JSON, with
redacted plain-text snippets) and is cached by `(query, revision)` in the sidebar, Command
Palette and Inbox so rendering never queries SQLite per frame ([ADR-0020](adr/0020-sidebar-recents-and-local-search.md)). The supervisor runs Git on its own thread, so a slow
checkout delays the project's other threads. The Inspector reads changes through `Vcs` against
the recorded base commit, or `HEAD` for a read-only Local view. An idle, unarchived Worktree
thread can commit, discard with confirmation, or merge into its recorded base branch in the
project checkout, subject to the [Git safety checks](security.md#git-and-gh).
Push and PR requests persist as `ThreadItemKind::GitJob` items, with separate one-time approvals
bound to the thread, branch and head. Approved jobs run on their own worker threads, off the
supervisor and UI threads. Launching a workflow from a thread composer, the Workflow launcher or
a task drawer runs `Runner::start_for_thread`, which atomically validates, creates a task when
needed, starts the run and attaches a `ThreadItemKind::RunCard` to the thread. `src/ui/run_card.rs`
renders that card live from the same `Store` and `Runner` used by `src/ui/runs.rs`, keeping status,
approvals and agent questions synced across both views.

### Guided conversations and run results

A conversation can follow a workflow whose nodes are only Agent and HumanApproval nodes in one
linear chain, with an Agent as the first node and no rework edge (`guide::guided_stages` and
`guide::check_guided_input` for live editor eligibility diagnostics). The
conversation stores the guide as `Thread.guide`: a snapshot of the stages, the current index and
a `GuideStatus` (Running, Waiting, Paused, Done or Cancelled), with a `ThreadItemKind::GuideStage`
card in the transcript for the current stage. The `ThreadSupervisor` worker runs it, not the
runner engine. The same chat session runs each stage as a turn, so the supervisor sends a stage
as an ordinary operator turn under the conversation's own profile, permission mode, budget and
location (Worktree or Local). The stage text is the node's editable `brief` (configured per Agent
or HumanApproval step in the Workflows editor), or the node profile's role and instructions when
the brief is empty, and only as text, after the operator's optional message
and under a "Stage i/n: Title" header. Only the operator's message is stored. Guided mode makes
no Task, Run, worktree or branch per stage. Stage and gate state is shown inline as stage cards
(including any optional gate brief) and summarized in the conversation Inspector.
After a clean turn the supervisor sends the next stage, a gate waits for Approve (a failed send
leaves it waiting), and Stop, a failure, a budget limit or reopening the project pauses a running
guide until the operator continues or cancels. Cancel is refused while a turn is active. When
queued messages exist after a stage, the guide advances and pauses so the queue runs, or ends as
Done if that was the last stage. A new guide can start once the last one is Done or Cancelled.
`flow_not_guided`, `guide_active` and `guide_state` are the refusals
([ADR-0018](adr/0018-chat-first-guided-workflows.md)).

The seeded "Guided: plan, approve, build, review" workflow (`src/defaults.rs`) has the nodes
`plan`, `approve_plan`, `build` and `review`, in that order.

When a conversation hosts a multi-agent run (a `RunCard`), the next turn's prompt gets a bounded,
redacted block of results read from the run in the `Store` (`src/run/run_context.rs`, called by
`build_run_context` in `src/run/thread.rs`), built like the session context: finished runs that
ended since the last turn began, or every finished run when the native session is newly opened,
newest first, up to 3 runs, 3,000 characters per run and 6,000 in all (the body, not the
preface). Each run still going adds one status line. The block is delimited by a code made for
that turn, goes ahead of the rest of the prompt and is never stored in the conversation. The run
engine does not change.

Operators can also attach up to 8 workspace text files per turn (`@file` inline autocomplete or
the **Attach** button in the composer). `ThreadSupervisor` lists candidate files off the UI thread
(`ThreadCommand::ListFiles` → `ThreadNotice::Files`) and resolves attached files at turn dispatch
through `src/run/file_context.rs` against the active `workdir`, enforcing `filesystem.read`,
`denied_paths`, `allowed_paths`, symlink/binary rejection, and size bounds (64 KiB read, 12,000
chars per file, 32,000 chars total) inside a random per-turn nonce block. Only lightweight
`FileAttachment` metadata (`path`, `truncated`) persists on `OperatorMessage` (and `attachments`
paths on `QueuedMessage`), never raw file contents.
