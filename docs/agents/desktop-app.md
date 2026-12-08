# Desktop app

## Intent

Let a solo developer open a project folder, keep its tasks, configure how AI agents work
on it, and run a workflow on a task with the native clients they already use. The data is
real and local.

## Launch

- `saio` restores the last project list and selection. An empty list offers **Add project**.
  `saio <path>` opens just that folder. `saio --help` prints usage.
- A folder without `.saio/` shows setup. Creating the project writes `.saio/` with the
  database, a lock file and a `.gitignore` containing `*`.
- Each project open in another process appears locked. Its entry offers retry and can be
  removed from the sidebar. The lock stays held until the project's workers finish.
- The custom integrated title bar shows the sidebar toggle, context breadcrumb, global Command
  Palette trigger (`Ctrl+K` / `Cmd+K`), live Fleet Status badge when runs are active or waiting
  for attention, theme switcher (`System` / `Light` / `Dark`, persisted per user), and language
  menu (`English`, `Português (Brasil)`, `Español`). The window title follows the selected open
  project.
- Use **Add project** (in the sidebar footer, welcome screen, or Command Palette) to open a folder
  through the native OS folder dialog without blocking the UI thread; opening, retrying, and
  creating projects run in the background with a non-blocking progress indicator, and recent
  project existence checks are cached off the UI thread.
  The sidebar opens with global **New thread** and **Inbox** navigation at the top, followed by
  expandable **Workspaces** where each project lists recent **Threads** (with live status and
  approval badges), **Tasks** (with open count) and its recent **Runs** with live status
  indicators (expanding via **See all** / **Show older**), plus a pinned footer with unified
  **Project settings** (Agents, Workflows, Providers, Limits and tools) and **Add project**.
  Selecting a different project leaves its runs, threads and screen state in place.
  Closing a project removes it from the saved list and keeps it in the recent list for setup.
