# Conversations

The main view is a multi-turn conversation with a native agent. A project can have several
threads (shown as conversations), with or without tasks. The operator follows streaming
messages, tool activity, changes and usage in the thread, and approves individual effects there.

A workflow runs on the workflow engine as an orchestrated [run](runner.md). Every run is
[followed and controlled in a conversation](desktop-app.md#following-a-run), and the next chat
turn sees a bounded, redacted summary of its results.

The [interactive sessions](../security/sessions.md#interactive-sessions) rules cover client
verification and live permissions.

With [project memory](../architecture.md#project-memory) on, the agent has tools to list, read,
write, update and delete the project's memory entries, and the first message of a session
carries a note that says so. It saves an entry when the operator asks it to remember something
or when the information is durable and important. Turning the setting on or off reopens the
session on the next message.

## New conversation

**New conversation** is the main workspace view, which the code calls Threads & Chat: a
composer centered horizontally and vertically in the available area, with two modes,
**Chat** and **Workflow**. The view contains the project heading and composer;
the [Inbox](desktop-app.md#inbox) gathers project activity and open tasks.

The project path above the composer uses `~` for the operator's home directory.

A sent message is saved and shown before the client starts, which can take several seconds. If
the client does not start, the conversation shows the error and the next message tries again.
Stop pressed while the client starts ends the turn without sending it.

- **Chat** mode: choose a model from any enabled and available provider (discovered from each
  native client without running a turn, with effort-suffixed Antigravity variants grouped under
  their base model), reasoning **effort** (showing only the levels supported by the selected
  model — such as `Low`, `Medium`, `High`, `Extra high` or `Max` — and hidden for models without
  effort support), workspace (`Local`, preselected, or `Worktree`) and optional **Plan** mode
  toggle, in that toolbar order. Chat runs directly on the selected provider and model without
  choosing an agent profile. Hover over each option in the workspace menu for a tooltip
  explaining its effects. The draft is optionally pre-filled and linked from an existing task
  with editable title, description and acceptance criteria.
- **Workflow** mode: type a prompt to create a new task and start a workflow, or pick an
  existing task and workflow, opening a linked `Worktree` thread with an embedded live run card.

Direct chat uses writable permissions with a guarded shell bounded by the project's tool policy:
`Ask` on Codex and Antigravity and `Auto` on Claude Code (prompting on destructive commands).
Turning on **Plan** mode keeps turns read-only (`Plan`) until the operator approves a plan or
exits Plan mode.

## Thread view

Opening a thread shows:

- an editable title,
- an actions menu (**…**) with **Find in conversation**, **Copy transcript**, **Archive
  conversation** and **Delete conversation**,
- **Find in conversation** (`Ctrl+F` / `Cmd+F`, with match counts, `Prev`/`Next` navigation and
  highlighted matching cards),
- **Copy transcript** (sanitized, redacted Markdown copied to the clipboard),
- centered 780px sanitized stream (operator messages, streaming agent messages and collapsible
  reasoning formatted with SAIO's safe Markdown subset — headings, lists, tables, inline code
  and fenced code blocks with Copy, and no HTML, images or clickable links, see [safe
  Markdown](../security.md#safe-markdown) — plus plain-text tool calls, file diffs, one-time
  inline approvals with policy denial reasons, inline plan approval cards, live embedded workflow
  [run cards](desktop-app.md#following-a-run) for status, approvals, agent questions, run
  actions and errors, turn usage and budget-limit extension).

A run card of a succeeded run shows the result below its steps: each agent step's summary, or a
review's verdict and findings, as plain text. The card marks truncated results. A turn stopped
before the client reported any usage reads "usage not reported": what it spent is unknown and not
counted against the budget.

Consecutive reasoning and tool calls within a turn share one expandable activity line between
messages. It shows **Thinking…** while active, then counts of reads, searches, edits, commands
and other tools. Counts represent tool calls, including failed calls, rather than distinct files
or commands within a shell invocation. Expanding the line reveals the original ordered items
and their details. Failures appear in the summary and open the group unless the operator has
explicitly folded it. A completed or interrupted turn ends its activity indicator.
Expanded tool outputs grow to at most 320px high and scroll vertically to show longer output.

Find in conversation opens the group and detail containing the selected match and scrolls to
that item. Searching does not change the operator's saved folds.

Opening a thread with an active turn shows its latest output. New output is followed while the
stream is scrolled to the end; scrolling up keeps the reading position.

A collapsible right-hand Inspector shows conversation metadata, any linked task with a jump to
Tasks, and budget meters. A conversation with a run card also has a
[**Run** tab](desktop-app.md#following-a-run), and a conversation that spawns subagents has a
**Subagents** tab listing each subagent's metadata, worktree branch, and full transcript.

## Composer

An anchored bottom composer has Send/Queue/Stop and a toolbar ordered model, effort, workspace,
**Plan** toggle and **Run workflow** (legacy agent-backed threads also display their agent
indicator). The toolbar ends with the
[subscription usage](../architecture.md#providers) of the conversation's provider, when that
native client is enabled.
The model (across any enabled and available provider in direct chat), effort and Plan mode can be
changed while the conversation is idle; changing provider, model or effort reopens the session
with bounded conversation history. The workspace identifies the conversation's fixed choice.

`Enter` sends by default, `Ctrl+Enter` (`Cmd+Enter` on macOS) adds a line, and `Shift+Enter`
adds a line. App Settings → Conversations can invert the Enter and Ctrl/Cmd+Enter actions
for every project. The send button shows an icon, with the current action and both shortcuts
in its tooltip. A selected autocomplete item takes precedence over sending.

The composer supports:

- `@file` workspace file attachments (inline `@` autocomplete,
  bounded, redacted UTF-8 files up to the per-message maximum of App Settings → Conversations,
  default 8, shown as removable chips in the composer and read-only chips on messages and queued
  follow-ups).
- `/` autocomplete, grouped into **Commands** (`/plan`, `/build`, `/config`, `/help`),
  **Skills** and **Instructions**. Picking `/plan` activates Plan mode, picking `/config`
  activates SAIO Config mode, picking `/help` activates SAIO Help mode, and picking `/build`
  returns to normal project chat, stripping the `/...` token while keeping focus in the composer.
  Typing any of these commands directly and sending switches mode without sending an empty
  message; typing `/<command> <message>` switches mode before sending the message. Picking a
  skill adds it once to the conversation context; its selected entry shows the description in a
  tooltip on mouse hover or keyboard navigation. Instructions show explicit enabled/disabled
  states and toggle the conversation's effective selection, including inherited instructions.
  Mode and context changes wait until execution is idle. Only skills explicitly selected in the
  conversation appear as chips above the message field, each with a remove button while
  execution is idle.
- A persisted FIFO queued-messages panel above the composer (up to the maximum of App Settings
  → Conversations, default 10, sanitized plain-text
  follow-up messages with inline Edit, Remove, Clear and manual Send next, auto-dispatching
  after a clean turn and pausing on Stop, failure, budget exhaustion or restart).
- A **Run workflow** menu (reusing the thread's linked task or creating one from the draft or
  thread title).

## Delegated subagents

When **Allow agents to invoke subagents** is enabled in **Settings → Conversations** (on by
default), an agent in normal project chat can delegate subtasks to isolated child agents across
any enabled provider, model, or configured SAIO agent profile (`saio_subagents` MCP tools:
`subagent_catalog`, `subagent_spawn`, `subagent_wait`, `subagent_status`, `subagent_list`,
`subagent_message`, and `subagent_stop`):

- **Context savings and parallel work.** A stronger model can delegate read-only exploration to a
  cheaper or faster model (keeping large searches out of its own context), or split heavy work
  across multiple subagents running concurrently (up to the concurrency limit in **Settings →
  Conversations**, default 4).
- **Blocking and background modes.** With `background: false` (default), the parent waits inside
  the tool call while the conversation displays a live **Waiting for subagent…** banner. With
  `background: true`, the call returns immediately with `subagent_id` so the parent can spawn
  parallel subagents and either call `subagent_wait` or end its turn and be woken up
  automatically when background subagents finish.
- **Workspace isolation.** Read-only subagents share the parent workspace. Write-capable
  subagents (allowed only when the parent itself can write and is not in Plan mode) can share the
  parent workspace one at a time or pass `workspace: "worktree"` to run in isolated Git worktrees
  on branches `saio/<thread>/<subagent>`.
- **Live UI inspection and control.** Each delegated subagent appears as an expandable inline
  card showing its title, provider/model or profile, access/workspace chips, live metrics,
  status, and a **Stop** button, plus a dedicated **Subagents** tab in the right-hand Inspector
  for inspecting the full transcript without cluttering the sidebar. Any operator approval
  requested by a subagent appears inline in the parent stream with a subagent badge.

## Plan mode

A conversation can run read-only planning turns before making changes. Activate Plan mode with the
composer **Plan** toggle, `/plan` in `/` autocomplete, or a `/plan` prefix when sending. The
composer highlights the **Plan** toggle and the Inspector lists `Plan` as the permission mode.

While Plan mode is active, every turn runs read-only across all native clients (see
[Permission modes and the effect gate](../security/sessions.md#permission-modes-and-the-effect-gate)).
When a planning turn finishes cleanly, SAIO appends an inline **Plan ready for approval** card
(`ThreadItemKind::PlanProposal`) to the stream with three actions:

- **Approve & build** (`ThreadCommand::ApprovePlan`): exits Plan mode, switches the conversation
  to the agent's default execution mode (`Ask` or `Auto`), reopens the session with write
  permissions, and sends the implementation turn. When the conversation uses a read-only agent
  profile, the card shows a **Build agent** dropdown of enabled writable profiles (or a warning
  notice if none is enabled, disabling approval until one exists).
- **Request changes**: focuses the reply composer while staying in Plan mode. Sending another
  planning turn marks any earlier pending plan card as closed and appends a fresh card once the
  revised turn finishes.
- **Exit plan mode** (`ThreadCommand::DismissPlan`): marks the pending card as dismissed and
  returns the conversation to the profile's default mode without starting a turn.

## SAIO Config and Help modes

A conversation can switch into a dedicated SAIO assistant mode with `/config` (`ChatMode::Config`)
or `/help` (`ChatMode::Help`). Both modes keep the project workspace strictly read-only
(`PermissionMode::ReadOnly`, `ExecutionLocation::Local` on new threads, with no Git worktree
created), and omit project memory and project coding skills and instructions so the session stays
focused on SAIO itself (see [SAIO Config and Help modes](../security/sessions.md#saio-config-and-help-modes)).

- **`/config`**: attaches the local `saio_config` stdio MCP server so the assistant can inspect
  and update SAIO's app-wide settings, providers, roles, agent profiles, skills, instructions,
  workflows, and the active project's budget, tool policy, workflow bindings, task automation,
  triggers, destinations, tasks, and safe App Settings preferences. Saving an agent, validating
  or saving a workflow, and updating the project tool policy also check client permission
  enforceability against the active project policy and report any `workflow_warnings` or
  `run_blockers` (naming the step, agent, provider, and reason) before a run is started. Changes
  reload the live UI automatically.
- **`/help`**: injects the embedded SAIO Help Reference (`src/saio_help.rs`) and a compact,
  redacted summary of the setup into the session context to answer questions about screens,
  settings, workflows, shortcuts, and security rules.

While either mode is active, the composer toolbar displays an active mode pill (click it or send
`/build` to return to normal project chat) and the Inspector shows the active mode.

## Worktree and Local threads

A `Worktree` thread works in its own Git worktree, `.saio/worktrees/<thread>/<thread>` on branch
`saio/<thread>/<thread>`, made from the project's last commit when the thread starts (or on the
next message of a thread that has none).

The thread also records the project's checked-out branch as `base_branch` when the worktree is
first made; a detached HEAD, or a thread stored without the field, has none, and Merge then
refuses with `base_branch_unknown`.

The Inspector shows its branch, base commit and folder. The workspace tooltip explains that
uncommitted changes in the project are not included.

The conversation made for a run of a project without Git is always `Local`.

A `Local` thread works in the project checkout itself and has no branch of its own. One
`Local` turn runs at a time per project, because they share the checkout.

Threads run on the native `claude`, `codex` and `agy` clients. The
[verified clients](../security/verified-clients.md#verified-clients) list the builds checked by hand.

## Changes and Git actions

- **Changes.** The Inspector's Changes tab lists changed files, including untracked files, with
  their change kind and added/removed line counts (`+`/`-`). Selecting a file, by click or with
  Tab and Enter, loads a plain-text unified diff with added and removed lines colored, and
  **Copy diff** copies the text shown, which is for reading and not a patch to apply.
  **Refresh** reloads the changes. Worktree diffs compare against the recorded
  base commit, including changes already committed on the thread branch. Local diffs compare the
  project checkout against `HEAD`.
  Diffs are untrusted text, sanitized, redacted and size-capped, with truncation indicated.
- **Git actions.** An idle, unarchived Worktree thread offers **Commit** with an editable
  multi-line message that starts as the conversation title, **Merge** into its recorded base
  branch, **Push**, **Open pull request**, and **Discard** with confirmation. A Local thread
  offers **Commit** and **Discard**, which act on the project checkout, so its message starts
  empty; Merge, Push and Open pull request need a Worktree thread
  (`git_action_local_unsupported`).
  - A Worktree thread's commit and discard act only on its registered worktree. A Local
    discard resets tracked files and removes untracked ones, keeping ignored files and `.saio/`.
    Local commit and discard wait until every Local turn in the project is idle
    (`local_turn_active` while another conversation uses the checkout).
  - Merge is refused if the base branch is unknown, the project checkout is dirty, is not on
    that branch, or has a merge or rebase in progress. A conflict aborts the merge and leaves
    the checkout exactly as it was.
  - Push and Open pull request run at the operator's click, with no confirmation card. Each is
    a job bound to the thread, branch and current head, withdrawn if the head moves before the
    remote call. Both jobs check whether their effect already exists, and push is never forced.
    Open pull request targets the thread's base branch, or the repository's default branch when
    it has none. They run off the supervisor and UI threads, with the Git settings of the
    project's policy captured at the start of the action.
  - The agent itself commits, pushes or opens a pull request only when its profile sets that
    action to Autonomous ([Git rights](../security/sessions.md#permission-modes-and-the-effect-gate)).
  - Git actions are refused on active or archived threads.

## Archive and restore

**Archive conversation** is in the header's actions menu and on the selected conversation's
sidebar row. Both ask in a confirmation modal.

Archiving commits what is in the worktree to its branch, removes the folder and keeps the
branch; if that commit fails, or the folder is still in use after a few tries (`worktree_busy`),
the thread stays unarchived with the worktree in place.

Archived conversations remain readable and searchable from the sidebar `Archived` filter, Inbox
`Archived` tab, and Command Palette, and can be restored via **Restore conversation**
(`ThreadCommand::Unarchive`): a restored `Worktree` thread rebuilds its worktree from its
preserved branch and checkpoint on the next message.

An agent that changes its worktree's branch or `.git` file makes every later message and the
archive fail with `worktree_failed`; the operator saves what they need from the folder, deletes
it and tries again, and the branch is kept.

## Delete

**Delete conversation** (in the header's actions menu and on the selected conversation's sidebar
row, available on idle and archived conversations, `ThreadCommand::Delete`) removes the conversation and its whole transcript for
good after a confirmation dialog, with the client's files under `.saio/sessions/`. For a `Worktree` conversation the confirmation also offers to
delete its branch: left unchecked, the worktree is committed to the branch like an archive and
the branch stays; checked, the folder is removed without saving and the branch is deleted with
`git branch -D`, losing any unmerged work. If Git cannot save or remove the worktree
(`commit_failed`, `worktree_busy`) or delete the branch, the conversation is kept. An active
conversation refuses with `thread_active`. When a run shown in the conversation has not finished,
the dialog says that deleting does not stop it.

## Run results in chat

When a conversation hosts a multi-agent run (a run card), the next chat turn gets a bounded,
redacted block of that run's results, wrapped as untrusted data and put before the operator's
message, which is stored without it, so the chat agent can discuss them. The block is built from
the stored run and does not change the engine, its reports or its storage. [Run results in
chat](../security/sessions.md#run-results-in-chat) owns what the block holds, its limits and how
it is delimited as untrusted data.

## Acceptance criteria

- Closing a project or window asks first while a thread commit, merge, discard, Git request or
  approved Git job is admitted, as it does for a conversation turn. Paused queued messages on an
  idle thread are persisted in SQLite and do not trigger close confirmation or auto-dispatch on
  reopen.
- Two projects can run turns concurrently in one window. A second window shows the
  existing holder's project as locked. Restart restores projects and thread history and
  marks an active turn as interrupted.
- Ask requires approval before writing or executing. Policy denials never prompt or run.
  A worktree turn leaves the project checkout untouched until the operator explicitly merges.
- Changes lists file kinds and `+`/`-` counts, includes untracked files, and loads sanitized,
  size-capped plain-text unified diffs with a truncation notice. Refresh reloads the list.
  Worktree comparisons use the recorded base commit; Local comparisons use `HEAD` and offer
  only Commit and Discard.
- Commit accepts an editable multi-line message, and discard requires confirmation. In a
  Worktree thread both validate the registered worktree. Active or archived threads refuse Git
  actions.
- Merge targets the thread's recorded base branch. An unknown base branch, dirty project
  checkout, another checked-out branch or an ongoing merge/rebase refuses it. A conflict is
  aborted and leaves the checkout untouched.
- Push and Open pull request are separate jobs bound to the thread, branch and head, run at the
  operator's click. A head that moves before the remote call withdraws the job. Each checks for
  an existing effect, push is never forced, and neither job blocks the supervisor or UI thread.
- A run card reads the stored run, so it shows the same state as the Automations list.
- The turn after a hosted run carries its bounded, redacted results as untrusted data, within
  the [limits](../security/sessions.md#run-results-in-chat), only for runs finished since the
  last turn (or the newest ones in a new session), and each run in progress adds one status
  line. The stored message stays the operator's own.
