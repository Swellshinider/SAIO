# Architecture

SAIO helps one developer coordinate AI workflows on local software projects. It is a
native desktop app written in Rust using GPUI and `gpui-component` (`gpui-kit`). The
workflow runner is wired into conversations and the Automations screen and runs on the native
clients.

## Stack and UI

- **One crate.** SAIO is a single Rust crate, `saio`, at the repository root, and Cargo is
  the command interface. SQLite is bundled through `rusqlite`. The runner, the thread
  supervisors and the other workers use standard library threads and channels, not an async
  runtime.
- **Native GPU UI, zero WebView.** The UI is GPUI with GPUI Component through Longbridge's
  `gpui-kit` crate (Apache-2.0, default features, no WebView), rendered on DirectX on
  Windows and Vulkan on Linux. There is no browser, WebView, web target or
  local server, and the app embeds no browsing.
- **Design system.** `src/theme.rs` holds the palette and styles: a custom integrated
  `TitleBar`, Lucide SVG icons (`gpui_kit::assets`), and the SAIO Dark and SAIO Light themes
  with one cobalt accent. The theme preference (`System`, `Light` or `Dark`) and the zoom are
  stored per user; lengths are rem-based, so the whole interface follows the zoom. Shared form
  widgets live in `src/ui/widgets.rs`.
- **Thin screens.** The domain, store, workflow validation and runner code (`src/model.rs`,
  `src/store.rs`, `src/flow.rs`, `src/run/`) does not depend on the UI toolkit. Screens stay
  thin over `Store` and `Runner`, so that seam holds.
