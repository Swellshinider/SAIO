# Desktop app

## Intent

Let a solo developer open a project folder, keep its tasks, configure how AI agents work
on it, and run a workflow on a task with the native clients they already use. The data is
real and local.

## Launch

- `saio` restores the last project list and selection. An empty list offers **Add project**.
  `saio <path>` opens just that folder. `saio --version` / `-V` prints the version and short commit
  SHA, and `saio --help` / `-h` prints usage. On Windows release builds, SAIO runs as a GUI
  subsystem app (no console window on Start Menu launch) and attaches to the parent terminal only
  when CLI output or startup errors print.
- A folder without `.saio/` shows setup. Creating the project writes `.saio/` with the
  database, a lock file and a `.gitignore` containing `*`.
- Each project open in another process appears locked. Its entry offers retry and can be
  removed from the sidebar. The lock stays held until the project's workers finish.
- The custom integrated title bar shows the sidebar toggle, context breadcrumb, global Command
  Palette trigger (`Ctrl+K` / `Cmd+K`), live Fleet Status badge when runs are active or
  waiting for attention, and — when a newer GitHub Release is available, downloading, or ready —
  a compact VS Code-style **Update** pill button whose hover card displays the SAIO emblem,
  current and latest version/SHA, release date, **Release Notes** button, and download/restart
  action ([ADR-0021](../adr/0021-packaging-distribution-and-auto-update.md)). Theme and language are no longer in the title bar: they are under
  Appearance in [App Settings](#app-settings). The window title follows the selected open
  project.
- Use **Add project** (in the sidebar footer, welcome screen, or Command Palette) to open a folder
  through the native OS folder dialog without blocking the UI thread; opening, retrying, and
  creating projects run in the background with a non-blocking progress indicator, and recent
  project existence checks are cached off the UI thread.
  The sidebar is chat-first ([ADR-0020](../adr/0020-sidebar-recents-and-local-search.md)). It
  opens with a compact `SAIO` header holding **Filter** and **Search** triggers (`Ctrl+Shift+F` /
  `Cmd+Shift+F`), followed by global **New conversation**, **Add project** and **Inbox** navigation,
  an expandable **Projects** list (only the selected project starts expanded while other projects
  stay collapsed with `>` chevrons and live status dots; expanding a project reveals its
  conversations right below it, and each project's `⋯` menu — tooltip **Project options** — opens
  **Tasks**, **Runs**, **Project settings**, **New conversation** and **Close project**), and a
  collapsible **Recents** section below (`Registry.recents_collapsed` persisted per user) with a
  live status dot on the right. The English text says "conversation" for
  what the code calls a thread. **Filter** scopes Recents to all open projects (default) or the
  selected project and filters by `All`, `Active`, `Needs attention`, `Guided` or `Archived`. Inline
  sidebar search filters projects and searches conversations (including archived threads and
  sanitized message snippets) via cached local SQLite queries, with **See all** / **Show older**
  pagination. A pinned footer holds **Settings** (the global [App Settings](#app-settings)). The project settings hold Agents, Workflows and Limits and tools.
  Selecting a different project leaves its runs, threads and screen state in place.
  Closing a project removes it from the saved list and keeps it in the recent list for setup.
- The sidebar folds to a narrow icon rail (`56` points) with the toggle in the title bar or
  `Ctrl+B` / `Cmd+B` (labels become tooltips), or drag its handle to resize it between 200 and
  420 points. Whether it is folded, how wide it is, and whether **Recents** is collapsed — along
  with the Runs right-hand inspector panel state (`Ctrl+\` / `Cmd+\`) — are kept per user, with the
  recent projects, theme and language. The rail has Inbox, Search, a project switcher, the open
  project's New conversation, Tasks and Runs, and a pinned **Settings** button that opens App
  Settings. The rail has no project-settings button: use the `⋯` menu or the command palette.
- Screens share one visual language (`src/theme.rs`, built on GPUI + `gpui-component` and Lucide
  SVG icons): calm charcoal/alabaster neutral surfaces in custom SAIO Dark and SAIO Light themes,
  neutral pill selections, quiet hairline borders, one soft cobalt accent, centered reading
  columns (780 points for the agent stream; running prose stays at most 720 points wide), and
  consistent button ordering everywhere (secondary, then primary; destructive actions apart).

## Setup

1. Enter the project name (the folder name by default) and an optional description.
2. Optionally choose another project, from those opened on this machine, and the
   settings to copy: agents, workflows, budget and tool policy. Workflows require agents.
   Providers are app-wide, so there is nothing to copy for them.
3. Create the project. It opens at once.

Unselected settings start with defaults. A project that does not copy agents also starts
with three default agents (Planner, Builder, Reviewer, all on Claude Code) and two workflows,
"Plan, build, review" and "Guided: plan, approve, build, review", that use them, described in the
[runner](runner.md#default-workflow). They are ordinary records that can be edited or disabled,
and they exist only in projects created after this was added. An invalid combination or a
missing source shows an error and creates nothing. Tasks and credentials are never copied. The copy has its own ID and folder and changes independently of its source.

## Workspace

- **Skills.** A dedicated global workspace (`GlobalView::Skills`, linked from the sidebar, icon
  rail and Command Palette) managing app-wide reusable instructions (`<config_dir>/saio.db`,
  [ADR-0023](../adr/0023-global-agent-skills.md)). Features a visual **Token footprint** dashboard
  with a proportional stacked bar, configurable soft token budget, per-role/agent impact simulator,
  search/filter/sort controls, per-card token weight meters, a split editor with real-time token
  metering and safe Markdown preview, optional starter templates, and portable `SKILL.md`
  import/export. Agent profiles (Settings → Agents) display combined prompt token overhead and let
  the operator assign or opt out of global skills; conversations expose a quick **Skills** override
  menu in the composer and list active skills with token weights in the Inspector.
- **Inbox.** A cross-project feed aggregating pending run and thread approvals, unanswered agent
  questions, recoverable interrupted sessions, and recent or archived threads and runs across all
  open workspaces, with category filters (`All`, `Needs attention`, `Active`, `Recent`, `Archived`),
  a search input (matching titles, runs and message snippets), a project scope picker, inline
  **Restore** for archived conversations, and direct jump to each thread or run.
- **Global Command Palette (`Ctrl+K` / `Cmd+K`).** Searches commands, open/recent projects, and
  (via cached local SQLite search) conversations (including archived threads and message snippets),
  tasks and runs across all open workspaces, jumping directly to the matched conversation, task
  drawer or run.
- **Conversations (New conversation).** The main workspace view, which the code calls Threads &
  Chat: a centered composer with three modes, **Chat**, **Workflow** and **Guided**. **Chat** mode (choose an agent profile, optional model override, permission mode
  `Read-only` / `Ask` / `Auto`, and workspace `Worktree` / `Local` with local checkout warning,
  optionally pre-filled and linked from an existing task with editable title, description and
  acceptance criteria)
  **Workflow** mode (type a prompt to create a new task and start a workflow, or pick an
  existing task and workflow, opening a linked thread with an embedded live run card),
  **Guided** mode (pick a guided workflow with a one-line stage preview and an optional first
  message, opening a conversation
  that follows it), alongside shortcuts to recent conversations, recent runs and open
  tasks. Opening a thread shows an editable title, **Find in conversation** (`Ctrl+F` / `Cmd+F`,
  with match counts, `Prev`/`Next` navigation and highlighted matching cards), **Copy transcript**
  (sanitized, redacted Markdown copied to the clipboard), centered 780px sanitized stream
  (operator messages, streaming agent messages and collapsible reasoning formatted with SAIO's safe
  Markdown subset — headings, lists, tables, inline code and fenced code blocks with Copy, and no
  HTML, images or clickable links per [ADR-0019](../adr/0019-safe-markdown-rendering.md) — plus
  plain-text tool calls, file diffs,
  one-time inline approvals with policy denial reasons, live embedded workflow run cards synced
  with Runs for status, approvals, agent questions, cancel and resume, errors, turn usage and budget-limit
  extension), an anchored bottom composer with Send/Queue/Stop, `Ctrl+Enter` (`Cmd+Enter` on macOS)
  submission, `@file` workspace file attachments (inline `@` autocomplete or the **Attach** toolbar
  button, up to 8 bounded, redacted UTF-8 files per turn shown as removable chips in the composer
  and read-only chips on messages and queued follow-ups), a persisted FIFO queued-messages
  panel above the composer (up to 10 sanitized plain-text follow-up messages with inline Edit,
  Remove, Clear and manual Send next, auto-dispatching after a clean turn and pausing on Stop,
  failure, budget exhaustion or restart) and a **Run workflow** menu (reusing the
  thread's linked task or creating one from the draft or thread title), and a collapsible
  right-hand Inspector showing conversation metadata, guided workflow stage progress when active,
  any linked task with a jump to Tasks, and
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
  with the worktree in place. Archived conversations remain readable and searchable from the
  sidebar `Archived` filter, Inbox `Archived` tab, and Command Palette, and can be restored via
  **Restore conversation** (`ThreadCommand::Unarchive`): a restored `Worktree` thread rebuilds its
  worktree from its preserved branch and checkpoint on the next message. An agent that changes its worktree's branch or `.git` file makes
  every later message and the archive fail with `worktree_failed`; the operator saves what they
  need from the folder, deletes it and tries again, and the branch is kept. Threads run on the
  native `claude` and `codex` clients. A client build that has not been verified is refused with
  `session_unverified`, and the thread then makes no worktree.
  - **Guided conversations.** A conversation can follow a workflow whose nodes are only Agent and
    HumanApproval nodes in one linear chain: the first node is an Agent, not a gate, and there is
    no rework edge. Start one with the **Guided** chip of the New conversation composer (a
    workflow picker and an optional first message), or with **Follow workflow** in the reply dock
    of an open conversation, which uses the drafted reply as an optional first message. The
    dock menu is disabled during a turn or when no workflow qualifies, and hidden while a guide is
    running, waiting or paused. Any other workflow is refused with `flow_not_guided`, and a
    second guide on a conversation with an active one is refused with `guide_active`
    (`guide_state` is the refusal for an action the guide's state does not allow). A guide is
    stored on the conversation (`Thread.guide`) as a snapshot of its stages with the current
    stage and a status (Running, Waiting, Paused, Done or Cancelled), and the thread supervisor
    runs it, not the runner. The same chat agent runs each stage as a turn in its native
    session. The stage text is the node's `brief`, or, when the brief is empty, the node
    profile's role and instructions, sent as text only after the optional first message, under a
    "Stage i/n: Title" header. The conversation's own profile, permission mode and budget stay in
    charge, and only the operator's own text is stored as a message. Each stage and gate appears
    inline as a stage card ("Stage i/n · Title", a status chip, and any optional gate brief note),
    and the conversation Inspector lists all stages with their progress. After a clean turn the next
    stage is sent. A gate waits for **Approve** on its card, and the operator can keep chatting
    meanwhile; if the next stage cannot be sent, the guide stays waiting. Stop, interrupt, a
    budget limit or a failure pauses a running guide, and so does reopening the project. The
    paused card offers **Continue** and **Cancel**. **Cancel** is refused (`guide_state`, and
    disabled on the card) while a turn is active, and returns the conversation to a normal chat.
    If queued messages exist after a clean stage, the guide advances and pauses so the queue
    runs, unless that was the last stage, which ends the guide as Done. After Done or Cancelled
    a conversation can start another guide. Guided mode creates no task, run, per-stage worktree
    or per-stage branch: it works in the conversation's own location (Worktree or Local).
  - **Run results in chat.** When a conversation hosts a multi-agent run card, the next chat turn
    carries a bounded, redacted block of that run's results (flow and status, the failure cause,
    the plan summary and up to 10 items, the worker summaries and up to 20 changed paths, the
    review verdict and up to 10 findings, and other reports as one short line). It covers runs
    that finished since the last turn began, or all finished runs when the session is newly
    opened, newest first, at most 3 runs, 3,000 characters per run and 6,000 in all. It is
    wrapped as untrusted data and put before the operator's message, which is stored without it.
    Each run still going adds one status line. The run itself works as before.
- **Tasks.** A board with Open, In progress, Blocked and Done. Create and edit tasks in a
  slide-in detail/edit drawer with a title, description, acceptance criteria, priority and
  labels. Drag a card to another column with native GPUI drag-and-drop, or open the drawer and
  change its status, which is the keyboard path. The detail drawer lists linked conversations,
  offers **Start conversation** (opening the New conversation composer in Chat mode pre-filled with the task's title,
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
  fixes, from the same validation as the editor), a **Guided** badge when the workflow qualifies for
  guided conversations, its steps grouped by depth and the agents
  it uses, with Edit and Duplicate, plus **New guided** to start from a linear starter template and
  **New workflow** to start blank. Duplicate opens an unsaved copy in the editor. The editor
  draws the workflow on a canvas: each step is a card (its id, kind, agent, spawn policy and
  an issue marker) that can be dragged, and the dependencies are arrows. Drag from the dot on
  a card's right side to another card to make that card wait for it, click an arrow and press
  Delete (or use the right-click menu) to remove it, and add a step from the toolbar or the
  right-click menu, where each enabled agent and each other kind is one entry. The canvas
  pans, zooms (Ctrl+scroll), fits the view and lays the steps out again. The arrows on a
  cycle are drawn red, and the step the cycle starts at gets the red border. Rework edges are
  dashed arcs and are edited in the side panel. Clicking a card opens its form in a side
  panel — including the **Stage brief** field for `Agent` and `HumanApproval` steps — and with
  nothing selected the panel shows the issues, live **Guided conversations** eligibility (with the
  ordered stage preview or the exact reason the workflow is orchestrated-only), a list of the steps
  (a button each, so the steps can be reached from the keyboard), the name and description, the
  settings and the rework edges. A step's form also moves it earlier or later in the list: the
  position on the canvas does not matter to a run, but the order does, since the earlier of
  several ready steps starts first when the agent limit is reached. Issues update as the operator
  edits. Errors block saving, warnings do not. The card positions are saved with the
  workflow without a new version, and a workflow saved before they existed is laid out
  automatically. Copy as Mermaid puts the flow on the clipboard as a flowchart.
- **Limits and tools.** The budget and the tool policy (network mode, allowed hosts,
  denied paths and commands, escalation) and the project's custom tools. A tool has a name,
  a description, one plain command and an enabled switch. Add a blank tool or one of the
  examples (`cargo test`, `cargo clippy`, `cargo fmt --check`, `git status`, `git diff`,
  `pnpm test`, `pnpm lint`), edit it, switch it off or delete it, and Save checks it with the
  rest of the policy. A tool is assigned to an agent with a checkbox under the agent's
  permissions, and the agent's detail lists its tools. A tool an agent still lists cannot be
  deleted.

## App Settings

A global screen, opened from **Settings** in the sidebar footer and from the command palette. It
does not depend on the selected project.

- **Appearance.** The theme (`System` / `Light` / `Dark`) and the language (`English`,
  `Português (Brasil)`, `Español`), both persisted per user. They moved here from the title bar.
- **Updates.** Shows the current SAIO version and short commit SHA with a live status badge,
  per-user checkboxes for **Check for updates on startup** (enabled by default) and **Show release
  notes after an update** (enabled by default), manual **Check for updates**, **Release Notes**,
  and download/restart actions ([ADR-0021](../adr/0021-packaging-distribution-and-auto-update.md)).
  Opening **Release Notes** (from App Settings, the Update hover card, the Command Palette, or
  automatically once after an upgrade) renders the sanitized release body in SAIO's safe Markdown
  renderer alongside the post-update display checkbox and update actions. Restarting to apply a
  staged update runs through SAIO's close confirmation guard so active runs or turns finish or are
  confirmed before `.saio/lock` is released.
- **Providers.** Enable the providers once for every project. The enabled flag and the client
  check result and version are stored in the app database `<config_dir>/saio.db` (the same
  `Store` type as a project database, opened by `project::app_db_path()`). Switching a
  native client on runs the Test, which checks that the client answers `--version`. API
  providers are never contacted and stay "not checked". Provider records in an older project
  database are ignored, so each provider is enabled again once. The recovery profiles
  (per user, see [Recovery](runner.md#recovery)) are set up here too. A project that holds the
  recovery home, or sits inside it, is only detected when a run starts, and it then gets no
  recovery profile. SAIO never reads or stores provider credentials.

## Acceptance criteria

- Opening a project restores its tasks and settings exactly as left, after a restart.
- Projects can run workflows concurrently in one window. A second process on a held
  project shows it as locked and can retry after the holder closes it.
- Creating a project by copying keeps agent references in the copied workflows, skips
  tasks, and leaves source and copy independent.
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
Phase 4 delivered tasks and inline runs: **Start conversation** from an existing task pre-fills the
Chat composer with editable title, description and acceptance criteria while keeping `task_id`
linked; launching a workflow from an open thread composer, the Workflow launcher, or the task
drawer atomically attaches a live `RunCard` (`src/ui/run_card.rs`) synced with Runs for status,
approvals (with plan/report previews), agent questions, cancel and resume.
The chat-first update then moved Tasks and Runs out of the sidebar tree and added the global
[App Settings](#app-settings) with app-wide providers
([ADR-0017](../adr/0017-app-wide-providers.md)), guided conversations and run results in chat
context ([ADR-0018](../adr/0018-chat-first-guided-workflows.md)).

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
- Enabling a provider once in App Settings makes it available in every project, and an old
  per-project provider record changes nothing. Copy-from has no Providers section. Theme and
  language are set in App Settings and are not in the title bar.
- The sidebar lists conversations per project. Tasks and Runs open from the project's `⋯` menu
  and the command palette.
- A conversation follows only a linear Agent and HumanApproval workflow that starts with an
  Agent (`flow_not_guided` otherwise). Stages run as turns of the same chat agent under its own
  profile, mode and budget, a gate waits for Approve, and Stop, failure, a budget limit or a
  restart pauses a running guide until Continue or Cancel. Cancel is refused while a turn is
  active, a last stage that ends cleanly with queued messages ends the guide as Done, and a
  new guide can start after Done or Cancelled. No task, run, worktree or branch is made per stage.
- The turn after a hosted run carries its bounded, redacted results as untrusted data, within the
  caps above, only for runs finished since the last turn (or the newest ones in a new session),
  and each run in progress adds one status line. The stored message stays the operator's own.
- Automated checks use fake clients, never real `claude`, `codex`, `gh` or the network. All
  labels, states and errors are present in English, Brazilian Portuguese and Spanish.