- The sidebar folds to a narrow icon rail (`56` points) with the toggle in the title bar or
  `Ctrl+B` / `Cmd+B` (labels become tooltips), or drag its handle to resize it between 200 and
  420 points. Whether it is folded and how wide it is — along with the Runs right-hand inspector
  panel state (`Ctrl+\` / `Cmd+\`) — are kept per user, with the recent projects, theme and
  language. The rail has Inbox, a project switcher, project views and pinned Settings.
- Screens share one visual language (`src/theme.rs`, built on GPUI + `gpui-component` and Lucide
  SVG icons): calm charcoal/alabaster neutral surfaces in custom SAIO Dark and SAIO Light themes,
  neutral pill selections, quiet hairline borders, one soft cobalt accent, centered reading
  columns (780 points for the agent stream; running prose stays at most 720 points wide), and
  consistent button ordering everywhere (secondary, then primary; destructive actions apart).

## Setup

1. Enter the project name (the folder name by default) and an optional description.
2. Optionally choose another project, from those opened on this machine, and the
   settings to copy: agents, workflows, providers, budget and tool policy. Workflows
   require agents.
3. Create the project. It opens at once.

Unselected settings start with defaults. A project that does not copy agents also starts
with three default agents (Planner, Builder, Reviewer, all on Claude Code) and the workflow
"Plan, build, review" that uses them, described in the [runner](runner.md#default-workflow).
They are ordinary records that can be edited or disabled, and they exist only in projects
created after this was added. An invalid combination or a missing source shows
an error and creates nothing. Tasks, credentials and provider check results are never
copied. The copy has its own ID and folder and changes independently of its source.

## Workspace

- **Inbox.** A cross-project feed aggregating pending run and thread approvals, unanswered agent
  questions, recoverable interrupted sessions, and recent threads and runs across all open
  workspaces, with category filters (`All`, `Needs attention`, `Active`, `Recent`) and direct
  jump to each thread or run.
- **Threads & Chat (New thread).** The main workspace view: a centered composer supporting both
  **Chat** mode (choose an agent profile, optional model override, permission mode
  `Read-only` / `Ask` / `Auto`, and workspace `Worktree` / `Local` with local checkout warning,
  optionally pre-filled and linked from an existing task with editable title, description and
  acceptance criteria)
  and **Workflow** mode (type a prompt to create a new task and start a workflow, or pick an
  existing task and workflow, opening a linked thread with an embedded live run card), alongside shortcuts to recent conversations, recent runs and open
  tasks. Opening a thread shows an editable title, centered 780px sanitized plain-text stream
  (operator messages, streaming agent messages, collapsible reasoning, tool calls, file diffs,
  one-time inline approvals with policy denial reasons, live embedded workflow run cards synced
  with Runs for status, approvals, agent questions, cancel and resume, errors, turn usage and budget-limit
  extension), an anchored bottom composer with Send/Queue/Stop, a persisted FIFO queued-messages
  panel above the composer (up to 10 sanitized plain-text follow-up messages with inline Edit,
  Remove, Clear and manual Send next, auto-dispatching after a clean turn and pausing on Stop,
  failure, budget exhaustion or restart) and a **Run workflow** menu (reusing the
  thread's linked task or creating one from the draft or thread title), and a collapsible
  right-hand Inspector showing conversation metadata, any linked task with a jump to Tasks, and
  budget meters.
  A `Worktree` thread works in its own Git worktree, `.saio/worktrees/<thread>/<thread>` on branch
  `saio/<thread>/<thread>`, made from the project's last commit when the thread starts (or on the
  next message of an older thread). The thread also records the project's checked-out branch as
  `base_branch` when the worktree is first made; older threads and a detached HEAD may have none.
  The Inspector shows its branch, base commit and folder, and the composer says that uncommitted
  changes in the project are not included.
  - **Changes.** The Inspector's Changes tab lists changed files, including untracked files, with
    their change kind and added/removed line counts (`+`/`-`). Selecting a file loads a plain-text
    unified diff; **Refresh** reloads the changes. Worktree diffs compare against the recorded base
    commit, including changes already committed on the thread branch. Local diffs compare the
    project checkout against `HEAD` and are read-only: no commit, merge, push, PR or discard.
    Diffs are untrusted text, sanitized, redacted and size-capped, with truncation indicated.
  - **Git actions.** An idle, unarchived Worktree thread offers **Commit** with an editable
    multi-line message, **Merge** into its recorded base branch, **Push**, **Open pull request**,
    and **Discard** with confirmation. Commit and discard act only on its registered worktree.
    Merge is refused if the base branch is unknown, the project checkout is dirty, is not on that
    branch, or has a merge or rebase in progress. A conflict aborts the merge and leaves the
    checkout exactly as it was. Push and Open pull request each require their own one-time
    approval bound to the thread, branch and current head; a changed head or replay is refused.
    Both jobs check whether their effect already exists, and push is never forced. They run off
    the supervisor and UI threads. Git actions are refused on active, archived or Local threads.

  Archiving commits what is in the worktree to its branch, removes the folder and keeps the
  branch; if that commit fails, or the folder is still in use after a few tries (`worktree_busy`),
  the thread stays unarchived
  with the worktree in place. An agent that changes its worktree's branch or `.git` file makes
  every later message and the archive fail with `worktree_failed`; the operator saves what they
  need from the folder, deletes it and tries again, and the branch is kept. Threads run on the
  native `claude` and `codex` clients. A client build that has not been verified is refused with
  `session_unverified`, and the thread then makes no worktree.
- **Tasks.** A board with Open, In progress, Blocked and Done. Create and edit tasks in a
  slide-in detail/edit drawer with a title, description, acceptance criteria, priority and
  labels. Drag a card to another column with native GPUI drag-and-drop, or open the drawer and
  change its status, which is the keyboard path. The detail drawer lists linked conversations,
  offers **Start thread** (opening the New thread Chat composer pre-filled with the task's title,
  description and acceptance criteria ready to edit before sending) and **Run** (starting the
  chosen workflow in a linked thread with an embedded live run card synced with Runs). Delete asks
  for confirmation.
- **Runs.** Start a workflow on a task and follow it in a centered editorial agent stream
  (step selector strip, inline approvals with plan/report previews before Approve and Reject,
  collapsible thinking and tool-call rows, and an anchored bottom reply dock for agent questions),
  paired with a collapsible, resizable right-hand **Inspector** (`Overview` with steps, dynamic
  outcomes and budget progress bars; `Log` raw tail; and `Events` timeline). Recent runs are
  chosen directly from each workspace in the main sidebar. A workflow with dynamic steps (a
  fan-out, a decision, per-item or conditional agents) runs too, and the inspector shows the plan
  items, the decision and the steps left out. The task editor has a Run button too. Closing a
  project or the window asks first if an affected run is active or preparing. A run needs `git`
  on the PATH and the `claude` or `codex` client the workflow's agents use. The
  [workflow runner](runner.md#screens) specifies the screen.
- **Agents.** Profiles with role, provider and model, instructions, permissions and limits,
  listed as cards. The detail and the form lay the sections out in two columns (identity
  and model, permissions and limits) with instructions below, and stack them in a narrow
  window. A change that alters something creates a new version. A profile can be disabled
  or duplicated.
- **Workflows.** Cards that show each workflow's status (Ready, Has warnings, Needs
  fixes, from the same validation as the editor), its steps grouped by depth and the agents
  it uses, with Edit and Duplicate. Duplicate opens an unsaved copy in the editor. The editor
  draws the workflow on a canvas: each step is a card (its id, kind, agent, spawn policy and
  an issue marker) that can be dragged, and the dependencies are arrows. Drag from the dot on
  a card's right side to another card to make that card wait for it, click an arrow and press
  Delete (or use the right-click menu) to remove it, and add a step from the toolbar or the
  right-click menu, where each enabled agent and each other kind is one entry. The canvas
  pans, zooms (Ctrl+scroll), fits the view and lays the steps out again. The arrows on a
  cycle are drawn red, and the step the cycle starts at gets the red border. Rework edges are
  dashed arcs and are edited in the side panel. Clicking a card opens its form in a side
  panel, and with nothing selected the panel shows the issues, a list of the steps (a button
  each, so the steps can be reached from the keyboard), the name and description, the settings
  and the rework edges. A step's form also moves it earlier or later in the list: the
  position on the canvas does not matter to a run, but the order does, since the earlier of
  several ready steps starts first when the agent limit is reached. Issues update as the operator
  edits. Errors block saving, warnings do not. The card positions are saved with the
  workflow without a new version, and a workflow saved before they existed is laid out
  automatically. Copy as Mermaid puts the flow on the clipboard as a flowchart.
- **Providers.** Enable the providers the project uses. Test checks that a native client
  answers `--version`. API providers are never contacted.
- **Limits and tools.** The budget and the tool policy (network mode, allowed hosts,
  denied paths and commands, escalation) and the project's custom tools. A tool has a name,
  a description, one plain command and an enabled switch. Add a blank tool or one of the
  examples (`cargo test`, `cargo clippy`, `cargo fmt --check`, `git status`, `git diff`,
  `pnpm test`, `pnpm lint`), edit it, switch it off or delete it, and Save checks it with the
  rest of the policy. A tool is assigned to an agent with a checkbox under the agent's
  permissions, and the agent's detail lists its tools. A tool an agent still lists cannot be
  deleted.

## Acceptance criteria

- Opening a project restores its tasks and settings exactly as left, after a restart.
- Projects can run workflows concurrently in one window. A second process on a held
  project shows it as locked and can retry after the holder closes it.
- Creating a project by copying keeps agent references in the copied workflows, skips
  tasks and check results, and leaves source and copy independent.
- A save that changes nothing creates no version.
- A workflow with a cycle, an unbounded rework edge or an unknown agent cannot be saved.
- Moving a node creates no version.
- Starting a run never freezes the window, even while Git is slow, and a second start
  while one is under way is refused. Neither does stopping a run to quit.
- The Runs screen lists the current tasks and workflows every time it is opened, and a damaged
  run record does not stop it or flood the window with messages.
- A run that is waiting on an approval shows it, with the plan or report it asks about, before
  Approve and Reject. A run whose agent asked a question shows it, as plain text, with a box
  for the answer. Which agents may ask is a switch of their permissions. A run left active by a
  closed window comes back as interrupted and can be resumed or cancelled.
- Every visible string exists in all three catalogs, and the tests check key and
  placeholder parity.
- The thread Inspector shows changes and diffs with the correct comparison base and enforces
  the Worktree actions and Local read-only boundary in [Harness acceptance](#harness-acceptance).
- Closing a project or window asks first while a thread commit, merge, discard, Git request or
  approved Git job is admitted, as it does for a conversation turn. Paused queued messages on an
  idle thread are persisted in SQLite and do not trigger close confirmation or auto-dispatch on
  reopen.

## Not in this slice

Artifacts, external task sources, and provider sign-in and quota checks.

## Delivered harness

Phase 1 delivered the multi-project Threads & Chat workspace, sidebar recent threads with status
badges, close confirmation for active turns, multi-turn stream items, inline one-time approvals,
budget progress bars and limit extension, and the `InteractiveSession` backend trait.
Phase 3 delivered dedicated thread worktrees with cleanup on archive, the Inspector's Changes
tab and Worktree Git actions described under [Threads & Chat](#workspace).
Phase 2 delivered the native client adapters: verified Claude Code and Codex sessions open
behind `Backend::open_session` (`src/run/session_claude.rs`, `src/run/session_codex.rs`), so
threads, the Changes tab and the Git actions run on the real clients. See
[ADR-0015](../adr/0015-interactive-sessions.md#verified-client-protocols) for the verified
builds and the known gaps.
Phase 4 delivered tasks and inline runs: **Start thread** from an existing task pre-fills the
Chat composer with editable title, description and acceptance criteria while keeping `task_id`
linked; launching a workflow from an open thread composer, the Workflow launcher, or the task
drawer atomically attaches a live `RunCard` (`src/ui/run_card.rs`) synced with Runs for status,
approvals (with plan/report previews), agent questions, cancel and resume.

### Harness acceptance

- Two projects can run turns concurrently in one window. A second window shows the
  existing holder's project as locked. Restart restores projects and thread history and
  marks an active turn as interrupted.
- Ask requires approval before writing or executing. Policy denials never prompt or run.
  A worktree turn leaves the project checkout untouched until the operator explicitly merges.
- Changes lists file kinds and `+`/`-` counts, includes untracked files, and loads sanitized,
  size-capped plain-text unified diffs with a truncation notice. Refresh reloads the list.
  Worktree comparisons use the recorded base commit; Local comparisons use `HEAD` and offer
  none of the Git actions.
- Commit accepts an editable multi-line message, and discard requires confirmation. Both
  validate the registered worktree. Active or archived threads refuse Git actions.
- Merge targets the thread's recorded base branch. An unknown base branch, dirty project
  checkout, another checked-out branch or an ongoing merge/rebase refuses it. A conflict is
  aborted and leaves the checkout untouched.
- Push and Open pull request are separate one-time jobs bound to the thread, branch and head.
  Stale or replayed approvals run neither job. Each checks for an existing effect, push is never
  forced, and neither job blocks the supervisor or UI thread.
- The same run appears in the thread and in Runs. Approvals and answers in either view
  update that run and appear in both views.
- Automated checks use fake clients, never real `claude`, `codex`, `gh` or the network. All
  labels, states and errors are present in English, Brazilian Portuguese and Spanish.