- **Background work off the UI thread.** `Runner::start`, project opening and closing, folder
  picking and update checks run on worker threads. A `WakeSignal` wakes GPUI's foreground loop
  when a worker has something to report, with no polling while the app is idle other than a
  once-a-second redraw while a task automation counts down to its next check (see
  [Workflow definitions and the engine](#workflow-definitions-and-the-engine)). **Add project**
  uses the native OS folder dialog.
- **Headless tests.** Screens are tested with `#[gpui_kit::test]` and `TestAppContext`, in
  every language and both themes, on fake backends.
- **Text.** User-facing text comes from embedded JSON catalogs, one file per area and
  language (`i18n/<language>/<area>.json`), and the tests require identical keys and
  placeholders. Errors are machine-readable codes translated as `error.<code>`.
- **No separate contract layer.** The Rust types in `src/model.rs` and the JSON documents
  they store are the contract. There is no second consumer.

## Process model

SAIO serves one local operator. Team accounts, organization tenancy, role grants and a
shared server are out of scope.

`saio <path>` opens just that folder. `saio` restores the last list and selection from the
per-user registry, and an empty list offers **Add project**. One process can own several
canonical project folders. Each open project has its own workspace, `Store`, workflow
`Runner`, `ThreadSupervisor` and `AutomationHandle`, and keeps running while the operator looks at
another project. A folder without `.saio/` starts at setup, which offers copy-from.

Each open project holds `.saio/lock`, exclusive across processes, until its writers have
stopped. A second process lists that folder as locked, without opening its store or starting
its workers, and can retry later or remove the entry. A lock that reads as held is tried again for up to 200 ms first, because a process
another thread starts keeps a just-dropped lock until it runs its program.

The window's project list and the recent projects serve different purposes: the first is
what the window restores, the second feeds copy-from at setup. A registry with an empty
window list still offers its recent projects at setup. Closing a project removes it from the
window's list and keeps its data and its recent entry.

The window, the data access and the validation run in one process, with no server
([local access](security.md#local-access)).

## Shell and navigation

The shell is chat first: a sidebar of projects and their conversations (a `Thread` in the
code). The [desktop app specification](agents/desktop-app.md) describes the sidebar, the
screens and how to open them.

Search is local. `Store::search_project` searches conversations (titles, profiles, branches,
and a bounded scan of `thread_item` text), tasks (title, description, acceptance criteria and
labels) and recent runs, skips documents it cannot decode, and returns redacted plain-text
snippets ([bounds](security/sessions.md#attached-files-skills-search-and-export)). The sidebar, the command palette and
Inbox cache results by `(query, revision)`, so rendering never queries SQLite per frame.
Search, history and transcript export make no network call.

## Code layout

```text
src/main.rs       arguments (--version/--help/path, and the hidden --memory-mcp <project>, --config-mcp <config_dir> <project_root>, and --subagent-mcp <project_root> <thread_id> <token>), startup errors, Windows GUI console attach, GPUI application and window setup
src/app.rs        shell (children in src/app/): title bar (with VS Code-style Update pill & hover card), chat-first workspace sidebar, command palette, App Settings, Release Notes, project-owned screens/runners, the app-level store, close guards, window placement saved as it changes (placement.rs)
src/ui/           one module per screen, large screens with children in a folder of the same name (threads.rs, run_card.rs, changes.rs, inbox.rs, automations.rs, runs.rs, tasks.rs, agents_hub.rs, agents.rs, roles.rs, skills.rs, instructions.rs, workflows.rs, settings.rs, app_settings.rs, providers.rs, release_notes.rs, plan_revision.rs, ...), markdown.rs (safe Markdown renderer for agent text and release notes), command palette, the confirmation modal (confirm.rs), plus shared widgets
src/update.rs     strictly allowlisted, SHA-256 verified GitHub Releases auto-update worker (`UpdateBackend` trait + fake for tests)
src/error.rs      machine-readable error codes the UI translates as error.<code>
src/model.rs      domain types, serialized as the stored JSON
src/store.rs      SQLite access, validation and version history, for a project database and for the app database
src/flow.rs       workflow definition validation
src/run/          the runner: scheduler thread, thread supervisor, automation worker, backend boundary, run start checks
src/run/mod.rs    the Runner handle, the Backend trait and run start checks
src/run/prepare.rs  conditional Git checks, version pinning, taskless starts and queue admission
src/run/workspace.rs  isolated `.saio/workspaces/` snapshots, SHA-256 manifests, file output policies and conflict preservation
src/run/expr.rs   safe typed expression and `{{step.field}}` template evaluator with sink taint tracking
src/run/nodes/    native node executors: `file` (JSON, CSV/TSV, TXT, MD), `transform`, `csv`, external `actions` (`Command`, `HttpRequest`, `GitHub`, `DiscordWebhook`) and the `job` that hands one to the backend
src/run/triggers.rs  unified local trigger evaluator (`Schedule`, `FileWatch` with debounce and `SelfWriteLedger`, `TaskEvent`, `GitEvent`, `FlowCompleted`)
src/secrets.rs    per-project OS-encrypted secret store (DPAPI on Windows, `security` on macOS, `secret-tool` on Linux)
src/run/automation.rs  per-project local Task Picker and Automation worker (`AutomationHandle`, `AutomationWorker`)
src/run/engine.rs the scheduler: multi-run coordinator per project, persistent FIFO queue, effect ledger and the command denylist
src/run/engine/conflicts.rs  a join stopped on a merge conflict: the resolver agent, review and commit
src/run/session.rs interactive session trait, fail-closed policy/permission gate, stream redaction
src/run/session_wire.rs  one JSON line each way over a long-lived client process
src/run/session_claude.rs  Claude Code stream-json session adapter
src/run/session_codex.rs   Codex app-server session adapter
src/run/session_antigravity.rs  Antigravity ACP session adapter
src/run/thread.rs  per-project ThreadSupervisor: turn admission, live approvals, budget, idle timeout, shutdown, archive/unarchive/delete
src/run/export.rs  bounded, sanitized, redacted Markdown export of a conversation transcript and of a run summary
src/run/file_context.rs  workspace file discovery, fail-closed @file validation, bounded redacted prompt blocks
src/run/revision.rs which approval gates take a revision request and which steps it can send back
src/run/run_context.rs  the bounded, redacted run results block for a chat turn
src/run/git.rs    the real Git and gh layer: worktrees, commits, merges, push, pull request
src/run/backend.rs the real backend: Claude Code, Codex and Antigravity clients, test commands, Git
src/run/agent.rs   what each client can enforce, its command line, prompt and event stream
src/run/agent/antigravity.rs  Antigravity's configuration folder, hook and repository check
src/run/report.rs  the versioned report formats and their schemas (`PlanReport.v1`, `WorkerReport.v1`, `ReviewReport.v1`, `DecisionReport.v1`, `TaskPickReport.v1`, `TestReport.v1`)
src/run/dynamic.rs the dynamic nodes: Split plan, Condition (IF) routing (`src/run/dynamic/condition.rs`), loops (`src/run/dynamic/loops.rs`), orchestrator decisions and spawn policies
src/run/logs.rs    reads the end of a run's redacted logs back, bounded and without following links
src/run/process.rs finding and starting programs: PATH search, timeout, stop, process tree
src/run/redact.rs  takes secret-looking values out of logs and reports
src/run/transcript.rs a step's chat, read back from its redacted event log
src/run/fake.rs   scripted backend for tests outside the engine (screens and app)
src/project.rs    .saio/ directory, lock, copy-from, recent projects, the app database path
src/memory.rs     project memory: the entries in .saio/memory/, their bounds, and how each client is told to start the tool server
src/memory/mcp.rs the `saio --memory-mcp <project>` stdio server that gives agents the memory tools
src/subagents/    the `saio --subagent-mcp <project_root> <thread_id> <token>` stdio MCP server (`mod.rs`, `ipc.rs`, `mcp.rs`, `tests.rs`) and atomic file IPC for cross-provider subagent delegation
src/config_mcp/   the `saio --config-mcp <config_dir> <project_root>` stdio MCP server (`mcp.rs`, `schema.rs`, `tools_app.rs`, `tools_project.rs`, `tools_workflows.rs`, `tests.rs`) for `/config` conversations
src/saio_help.rs  embedded SAIO Help Reference, topic lookup, and live setup summary for `/help` conversations and `saio_help_reference` (anti-drift tests in `src/saio_help/tests.rs`)
src/defaults.rs   first-install starter roles, agents and workflow seeded into the app database, plus custom tool examples
src/providers.rs  provider catalog and the client check
src/providers/local.rs  local model servers: the loopback address check, the model list and the client environment
src/skills.rs     app-wide agent skills: deterministic local token estimator, hybrid activation resolution, bounded prompt injection, SKILL.md import/export, starter templates
src/instructions.rs app-wide instruction resolution, immutable snapshots and bounded prompt formatting, reusing skill activation and token estimation
src/i18n.rs       catalogs; the text lives in i18n/<language>/<area>.json
src/theme.rs      palette, styles, icons and layout helpers (form widgets are in src/ui/widgets.rs)
```

Screens read and write through `Store`. They hold unsaved edits in their own state and
translate every message through the catalogs. Errors are machine-readable codes that the
UI translates, so no stored or logged value carries user-facing prose.

## Projects and configuration

Each project has its own identity, folder, tasks, conversations, runs, memory, budget and tool
policy (including project-local custom tools). Providers, roles, agent profiles, workflow
definitions, skills and instructions are app-wide in `<config_dir>/saio.db` and shared across
every project.

When creating a project the operator may copy project settings (budget and tool policy) from
another one ([setup](agents/desktop-app.md#setup)). Settings are copied by value. Tasks,
credentials and credential references are never copied. The source is read in one consistent
snapshot. Creation is all or nothing: a refused request writes nothing, and a failure removes
only what that attempt created.

## Storage

`.saio/saio.db` is a SQLite database in WAL mode, so another SAIO can read it while the
project is open. One table holds every record as a JSON document, in insertion order.
`PRAGMA user_version` is the schema version, and a database from a newer SAIO is refused.
JSON documents keep copy-from and schema changes simple: an optional field carries
`#[serde(default)]`, so a document without it loads with the default and needs no migration,
and a field moves into a column only when a query needs it.
Agent profiles and workflow definitions keep a version history that grows only when a
save changes something. `.saio/.gitignore` contains `*`, so project data stays out of the
repository. A link where SAIO keeps its files (`.saio/`, the database, the lock, `runs/`,
`worktrees/`, `memory/`, `sessions/`) is refused, because a cloned repository is untrusted
and could use it to redirect writes. A conversation's folder under `sessions/` is checked
again, along with its id, each time SAIO opens or deletes it.

## Project memory

Project memory is one Markdown file per entry, `.saio/memory/<id>.md`, with an id of 1 to 64
characters from `a-z`, `0-9` and `-` (a timestamp and a random suffix). An entry holds at most
2000 characters and a project at most 200 entries. Text is trimmed, stripped of control
characters and redacted before it is written, and a file is written to a temporary file and renamed.
A project memory lock serializes writes, updates and deletions across agents and the app.
`.saio`, `.saio/memory` and every entry that is a link are refused (`unsafe_path`).

Agents reach it through the tools `memory_list`, `memory_read`, `memory_write`,
`memory_update` and `memory_delete` of a stdio MCP server named `saio_memory`. The server is
the SAIO executable started as `saio --memory-mcp <project folder>`: it has no window, takes no
project lock, reads no user registry and exits when its input closes. The folder is the
project's own, not an agent's worktree, so every agent of the project shares the entries.
Entries are never put into a prompt. When the tool is on, the prompt of a run step and the
first message of a conversation session carry a short note that it exists. The note and the
tools are on when **Give agents a project memory** is on in
[App Settings](agents/desktop-app.md#app-settings) (the default), in every permission mode.
Changing the setting applies to the next run step and reopens a conversation's session.
**Settings → Memory** lists the entries and removes them.

## SAIO Config and Help

`/config` and `/help` conversations run in read-only assistant modes (`ChatMode::Config` and
`ChatMode::Help`) over the same interactive session harness ([Conversations](agents/conversations.md#saio-config-and-help-modes),
[security rules](security/sessions.md#saio-config-and-help-modes)):

- **`/config` stdio MCP server (`src/config_mcp/`).** Started by the native client as
  `saio --config-mcp <config_dir> <project_root>` with no window and no project lock, it opens
  `<config_dir>/saio.db` and `<project_root>/.saio/saio.db` through `Store` after symlink checks
  and serves structured tools for app-wide configuration, workflows, project settings, and safe
  App Settings preferences in `recent.json`. When a `/config` turn updates configuration,
  `ThreadSupervisor` emits `ThreadNotice::SaioConfigChanged`, which triggers
  `SaioApp::reload_external_config` and `Registry::reload_preferences` so the live UI reflects
  the changes automatically.
- **`/help` embedded reference (`src/saio_help.rs`).** Holds the built-in SAIO Help Reference,
  topic lookup (also served by `saio_help_reference`), and a compact redacted summary of the
  active setup injected into `/help` sessions. Automated anti-drift tests in
  `src/saio_help/tests.rs` and `src/config_mcp/tests.rs` check coverage of SAIO's core enums and
  tools.

Per-user state lives outside any project, in the platform config directory (or
`SAIO_CONFIG_DIR`). Losing it never blocks the app. It holds:

- the recent projects, which feed copy-from, and the window's open projects and selection;
- the chosen language, theme preference (`system`, `light` or `dark`) and zoom;
- the update preferences (`check_updates_on_startup`, `show_release_notes_after_update`,
  `last_seen_version`), cached release notes (`release-notes.json`) and staged verified updates
  (`updates/`);
- the sidebar layout (folded or open, its width, and whether **Recents** is collapsed) and the
  conversation Inspector layout (collapsed or open, and its width).

The config directory is `SAIO_CONFIG_DIR`, else `%APPDATA%\SAIO` on Windows and
`$XDG_CONFIG_HOME/saio` on Linux.

The same directory holds the app database, `<config_dir>/saio.db`, opened with the same
`Store` type and the same WAL mode and schema version rules as a project database. It holds
the provider configuration (enabled flag, client check result and version), user-defined roles
(`kind = "role"`), global agent profiles (`kind = "agent"`), global workflow definitions
(`kind = "flow"`), app-wide agent skills (`kind = "skill"`), reusable instructions
(`kind = "instruction"`) and soft skill token budget preferences (`kind = "settings"`,
`id = "skill_budget"`, see [Agent skills](#agent-skills)). On first install, `Store::open_app`
seeds starter roles, three starter agent profiles (Planner, Builder, Reviewer) and a starter
workflow ("Plan, build, review") once, recorded under `kind = "settings"`,
`id = "global_defaults_seeded"`; editing or deleting those starter records never recreates them.
Provider, agent and workflow records in a project database are ignored, and a new project
database gets none. Provider credentials are in neither database. The app opens it with
`Store::open_app` at `project::app_db_path()`, and passes that path to each project's runner and
thread supervisor. If it cannot be opened, SAIO shows the error and global configuration stays
unavailable.

## Workflow definitions and the engine

A workflow definition is a graph of nodes with agent profiles, spawn limits, conditional branches
(`Condition`), failure handling, approval gates and bounded rework loops. `src/flow.rs` validates
it: no cycles, a final step, bounded rework (both flow-level rework edges and ancestor-targeting
condition branches), valid condition branches and profiles, stage concurrency within the flow's
limit, known agent profiles and valid spawn settings. A definition with errors cannot be saved. A disconnected graph, a disabled profile and a
`per_item_without_fanout` node (`SpawnPolicy::PerPlanItem` without an upstream `DynamicFanout`,
which `dynamic::check` refuses at run start) are warnings, which do not block saving. Agents with
the `worker` role run without requiring a planner or approval gate before them and receive the
task, any upstream outputs, and their step instructions.

The workflow editor (`src/ui/workflows.rs`, with step communication derivation in
`src/ui/workflows/handoff.rs` and the condition editor in `src/ui/workflows/condition_inspector.rs`)
caches what it derives so panning, zooming and dragging stay cheap. It validates the definition
again only after an edit or a change of the global agents. The canvas (`src/ui/workflows/canvas.rs`,
with shape geometry and color palettes in `shapes.rs`, interactive overlays in `nodes.rs`, GPU
painting in `paint.rs`, and the searchable step catalog popover in `picker.rs`; the selected group
and its gestures are in `selection.rs`, copy and paste in `clipboard.rs`; the side panel's tabs
and the tab each issue belongs to are in `inspector_tabs.rs`) rebuilds its
scene geometry only after an edit, a card move, a change of the global agents or a change of
language, and the dot grid paints at most 1,200 dots (`DOT_BUDGET` in `paint.rs`) by widening the
dot spacing when the view is zoomed out.

The workflow engine that runs definitions is specified in the
[workflow runner](agents/runner.md). It runs on its own thread in this process, with
its own database connection (a separate `saio run` process would put two processes on one
project), and talks to the screens through channels: `Command`s in,
`Notice`s out. A screen reads runs, events and approvals from the `Store`. A run snapshots
the configuration it used, and its transitions, decisions and approvals are stored as
`run`, `run_event` and `approval` records. The engine keeps retries and rework bounded,
blocks on a deterministic test failure, and marks a run cut short as `interrupted` when
the project opens.

`src/run/mod.rs` holds `prepare`, which checks that a workflow can
run and creates the run, and the `Backend` trait for everything outside the process:
agents, test commands, the clock and, through `Backend::vcs`, the `Vcs` trait for Git and
`gh`. `src/run/engine.rs` is the scheduler. The engine is tested with a fake backend and a
fake `Vcs`, and `src/run/git.rs`, the real `Vcs`, is tested against temporary repositories
and a local bare repository as the remote.

Git never runs inside the engine's transaction. A job is a worker thread that makes the
agent's worktree, runs the agent and commits (or discards) its changes, and an Integration
or SourceControl node is a job too. It reports back through the same `Finished` message as
an agent, and the engine records what it found (a drift event, what the remote already has)
in a transaction of its own. Pushing, opening a pull request and merging it are separate jobs,
each started once the operator approved that one action, or at once when the step skips
approvals. Cleanup runs on a thread
and retains worktrees needed for recovery. Every branch stays. A job changes only a worktree
that passes the [Git ownership checks](security/git.md#git-and-gh).

`prepare` is the one place Git is asked outside a job:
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

The engine sweeps abandoned worktrees when a project opens. It preserves and revalidates
worktrees needed by pending questions, and the scheduler records usage per instance in the run
document. [Recovery](agents/runner.md#recovery) describes the lifecycle.

`src/ui/automations.rs` draws the Automations screen: the task automation, the triggers, and the
queue and newest runs, read from the `Store` on entry, on a runner notice, after its own changes
and when a trigger fires. `src/ui/runs.rs` serves run cards and the Run tab: it reads the focused
run's events, approvals and log tail from the `Store` and `run::logs` when a notice says
something changed and about once a second while it is live, and sends the runner `Command`s.
Records that cannot be decoded are skipped and counted.

`RealBackend` (`src/run/backend.rs`) is the `Backend` the app uses. An agent job runs the
Claude Code, Codex or Antigravity client in the agent's worktree, and `src/run/agent.rs` decides what the
client can enforce and builds its command line. Test commands run without a shell.
[Agent clients and test commands](security/agent-processes.md#agent-clients-and-test-commands)
states how a client is found, started, checked and logged, and
[agent execution](agents/agent-execution.md#agent-execution) gives its prompt and arguments.

The output is read for cost, tokens and the report (`src/run/report.rs`), which is validated
before the engine stores it on the node and the next prompt uses it. A failed agent job still
carries what it spent (`AgentFailure`), which the engine adds to the run's totals on every
path, and what a reviewer asked for at a rework is kept on the run (`rework_notes`) for the
prompts of the nodes that run again. `src/run/process.rs` finds and starts the runner's
programs, the Git layer's included. It is tested with a fake client, a small program compiled
by the test run, never a provider.

## Task automation

Each open project owns an `AutomationHandle` (`src/run/automation.rs`) backed by an
`AutomationWorker` OS thread with its own `Store` connection. The worker blocks on
`Receiver::recv_timeout` with zero idle polling and wakes GPUI's foreground loop via the shared
`WakeSignal`.

- **Storage.** Per-project settings (`AutomationConfig`, `kind = "automation"`) and recent check
  logs (`AutomationLogEntry`, `kind = "automation_log"`, capped at 20 redacted entries) live in
  `.saio/saio.db` through `src/store/automation.rs`.
- **Task pickers.** In `TaskPickerMode::Priority`, the worker deterministically picks the highest
  priority `Open` task (ties broken by creation time and id) with zero model calls. In
  `TaskPickerMode::Agent`, it runs a strictly read-only agent profile over `Backend::run_agent`
  against the versioned `TaskPickReport.v1` schema and validates that any returned `task_id` matches
  an existing `Open` task before emitting `AutomationNotice::TriggerRun`. Neither mode offers a
  task that is in the run queue. A call that starts no run, an answer of no task included, keeps
  identical input from being sent again for 30 minutes.
- **Interval and workflow check.** Before picking a task or calling the AI picker, the worker
  verifies that the configured workflow resolves in the app database, failing with
  `workflow_not_found` otherwise. When the version of the chosen workflow that the project runs has a
  Task Picker step, the step's seconds separate the checks; otherwise `interval_minutes` does, also
  when the app database cannot be read. Saving or deleting a workflow and activating a version
  reload the workers: deleting the workflow of an active worker pauses it with `workflow_not_found`,
  and saving an existing workflow clears that error while leaving the loop safely paused
  (`operator`). An unchanged `none_ready` or `error` outcome is logged once, and `started` is logged
  when the run exists.
- **Run coordination.** `ProjectEntry::tick` translates `AutomationNotice::TriggerRun` into a
  `RunTaskSource::Claim` start, refused with `task_not_open` when the task is no longer open or is
  queued (the worker then waits for its next check), and forwards run status updates (`notify_run_started`, `notify_run_status`,
  `notify_start_refused`) back to `AutomationHandle`. `AutomationNotice::Changed` refreshes the
  Automations screen and Tasks screen without per-frame SQLite queries. A refused claim raises
  one toast per code until a run starts or the loop resumes.

## Providers

The **Subscription** tab lists the runnable native clients: Claude Code, Codex and Antigravity.
The **API Key** tab lists direct API key providers (Anthropic API, OpenAI API, Google Gemini
API) separately; direct API key execution is not active. The operator enables the native clients
they use once, in App Settings, for every project, and the choice is stored in the app database.
A run or a thread reads providers, agents and workflows from the app database. Testing a client
runs `<client> --version` under the [local access](security.md#local-access) rules, and stops it,
with what it started, at a timeout. It proves the client is installed and nothing about sign-in.

The **Local** tab lists the local model servers, llama.cpp (`llama-server`) and LM Studio
(`ProviderKind::LocalServer`). Their agents run on Claude Code (`Client::for_provider` maps both
to `ClaudeCode`) pointed at the server's Anthropic Messages endpoint. The provider record holds the
server's loopback address and the model ids its last check read from `GET /v1/models`
(`src/providers/local.rs`); an agent takes any checked model name for such a provider, since the
server decides what is loaded. A run snapshots the addresses it uses in `Run.endpoints`, and a
conversation reads the address when its session opens; the backend then sets the client's
environment ([local servers](security/agent-processes.md#local-servers)).

Subscription usage comes from the client (`src/run/usage.rs`), with its own sign-in and no model
turn: Claude Code answers the `get_usage` control request (experimental, so a build may answer
with no limits), Codex the app server's `account/rateLimits/read` and Antigravity
`agy usage --json`. The query is app-wide, so it starts the client outside a project's `Backend`,
as [the usage query](security/agent-processes.md#subscription-usage-query) describes, and stops it
within 45 seconds. The window length, model group, percentage, reset time and plan name are what
is stored, on the provider in the app database. A client without subscription limits, such as one
on an API key, is reported as unavailable, and the last stored answer stays.

Providers, roles, agents, workflows, skills and instructions are app-wide in `<config_dir>/saio.db`
so the operator configures their team once and uses it across projects. Budget, tool policy,
custom tools and memory stay per project, so each project decides its own limits, allowed hosts,
denied paths/commands and which global agents can invoke each project tool (`Tool::agent_ids`).
Every SAIO process on the machine shares the app database.

## Agent skills

Agent skills are app-wide, reusable instructions (`src/skills.rs`), stored as `Skill`
documents in the app database and managed under **Agents → Skills**. SAIO resolves and
injects these skills itself. Native client configuration follows the profile's "Load my client
configuration" option and the adapter's capabilities (see
[Agent execution](agents/agent-execution.md#agent-execution) and the
[session limitations](security/sessions.md#known-gaps)).

- **Activation.** An enabled skill is `Global` (on unless a profile opts out), `ByRole { roles }`
  (on for a matching role, compared without case, unless the profile opts out) or `Assigned`
  (on when listed in `AgentProfile::skill_ids`). Profiles opt out with `excluded_skill_ids`. A
  conversation adds skills with `Thread::skill_overrides`. Disabling a skill
  turns it off everywhere.
- **Injection.** `ThreadSupervisor` adds the resolved skills to the session preamble, and a
  run snapshots them in `Run.skills` when it is prepared (`prepare_with_guidance`), so a run
  stays reproducible. The supervisor keeps a SHA-256 fingerprint of the resolved skills on the
  live session and reopens the session, with bounded history, when they change. The block is
  bounded, redacted and delimited, and never grants a permission
  ([security rules](security/sessions.md#attached-files-skills-search-and-export)).
- **Token estimates.** A deterministic local estimator shows `~N tok` per skill, agent and
  conversation, and the Skills view compares the total with a soft budget. An agent's estimate
  adds the fixed runtime text of its prompt (`agent::runtime_text`, without the project memory
  note) to its instructions and skills. These are
  estimates, separate from the billed usage reported in `ThreadUsage` and `RunTotals`.
- **Files.** `SKILL.md` import and export, and optional starter templates.

## Agent instructions

**Instructions** is a separate app-wide library of reusable operator guidance, stored as
`AgentInstruction` documents in the app database. An instruction has a name, optional
description, Markdown content, activation rule, priority, enabled state and version history.
Activation follows the same global, role-based, profile assignment and conversation override
rules as [agent skills](#agent-skills), with independent selections and limits.

The [Instructions tab](agents/desktop-app.md#agents-hub) manages the library, and agent
profiles and conversations select from it. Estimates use the same deterministic local estimator
as Skills.

`ThreadSupervisor` resolves instructions before a turn and reopens the session with bounded
history when its effective instruction fingerprint changes. Runs store immutable snapshots in
`Run.instructions` during preparation and use them for retry and resume. The prompt declares
this guidance order:
runtime rules, the profile's custom text, library Instructions, then Skills. The runtime enforces
permissions independently of this textual guidance
([security rules](security/sessions.md#attached-files-skills-search-and-export)).

## Agent execution

Dynamic nodes and spawn policies run on the same engine (`src/run/dynamic.rs`): a fan-out
records the items of a plan on its own state, a decision records its choice, and the agent
nodes after them start more or fewer instances, or none, while the run's node set stays fixed
([dynamic nodes](agents/dynamic-nodes.md#dynamic-nodes)). Plan items and decisions are
[untrusted text](security/agent-processes.md#agent-clients-and-test-commands).

Each topic of an agent job has its own specification:
[agent execution](agents/agent-execution.md#agent-execution) (prompt, arguments, permissions and
environment), [Git](agents/runner.md#git) (worktrees, integration, push and pull request),
[reports](agents/runner.md#reports) (the versioned schemas) and the
[security model](security.md). Commands and tests are in the
[development guide](development.md).

## Interactive threads harness

Each open project runs a `ThreadSupervisor` (`src/run/thread.rs`) alongside its workflow
`Runner`. It opens a worker-side `Store` connection and manages interactive sessions behind
`Backend::open_session` (`src/run/session.rs`). The worker serializes turn admission, evaluates
the effect gate, binds approvals, tracks the thread budget and active runtime (with
`ExtendBudget`), closes idle sessions and reconciles on shutdown. The
[interactive sessions](security/sessions.md#interactive-sessions) rules own the session
lifecycle, the permission modes, one-time approvals and the thread budget.

`Thread` and ordered `ThreadItem` documents live in the SQLite `docs(kind, id, data)` table
(`thread` and `thread_item`). Each `Thread` also holds a persisted FIFO list of
`queued_messages`. When a turn finishes cleanly as `Idle` with no active Git job,
`ThreadSupervisor` atomically pops the front queued message inside the same SQLite transaction
that writes the new `OperatorMessage` and marks the thread `Running`; any pre-check failure
leaves the queued item intact at the front. Session closes and `Store::interrupt_threads` pause
the queue without losing messages, and archiving clears it. The
[queue bounds](security/sessions.md#permission-modes-and-the-effect-gate) say when it never
dispatches by itself. When a project opens under its exclusive lock, `Store::interrupt_threads`
marks active turns `interrupted`, closes open streaming items and withdraws pending approvals.

`RealBackend::open_session` starts the Claude Code, Codex or Antigravity adapter.
The adapters speak one
JSON value per line over `session_wire.rs` (a line over 16 MiB ends the session, since it may be a
request the client waits on), and they turn the client's permission requests into
`ApprovalRequested` events for the supervisor's gate.
[Client adapters](security/sessions.md#client-adapters) states the controls each one starts
with and which mode switches restart the process. A new session process gets a `Session context`
preamble and, on an existing thread, an excerpt of recent messages; SQLite stores only the
operator's clean message ([session lifecycle](security/sessions.md#session-lifecycle),
[preamble](security/sessions.md#permission-modes-and-the-effect-gate)).

A Claude Code result with `is_error: true` is a failed turn whatever its subtype, even
`subtype: "success"`. Its error detail is the `errors` list, or the
`result` text when there are no errors, sanitized, redacted and length-limited. `success` is
never used as an error label; without detail, the translated generic error is shown.

Supervisor and UI tests use scripted sessions in `src/run/fake.rs`. The adapters are tested
with inline protocol lines, and through `RealBackend` with the fake client process in
`src/run/backend/tests.rs`.

A `Worktree` thread gets its Git worktree from the supervisor, through the same `Vcs` as the
workflow runner: `worktree` on the first message, then `resume_worktree` with the saved checkpoint
on every later one (which verifies the tree and rebuilds it from its branch if the folder is
gone), and never `worktree` again, because that replaces a tree holding the agent's work. The
branch, base commit, `base_branch` (the project's checked-out branch when the tree is first made)
and checkpoint are saved on the `Thread` before a session can use them. `base_branch` is
`None` for a detached HEAD and for a thread stored without the field, and Merge then refuses
(`base_branch_unknown`) rather than guessing a target. The session and the effect gate use the
worktree as their working directory, and a failed start removes the tree and its branch again.
Backends that cannot open sessions (`sessions_supported`) are asked first, so nothing is made
on disk for them.

[Archiving](security/sessions.md#worktree-threads) commits the tree and keeps the branch.
Restoring an archived thread (`ThreadCommand::Unarchive` → `Store::unarchive_thread`) clears
`archived` and returns the status to `Idle` (or `BudgetExceeded`), and the next message rebuilds
the worktree through `resume_worktree` using the preserved branch and checkpoint.
Deleting a thread (`ThreadCommand::Delete` → `Store::delete_thread`) first retires the worktree
as an archive does, or, when the operator also deletes the branch, removes the folder and runs
`Vcs::delete_branch` with `force`; the thread and its `ThreadItem` documents are removed in one
transaction only after Git succeeded.
[Local search](#shell-and-navigation) covers threads and their messages. The supervisor runs
Git on its own thread, so a slow checkout delays the project's other threads.

The Inspector reads changes through `Vcs` against the recorded base commit, or `HEAD` for a
Local thread. An idle, unarchived Worktree thread can commit, discard with confirmation, or
merge into its recorded base branch, and a Local thread can commit and discard in the project
checkout, under the [Git safety checks](security/git.md#git-and-gh). Push and PR clicks persist
as `ThreadItemKind::GitJob` items bound to the branch head and run at once on their own worker
threads, off the supervisor and UI threads. `Backend::vcs_with_policy` creates a Git handle
with immutable settings for each job: the project's current policy for a conversation action,
or the run's snapshot for a workflow. Handles share Git locks and worktree ownership records.

Launching a workflow from a thread composer, the Workflow launcher or a task drawer runs
`Runner::start_for_thread`, which atomically validates, creates a task when needed, starts the
run and attaches a `ThreadItemKind::RunCard` to the thread. `src/ui/run_card.rs` renders that
card live, with the approvals, actions, activity and Run tab of `src/ui/runs.rs`. Every admitted
run gets a card while an agent is enabled to own a conversation: `prepare` puts it in the thread the start names, else in a new one, and
`run::host_thread` makes that conversation when a run without one is opened.

### Run results in chat

When a conversation hosts a multi-agent run (a `RunCard`), the next turn's prompt gets a
bounded, redacted block of that run's results, built by `src/run/run_context.rs` (called by
`build_run_context` in `src/run/thread.rs`) from the run in the `Store`. The run engine is not
involved. [Run results in chat](security/sessions.md#run-results-in-chat) owns the contents and
limits.

Operators can also attach workspace text files to a turn (`@file` inline autocomplete). `ThreadSupervisor` lists candidate files off the UI thread
(`ThreadCommand::ListFiles` → `ThreadNotice::Files`) and resolves attached files at turn
dispatch through `src/run/file_context.rs` against the active `workdir`. Only lightweight
`FileAttachment` metadata (`path`, `truncated`) persists on `OperatorMessage` (and `attachments`
paths on `QueuedMessage`). [Attached files](security/sessions.md#attached-files-skills-search-and-export)
states the checks and size bounds.

### Delegated subagents

In `ChatMode::Project` conversations, `ThreadSupervisor` attaches the local stdio MCP server
`saio_subagents` (`saio --subagent-mcp <project_root> <thread_id> <token>`) when **Allow agents
to invoke subagents** is enabled in App Settings → Conversations. Tool calls cross the process
boundary exclusively via atomic, symlink-checked files under
`.saio/sessions/<thread_id>/subagent_ipc/{req,res}/` authenticated with a 128-bit per-session
token (zero network sockets).

Subagents are stored as `subagent` (`SubagentRun`) and `subagent_item` records in `.saio/saio.db`
so they stay out of the main sidebar. Each subagent opens asynchronously off the supervisor
thread on any enabled provider/model or SAIO `AgentProfile`, with monotone permission narrowing,
optional isolated Git worktree (`workspace: "worktree"`), inline approval routing, parent budget
rollup, blocking wait (`background: false` / `subagent_wait`), and reactive wakeup turns when
background subagents finish. The parent stream displays inline expandable `SubagentCard` rows, a
live waiting bar, and a dedicated **Subagents** tab in the Inspector.
