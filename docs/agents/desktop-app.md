# Desktop app

## Intent

Let a solo developer open a project folder, keep its tasks, configure how AI agents work
on it, and run a workflow on a task with the native clients they already use. The data is
real and local.

Conversations, including run results in chat, are specified in
[Conversations](conversations.md), and runs in the [workflow runner](runner.md).

## Launch

- `saio` restores the last project list and selection. An empty list offers **Add project**.
  `saio <path>` opens just that folder.
  - `saio --version` / `-V` prints the version and short commit SHA, and `saio --help` / `-h`
    prints usage.
  - On Windows release builds, SAIO runs as a GUI subsystem app (no console window on Start Menu
    launch) and attaches to the parent terminal only when CLI output or startup errors print.
- A folder without `.saio/` shows setup. Creating the project writes `.saio/` with the
  database, a lock file and a `.gitignore` containing `*`.
- Each project open in another process appears locked. Its entry offers retry and can be
  removed from the sidebar. The lock stays held until the project's workers finish.
- Use **Add project** (in the sidebar footer, welcome screen, or Command Palette) to open a folder
  through the native OS folder dialog without blocking the UI thread; opening, retrying, and
  creating projects run in the background with a non-blocking progress indicator, and recent
  project existence checks are cached off the UI thread.

## Shell and navigation

- The custom integrated title bar shows the SAIO logo, context breadcrumb, global Command
  Palette trigger (`Ctrl+K` / `Cmd+K`), a Fleet Status badge when work
  waits for attention, and — when a newer GitHub Release is available, downloading, or ready —
  a compact VS Code-style **Update** pill button whose hover card displays the SAIO emblem,
  current and latest version/SHA, release date, **Release Notes** button, and download/restart
  action ([auto-updates](../security.md#auto-updates-and-packaged-releases)). Theme and
  language are under Appearance in [App Settings](#app-settings). The window title follows the selected open
  project. While the window is not focused, SAIO asks the system to flag it when something
  newly waits for the developer, or a conversation or run stops executing (Wayland has no such
  request).
- The sidebar is chat-first ([shell and navigation](../architecture.md#shell-and-navigation)).
  - It opens with a compact `SAIO` header holding **Filter** and **Search** triggers
    (`Ctrl+Shift+F` / `Cmd+Shift+F`), followed by global **New conversation**, **Add project**,
    **Inbox**, **Agents** (hosting Agents, Roles, Skills and Instructions) and **Workflows**
    navigation, an expandable **Projects** list (only the selected project starts expanded while
    other projects stay collapsed with `>` chevrons and live status dots; expanding a project
    reveals its conversations right below it, each open project row shows a subtle status indicator
    with a tooltip whenever per-project task automation is active or paused (clicking it opens
    **Automations**), and each project's `⋯` menu — tooltip **Project
    options** — opens **Tasks**, **Automations**, **Project settings**, **New conversation** and **Close
    project**), and a collapsible **Recents** section below (`Registry.recents_collapsed`
    persisted per user) with a live status dot on the right.
  - The English text says "conversation" for what the code calls a thread.
  - **Filter** scopes Recents to all open projects (default) or the selected project and filters
    by `All`, `Active`, `Needs attention` or `Archived`.
  - Inline sidebar search filters projects and searches conversations (including archived
    threads and sanitized message snippets) via cached local SQLite queries, with **See all** /
    **Show older** pagination.
  - A pinned footer holds **Settings** (the global [App Settings](#app-settings)). The project
    settings hold **Limits and tools** and **Memory**.
  - Selecting a different project leaves its runs, threads and screen state in place. Closing a
    project removes it from the saved list and keeps it in the recent list for setup.
- The sidebar folds to a narrow icon rail (`56` points) with the **Collapse sidebar** button above
  the **Settings** footer divider, or with `Ctrl+B` / `Cmd+B` (labels become tooltips). The button
  shows the shortcut, and so does the tooltip of the rail's expand button.
  - Drag its handle to resize it between 200 and 420 points.
  - Whether it is folded, how wide it is, and whether **Recents** is collapsed — along with the
    conversation Inspector's open state and width (`Ctrl+\` / `Cmd+\`) — are kept per user, with the
    recent projects, theme and language.
  - The rail mirrors the expanded sidebar in the same order: Search, New conversation, **Add
    project**, Inbox, Agents and Workflows, then a project switcher and a pinned **Settings**
    button that opens App Settings. The switcher menu lists the projects and, for the open one,
    **Tasks**, **Automations** and **Project settings**. The expand button sits above the **Settings**
    divider.
- Screens share one visual language (`src/theme.rs`, built on GPUI + `gpui-component` and Lucide
  SVG icons): calm charcoal/alabaster neutral surfaces in custom SAIO Dark and SAIO Light themes,
  neutral pill selections, quiet hairline borders, one soft cobalt accent, centered reading
  columns (780 points for the agent stream; running prose stays at most 720 points wide), and
  consistent button ordering everywhere (secondary, then primary; destructive actions apart).

## Setup

1. Enter the project name (the folder name by default) and an optional description.
2. Optionally choose another project, from those opened on this machine, and the project
   settings to copy: **Budget limits** and **Tool policy**. Providers, roles, agents, workflows,
   skills and instructions are app-wide, so there is nothing to copy for them.
3. When **Codex** or **Antigravity** is the preferred enabled native client in App Settings and
   tool policy is not copied, setup displays an informational notice and an unchecked opt-in
   checkbox to clear the starter **Denied paths** list for workflow runs while keeping **Denied
   commands** and disabled network.
4. Create the project. It opens at once.

Unselected settings start with defaults. An invalid combination or a missing source shows an
error and creates nothing. Tasks and credentials are never copied. The copy has its own ID and
folder and changes independently of its source.

## Workspace

### Agents hub

A dedicated global workspace (`GlobalView::AgentsHub`, linked from **Agents** in the sidebar,
icon rail and Command Palette) organizing app-wide agent configuration (`<config_dir>/saio.db`)
into four tabs: **Agents**, **Roles**, **Skills** and **Instructions**.

#### Roles

A global catalog of user-defined roles stored in `<config_dir>/saio.db` (`kind = "role"`). On
first install, SAIO seeds editable roles (`planner`, `worker`, `reviewer`, `explorer`,
`orchestrator`, `test agent`). Role names are lowercase as you type and when saved. Opening
the app store lowercases saved names and trims any Unicode expansion to the name limit.
Roles that become the same name keep it in
this order: the one already lowercase, then the lowest id. The others get `-2`, `-3`, and so on.
References in agents, skills and instructions follow the exact name they carry, else the
lowercase name. Each role card shows its name, description and active usage count across agent profiles, skills
and instructions. The description is for the operator's reference. Renaming a role atomically
updates matching agent roles and instruction presets, along with role references in skills and
instructions. Deleting a role asks for confirmation in a modal dialog (`confirm::dialog`).

#### Skills

Managed in **Agents → Skills** (`<config_dir>/saio.db`, see
[agent skills](../architecture.md#agent-skills)).

Features a visual **Token footprint** dashboard with a proportional stacked bar, configurable
soft token budget, per-role/agent impact simulator, search/filter/sort controls, per-card token
weight meters, a split editor with real-time token metering and safe Markdown preview, optional
starter templates, and portable `SKILL.md` import/export.

Agent profiles (**Agents → Agents**) display combined prompt token overhead, which counts the
fixed runtime text of the agent prompt (with the question rules when the profile may ask, and
without the project memory note), the profile's instructions and its skills, and let the operator
assign or opt out of global skills; conversations add skills through `/` autocomplete in the
composer and list active skills with token weights in the Inspector. A selected skill's tooltip
shows its description for mouse and keyboard navigation.

#### Instructions

Managed in **Agents → Instructions**, with search, activation/state filters,
create/edit/duplicate actions, enable/disable and confirmed deletion. Each entry has a name,
optional description, Markdown content, activation and priority, with live token estimates and
safe preview. Profiles can assign or exclude instructions; composers toggle per-conversation
overrides through `/` autocomplete, with explicit enabled/disabled states. The Inspector lists
effective instructions, their source and token subtotal separately from Skills. Runtime
permissions bound all guidance, and the order of precedence is in
[agent instructions](../architecture.md#agent-instructions).

![Conversation with active instructions and a changed verification marker](../images/instructions.png)

### Inbox

A cross-project feed aggregating pending run and thread approvals, unanswered agent questions,
blocked run steps, dismissible refused workflow start notices, and recent or archived threads
and runs across all open
workspaces, with category filters (`All`, `Needs attention`, `Active`, `Recent`, `Archived`), a
search input (matching titles, runs and message snippets), a project scope picker, inline
**Restore** for archived conversations, and direct jump to each thread or run.

Refused workflow starts also stay visible as a dismissible danger banner on the New conversation
→ Workflow launcher, open conversations, Automations, and Tasks until dismissed or resolved,
naming the step, agent, and permission field when a client cannot enforce a permission.

The **All** filter also shows open tasks from the selected project scope. The search input
filters their titles and descriptions. Selecting a task opens New conversation with its content
pre-filled and the task linked.

### Command palette

**`Ctrl+K` / `Cmd+K`.** Searches commands, open/recent projects, and (via cached local SQLite
search) conversations (including archived threads and message snippets), tasks and runs across
all open workspaces, jumping directly to the matched conversation, task drawer or run.

### Conversations

**New conversation** opens the main view, specified in [Conversations](conversations.md).

### Tasks

A board with Open, In progress, Blocked and Done. A search field narrows it by title or label,
and a filter by priority. Create and edit tasks in a slide-in detail/edit drawer with a title,
description, acceptance criteria, priority and labels.

Drag a card to another column with native GPUI drag-and-drop, or open the drawer and change its
status, which is the keyboard path.

The detail drawer lists linked conversations, offers **Start conversation** (opening the New
conversation composer in Chat mode pre-filled with the task's title, description and acceptance
criteria ready to edit before sending) and **Run**. Delete asks for confirmation.

The drawer's **Run** button starts a run of the chosen workflow (a chooser when several can
start) on that task and opens its conversation with a live run card, or the Automations screen
when no agent is enabled to hold one. It is disabled, with the reason
next to it, when no workflow can start, a run is active or starting, the task is done, or there
is no runner. The task board refreshes when a run changes, because the engine moves the task to
In progress or Blocked.

### Agents

Global profiles managed under **Agents → Agents** (`<config_dir>/saio.db`), with role (chosen
from the global Roles catalog), provider, model (selected strictly from a combobox of available
catalog models for the chosen provider), reasoning effort (when supported by the selected model,
defaulting to the client's default and otherwise offering the model's supported effort levels),
optional fallback model checkboxes, instructions, permissions and limits, listed as cards.
Switching providers automatically updates the selected model to the first available model for
that provider, adjusts or resets effort to match the new model's capabilities, and filters
fallbacks accordingly.
The editor and read-only detail place **Identity** and **Model policy** in equal-height
columns in a wide window and stack them in a narrow window. Below them, full-width sections
show **Permissions** with its limits, **Custom instructions**, **Instructions** with the
reusable assignments and total prompt token estimate, **Global skills**, and **Output schema**.
The estimate includes profile instructions, reusable instructions, and skills. Its pill and
bar compare that total with the configured reference context window. Each reusable instruction
and skill shows its own token estimate beside its name. The description is for the operator's
reference. Saving a change creates a version, and the detail view lists versions below the
profile. A profile can be disabled, duplicated, or deleted (from the detail header or the card's
hover delete button, always through a confirmation modal that warns if any workflow references
the agent; past and active runs keep their own snapshots).
When editing or duplicating a profile with an instruction preset that differs from its role
name, that preset text appears at the top of **Custom instructions**. The editor saves the
selected role name as the preset. Opening the app store moves every such preset into the
profile's custom instructions the same way and sets the preset to the role name.

**Output schema** offers **Free text** and the structured reports `PlanReport.v1`,
`WorkerReport.v1`, `ReviewReport.v1` and `DecisionReport.v1`. If a profile has a different
stored schema, it is also available while editing that profile. The info button beside the
heading explains when a workflow needs structured output. See
[Reports](runner.md#reports) for workflow requirements.

On first install, SAIO seeds three starter global agents (Planner, Builder, Reviewer) and a
starter workflow ("Plan, build, review"), described in the [runner](runner.md#default-workflow).
They are ordinary records that can be edited or disabled.

Besides the file, shell and network switches, the permissions hold **Git read** and, for
each of **Git commit**, **Git push** and **Open pull request**, **Manual** (only the operator
does it) or **Autonomous** (the agent may do it itself), **Shell with best-effort rules** (a
guarded shell), **Load my client configuration** (refused for Antigravity and local servers) and **Extra writable folders (Codex)**, one
absolute folder per line. Turning the shell on also turns on file deletion and **Shell with best-effort rules**, and turning
it off turns those rules off, and file deletion for an agent that cannot write.
What each one does is in [Agent execution](agent-execution.md#permissions) and
[Interactive sessions](../security/sessions.md#permission-modes-and-the-effect-gate).

Leave **Maximum turns**, **Maximum runtime (seconds)**, **Maximum tool calls** or **Maximum
questions per step** empty to make that limit unlimited. Enter `0` for **Maximum questions per
step** to disable questions. The turn, runtime and tool call limits require positive numbers
when set. **Maximum parallel instances** always requires a positive number. The first stepper
click on an empty limit fills in a starting value.

### Workflows

A global workspace (`GlobalView::Workflows`, linked from **Workflows** in the sidebar, icon rail
and Command Palette) storing workflow definitions in `<config_dir>/saio.db`. Cards show each
workflow's status (Ready, Has warnings, Needs fixes, from the same validation as the editor), its
steps grouped by depth and the global agents it uses. Clicking a card opens it in the editor.
While the pointer is over a card it shows **Duplicate**, which opens an unsaved copy in the
editor, and a red trash button, which asks in a confirmation modal before deleting the workflow
from `saio.db`. **New workflow** opens a menu to start from a **Blank workflow** or a template
(**Plan, build & review**, **Conditional routing (Agent A / Agent B)**, or **Build, open and merge a pull request**, built in `src/defaults.rs`). Past runs keep their own copy of the
definition, so deleting a workflow leaves
them unchanged, and the starter workflow is seeded only once, so deleting every workflow does not
bring it back.

The editor draws the workflow on a canvas where each step kind has a distinct GPU vector shape,
Lucide icon and semantic color accent:

- **Agent** steps are elevated cards colored by profile role (sky for Planner, emerald for
  Reviewer, violet for Orchestrator, cyan for Explorer, green for Test agent, cobalt for Worker),
  displaying spawn summaries when running multiple or dynamic instances and an **Instructions**
  badge when step instructions are set.
- **Condition (IF)** and **Orchestrator decision** steps are diamonds (violet / indigo).
- **Human approval** steps are amber octagonal gates with an inset dashed border.
- **Split plan** (`DynamicFanout`) and **Loop** steps are hexagons (teal / fuchsia).
- **Integration** steps, and the **Join** steps of saved workflows, are compact stadium pills
  (sky / slate).
- **Task Picker** steps are pink technical cards with no input dot.
- **File** steps are emerald document shapes with a folded top-right corner.
- **Transform** steps are teal parallelograms.
- **Run tests**, **Command**, **Source control**, **GitHub**, **HTTP request** and
  **Discord webhook** steps are technical cards with a top color bar and contextual summary
  (monospace for commands and tests).

Hit-testing follows each node's geometric silhouette, so clicks outside diamond or hexagon corners
pass through to the canvas. Dependencies paint as cubic Bézier curves tinted by branch tone or
source color, with midpoint pills on **Condition (IF)** branches and key data handoffs (`Plan`,
`1 per item`, `Branch`). Drag from the dot on a node's right edge to another node to connect
them. A **Condition (IF)** with two ways out and a **Loop** have a second dot on the bottom edge:
right and below are the first and second ways out of the condition (**Yes** and **Else**), and
**For each item** and **After** of the loop. An unconnected port shows its name. A condition with
another number of ways out has one port, which binds an unassigned way out or appends one in AI
decision mode. A condition port dropped on an earlier step creates a bounded way back to fix, and a
dashed arc leads from the last repeated steps back to their loop. Connecting fills in the list of a
loop and the question of a condition when they are still empty. Click an arrow and press Delete
(or use the right-click menu) to remove it. Click **Add step** in the toolbar to open a searchable
catalog popover with one line about each step kind (excluding the internal
`OrchestratorDecision` kind and `Join`, which the step **Type** list leaves out unless selected), or use the
right-click menu with the same groups. A new **Agent**
step has no profile until one is chosen in its form. The undo and redo buttons, `Ctrl+Z` and
`Ctrl+Y` or `Ctrl+Shift+Z` go through the last 100 changes of steps, connections, positions and
settings, where a drag or a burst of typing is one change; a save keeps them, and a focused text
field undoes its own text instead. `Tab` and
`Shift+Tab` cycle selection across nodes.

`Shift+click` or `Ctrl+click` (`Cmd+click`) adds a card to the selection or takes it out, and
`Shift+drag` on the background draws a box that adds every card it touches; a plain drag on the
background pans. Dragging a selected card moves the whole group, `Delete` or `Backspace` removes
it, and `Escape` clears the selection. While more than one card is selected, the side panel shows
their number with **Copy** and **Delete**, and a card's right-click menu acts on the group.
`Ctrl+C` and `Ctrl+V` (`Cmd+C` and `Cmd+V`) on the canvas, **Copy** in a card's menu and **Paste**
in the canvas menu copy steps into this or another workflow, as they were when copied; a focused
text field copies and pastes its own text instead. Pasted steps are selected and take names of
their own, such as `plan-2`. Connections, ways back to fix, loop and condition targets and
references between them follow those names. Dependencies on steps that were not copied are
dropped and targets pointing at them are left empty, while text that reads such a step keeps its
name as written. In a run, a step that does not exist reads as empty, and a loop that repeats steps
stops when its list reads one. A group move, a group delete
and a paste are one undo step each. A keyboard paste lands 32 units beside the copied positions,
further with each paste; when the copies would not fit in view there, the copies land centred on the
canvas, stepping past earlier ones. The canvas takes the keyboard when the editor appears, on
opening a workflow or returning to the screen, unless a text field holds it.

Auto layout centers each stage column horizontally and
vertically using each node's shape dimensions. The canvas pans, zooms (Ctrl+scroll) and fits the
view. Cycle arrows paint red, and the node starting the cycle receives a red border. Flow-level
ways back to fix and ancestor-targeting **Condition (IF)** branches paint as top-anchored dashed arcs
with loop badges.

The side panel (`src/ui/workflows/inspector_tabs.rs`) keeps a header and a tab bar in place and
scrolls only the body of the open tab. The chosen tab stays across selections, undo, redo and
renames; a step without it shows **Configure**. A dot on a tab marks an error or warning about a
field there, and clicking an issue selects its step and opens that tab, or the workflow tab that
holds the field. A field's explanation is behind the information icon beside its label, shown on
hover or press (`Enter` and `Space` too). Warnings, errors, the reasons a control is disabled, and
what a step sends out of the machine or overwrites stay in view.

With nothing selected, the validation issues (warnings alone folded, the list capped in height)
are above the tabs **General** (name, description, mode), **Limits** (**Budget (USD)**, maximum
concurrency, maximum ways back, default on failure), **Rework** (the ways back to fix, including
click-to-select summaries of those configured on **Condition (IF)** branches) and, for a saved
workflow, **Versions**.

With one step selected, the header has the way back to the workflow, the step's kind (which
changes it), its name, and a `⋯` menu with **Move earlier**, **Move later**, **Copy** and **Remove
step**. Its tabs are:

- **Configure**: the fields of the kind, listed below. A kind without any says what it does.
- **Data**: what the step **Receives** (the task prompt for steps that run an agent, upstream
  outputs, the item of the loop that repeats it, instructions when configured, incoming feedback
  to fix and worktree isolation), what it **Hands on**, with a chip for each output and its type,
  what a person can answer to a **Human approval**, and **Created files** for a **File** step and
  for an agent of a project without Git, or when already set.
- **Execution**: **Timeout (seconds)**, **On failure** and **Retries** for steps that run work
  (**Command** and **GitHub** steps have the timeout only),
  **Force push**, **Ask for approval before this step** with its expiry, **If two agents changed
  the same lines**, **When to start** and the **Waits for** checkboxes. A **Task Picker** has no
  Execution tab.

Fields that accept `{{step.field}}` have an **Insert data** button
(`src/ui/workflows/data_picker.rs`) that lists the outputs of the upstream steps by name. Fields
where a run refuses [untrusted values](../security.md) list only trusted ones. The **Configure**
fields by kind:

- **Agent** steps configure the agent profile, **Instances** (**Single agent (1)**,
  **Parallel — one per plan item** or **Multiple fixed instances**; **Orchestrator decides** and
  **Conditional** only after an **Orchestrator decision** step or when already set), revealing **Min instances**, **Max instances** and **Concurrency cap** only
  when multiple or dynamic instances apply, and **Instructions for the agent** (direct development
  instructions supporting `{{step.field}}`, placed safely before earlier reports and the
  output schema whether or not a planner precedes the step). **Parallel — one per plan item**
  requires an upstream **Split plan** step (`per_item_without_fanout`), and connecting a split
  plan to an agent that runs once selects it.
- In **Execution**, a step with two or more connections that can start it has **When to start**
  (**All of them finish** or **The first one finishes**); the canvas marks the second. Integration steps and source
  control steps that commit have **If two agents changed the same lines** (**Ask me**, **An agent
  resolves and I review** or **An agent resolves and it goes on**, with the agent that resolves).
- **Condition (IF)** steps choose who answers. **A rule** asks one of the questions **Did the
  reviewer approve?**, **Did the tests pass?**, **What did the decision agent choose?** or
  **Compare some data**, which takes the data, a comparison that suits its type and a value, or a
  written expression. **An AI agent** uses a previous decision agent or an inline router agent
  profile with **Routing criteria**. **Ways out** edits each branch (**Name on the canvas**, **Go
  to**, and **Max times** for ancestor targets). Selecting a target keeps forward dependencies and
  ancestor ways back synchronized automatically.
- **Task Picker** steps choose the **Interval (seconds)**,
  and under **In this project** the settings of the project's task automation, which are saved at
  once and take no part in the workflow's undo or unsaved changes: **Active in this project**,
  **How to choose the task** with its agent and instructions, **Mark task Done when run succeeds**,
  **Pause if a run fails or waits for approval**, and, while active, the status with its countdown
  or pause reason and **Resume**. The switch turns on only for a saved workflow without errors
  whose active version in the project has the step, and says why otherwise. When the automation
  runs another workflow, a dialog asks before replacing it.
- **Loop** steps choose the list (**Repeat for each item of**), the **First step to repeat** and
  the **Most items accepted**.
- **GitHub** steps show only the fields their operation uses.
- **Split plan** (`DynamicFanout`), **Human approval**, **Integration**, **Join**, **Run
  tests** and **Source control** steps display only their own settings. **Human approval** sets
  when it expires.

**Move earlier** and **Move later** change the order of the list: the position on the canvas does not
matter to a run, but the order does, since the earlier of several ready steps starts first when
the agent limit is reached.

**Timeout (seconds)**, **CI timeout (minutes)** and the flow's **Budget (USD)** start empty,
which means no limit. The first stepper click on an empty field sets 1800 seconds, 30 minutes
or 10 dollars. The
[runner](runner.md#scheduling) also applies the agent profile's runtime limit when set.

A source control step's form (`src/ui/workflows/publish_panel.rs`) says that the work is always
committed and offers the checkboxes **Push**, **Open a pull request**, **Wait for CI**, **Merge the
pull request** and **Update the local base branch**. They map onto `sc_action`, `merge_pr`,
`wait_for_ci` and `update_base_branch`; ticking one ticks what it needs. A pull request needs the
push, updating the base branch needs the merge, and CI and the merge need a pull request of this
step or of an earlier one. A step whose work an earlier step publishes commits nothing when only
CI or the merge is ticked. **Merge method** shows with the merge, **CI poll interval (seconds)**
and **CI timeout (minutes)** with the CI wait, and **Force push** is in the **Execution** tab. A step
that commits takes optional instructions, with clickable examples, and then **Who writes the
text**. Every step that sends something offers **Ask for approval before** it and **Expires after
(hours, 0 = never)**.
The expiry is also offered on a human approval step and on any step set to **Ask for approval
before this step**.

Issues update as the operator edits and say what to do about each field. Errors block saving,
warnings do not. What `dynamic::check` refuses at the start of a run shows as a warning. The card positions
are saved with the workflow without a new version, and a workflow without saved positions is
laid out automatically. Copy as Mermaid puts the flow on the clipboard as a flowchart, matching each node's shape
(`{...}` diamonds for **Condition (IF)** and **Orchestrator decision**, `([...])` stadium pills
for **Join** and **Integration**, `{{...}}` hexagons for **Split plan** and **Loop**, and
`[/.../]` parallelograms for **Transform**) with branch labels on edges.

### Memory

The entries agents saved in `.saio/memory/` (see [Project memory](../architecture.md#project-memory)),
newest last, each with its id and a **Remove** button. The list is read again every two
seconds while the tab is open. A note says when **Give agents a project memory** is off in App
Settings. Entry text is shown as plain text.

### Limits and tools

The budget (with **Max concurrent agents**, 1 to 64, default 8, and **Max plan items**, 1 to
256, default 16; an empty cost, run, token or runtime maximum is no limit), the tool policy (network mode, allowed hosts, denied paths and commands,
escalation), a **Clients** group (**Codex features to keep on** and **Extra environment
variables for clients**, one name per line), a **Git** group (**Remote**, default `origin`,
**Run repository Git hooks** and **Sign commits**, both off by default) and the project's
custom tools. A tool has a name, a description, one plain command, a list of allowed global
agents (`Tool::agent_ids`, edited with checkboxes on the tool card) and an enabled switch. Add a
blank tool or one of the examples (`cargo test`, `cargo clippy`, `cargo fmt --check`, `git status`,
`git diff`, `pnpm test`, `pnpm lint`), edit it, assign global agents, switch it off or delete it,
and Save checks it with the rest of the policy.

## Screens

### Starting from the app

The app owns one `Runner` per open project, built on `RealBackend` for the project folder. The
backend is handed in when the app is made, so tests build the app on a fake and no test starts a
client. Dropping the runner (closing the app, or choosing Stop work and quit) shuts the
engine down. Agents stop, the run becomes `interrupted`, and checkpointed worktrees are kept for
[recovery](runner.md#recovery).

The runner sends its notices through a small forwarding thread, so the app can install a wake-up
(`Runner::on_notice`) that repaints the window whenever one is sent. The result of Resume, Retry
or Approve therefore shows at once, even when no run is live and no frame was coming.

`Runner::start(task, workflow)` returns at once. A worker thread opens its own `Store`
connection, calls `prepare` with the real `Vcs` (which may wait on Git for up to a minute)
and, on success, sends `Command::Begin` and a notice: `ThreadRunStarted` for a run with a
conversation (`operator` tells whether the operator asked for it), else `Started` for an
operator's start and `Changed` for a background one. A start that is queued sends `StartQueued`
or `QueueChanged` the same way. A refusal arrives as a
`Notice::Failed` carrying its code, or a `Notice::ClaimRefused` for a picker's claim. While a start prepares, `Runner::starting()` is true,
the screens show it and a second start is refused with `run_active`. A run that `prepare`
made is `queued` and already counts as active, so the project stays busy between the worker
and the engine. A start that panics reports `invalid_state` and clears its flag, and one that
finishes after the runner began to drop marks its run `interrupted` instead of beginning it. The
engine also checks inside its own transaction, when it resumes a run, that no other run is
active, because a start on another connection may have committed a queued run since the command
was sent.

### The Automations screen

Opened from the `⋯` menu (**Project options**, **Automations**) on the project's row in the
sidebar, from the rail, or from the command palette. It holds what starts work on its own and
lists the runs; a run is followed and controlled [in its conversation](#following-a-run).
**New trigger** sits in the header, and three sections follow.

- **Task automation.** One sentence says what the task automation does ("Every 5 min, picks the highest
  priority open task → Build"), with the status badge (`Stopped`, `Waiting · Xm`, `Picking task…`,
  `Running`, `Paused`), **Start** / **Resume** or **Pause**, **Check now** and **Configure**. With
  no workflow chosen the sentence asks for one, and **Start** and **Check now** are disabled. When
  the configured workflow is deleted, the sentence labels it as a deleted workflow, **Start** /
  **Resume** and **Check now** are disabled, and a warning directs the operator to **Configure** to
  choose another workflow. When
  paused (including on project reopen, run failure, cancellation, deleted workflow or pending
  approval), a warning says why, alongside any other recorded error; a pause caused by a pending
  approval clears automatically once the run resumes or succeeds. **Configure** opens the **Task
  automation** form:
  **Workflow**, **Interval (minutes)** (1 to 1440; a workflow with a **Task Picker** step shows
  the step's seconds instead), **How to choose the task** (**Highest priority (automatic)** or
  **Chosen by an AI agent** with an enabled **Picker agent** and optional **Picker instructions**),
  **Check immediately after a run succeeds**, **Mark task Done when run succeeds**, **Pause if a
  run fails or waits for approval**, **Save settings** and **Recent activity** (up to 8 checks).
- **Triggers.** One row for each local trigger: its name, a "When … → workflow" sentence, when it
  last fired, a switch, and a `⋯` menu with **Edit**, **Run now** and **Delete** (which asks).
  **New trigger** and **Edit** open one form. **When** takes a **Type** and its settings:
  **Schedule** (10 to 86400 seconds), **File watch** (a directory inside the project and a file
  pattern), **Task event**, **Git event** or **Flow completed** (a source workflow and its
  status). **Then** takes the **Workflow** and a **Name**, which is required. An enabled trigger
  cannot run a workflow that needs a task. A trigger referencing a deleted workflow labels it as a
  deleted workflow with a warning to edit it, and refuses to save until an existing workflow is
  chosen. **Run now** starts the workflow as a manual start,
  without the inputs a firing carries. Reopening a project with an enabled trigger pauses the
  triggers, and **Resume triggers** turns them back on.
- **Runs.** The queued starts, each with **Cancel** (which asks), then the newest 50 runs:
  title (the task, else the trigger's name, else the workflow) on one line, and status,
  origin (**Task automation**, **Trigger** or **Manual**) and start time under it. A click, or `Enter` or `Space`
  on the focused row, opens the run's conversation. A paused queue
  shows **Resume**. A run that has no conversation and cannot get one, because no agent is
  enabled, says so and offers **Cancel** while it can be cancelled. A run record that cannot be
  read is left out and counted in one notice.

**Start a run.** The command palette's **Start run** opens a dialog over this screen. Pick a task
(any that is not done, or **No task (ad-hoc run)**) and a workflow. Only workflows that can start
are listed: no validation errors, and every dynamic step wired so it can run. The count of the
others is shown, with the reason for the first five (the step, the rule and what to change), and
a refused click gives the same reason. The choice is checked again at the click: a task or
workflow that is gone, a done task or a workflow that no longer validates is refused with its own
message and nothing is started. A refusal from `prepare` or the engine is a toast and stays on
the screen until dismissed. The run opens as a conversation; at the project's concurrency limit
it is queued and the screen stays. A run needs `git` on the PATH and the `claude`, `codex` or
`agy` client the workflow's agents use.

**Unsaved edits.** Closing a trigger form or the task automation form with unsaved edits
(Cancel, Close, `Escape`, a click outside or the palette's **Start run**) asks first. An untouched
form just closes.

The lists are cached and read on entry, when the runner announces a change, after the screen's
own changes and when a trigger fires, never every frame.

### Following a run

A run happens in a conversation. It is created together with a run card in the conversation the
start names, or in a new one, titled after the run and owned by the first enabled agent the
workflow's steps use, else any enabled agent; with no enabled agent it has none. A start by a trigger, the task
automation or the queue leaves the operator where they are. Opening a run (from Automations, the
Inbox, the command palette or the title bar) shows its conversation, and makes one for a run that
has none.

The card holds the status, workflow and task, the cost and finished steps, **Cancel**,
**Resume**, and **Copy summary**, which puts a sanitized, redacted Markdown summary of the run on
the clipboard: the status, workflow, times, branch, base commit, cause, totals and each step's
status, verdict and failure code, with no reports or logs. A run that waits only on a blocked
step reads **Blocked**, here and wherever the run is listed. A run that counted no cost and uses
a client that reports none reads "Cost unavailable". Below the header are the step chips with the
run branch, the causes of failure, the live activity, the actions of stopped steps, conflicts,
pending approvals, the result and the agents' questions.

- **Focus.** The card last touched is followed, else the newest live one. Step chips and the
  activity toggle take the keyboard, and a chip's tooltip names its status. Choosing a step chip
  opens that step under **Activity**, which is open while the run is active and folded once it
  ends. The conversation Inspector (`Ctrl+\` / `Cmd+\`) has a **Run** tab for the focused run,
  with **Overview**, **Log** and **Events**.
- **Failures.** The cause of a failure is a notice on the card, then one notice for each blocked
  or failed step with its cause, "Step tests: The tests failed.", at most three and a line for the
  rest: a run that waits on a blocked step has no cause of its own.
- **Questions.** The question is plain text with a box for the answer, sent as
  `Command::Answer`, and a button that lets the agent decide.
- **Actions.** Cancel (it asks first) while the run is active or interrupted, and Resume on an
  interrupted run (disabled while the project's or the workflow's limit of active runs is
  reached). On a blocked step of a run that is
  running or waiting: Retry, Extend limit (with its number) only where agents were stopped at
  their limit, and Skip only where the step's failure action is `await_decision`, as the engine
  accepts. Retry on a blocked fan-out, decision or per-item node also starts over the planner or
  orchestrator behind it (see [Dynamic nodes](dynamic-nodes.md#dynamic-nodes)). Approve and
  Reject for a pending approval of a run that is running or waiting. A rejected gate offers
  Request changes to revise the plan and Retry to request approval of the same plan. The engine
  checks every command again, so a stale click comes back as an error, never as a wrong state.
- **Conflicts.** A step stopped on a merge conflict has a card (`src/ui/runs/conflict.rs`) with
  the conflicted files and the steps they come from, **Resolve with an agent**, **Open folder**,
  **Continue**, **Retry** and **Cancel run**. Retry and Skip on such a step are confirmed, since
  they delete the folder and its edits. The approval of an agent's resolution shows its changes
  per file, read by Git off the UI thread and cut to a bounded length.
- **Approvals.** What is asked (start a step, an approval gate, continue past the budget, push,
  open a pull request, merge it, keep a conflict resolution), the step, the branch and the
  expiry, and what is being approved, before Approve and Reject. A gate or a step that waits
  shows what the steps it depends on produced, looking through a step that produced nothing to
  the steps behind it (as a step's prompt does): their plan items (title, description and paths,
  up to 16), or their reports (up to 8 for a step, one for each instance): a plan report read the
  same way (its summary and items), any other as pretty-printed JSON folded under "Raw report"
  (its first 120 lines). What is left out is counted ("Items not shown", "Reports not shown",
  "The report is cut here"). A step that waits on others which produced nothing says so, and a
  step with nothing before it says nothing. A push shows the commit message (and notes when
  opening a pull request will ask separately), opening a pull request shows the pull request
  title and description, a merge shows the pull request title and merge method, and a push, a
  pull request, a merge and the budget show the cost so far against the cost limit. Primary
  buttons name the source-control action (**Approve push**, **Approve & open PR**, **Approve &
  merge**) and use **Approve** for other approvals. A step that
  waits also names its kind and agent. All of it is text an agent wrote, so it is plain labels
  cleaned like the log, never Markdown, a link or a command; a description is cut at 2000
  characters with a note, and the text scrolls inside the card (at most 320 points high) so the
  buttons stay in view.
- **Overview.** Totals: cost, tokens, agent runs and runtime against the run's limits (the cost
  limit is the lower of the project's and the flow's; a total without a limit shows its usage
  alone). The cost of a single step is not stored, so only the run's total is shown. A note says
  when an agent uses a client that does not report its cost, whose spending a cost limit cannot
  count. Steps: each with its kind, status, retries used (and allowed, when the failure action is
  retry), finished and total instances and the failure code. Choosing one shows its activity and
  log; without a choice it is the step that is running, else one that needs attention. Dynamic
  steps: the items a fan-out recorded (the first 8, with how many more there are), the choice and
  count of a decision, and the reason a step was left out (`not_chosen` or `source_skipped`).
  They are text an agent wrote, so they are shown as plain text, cut short, with the same
  cleaning as the log. Each instance of a step has its own log.
- **Activity.** The same file read as a chat (`src/run/transcript.rs`), the way the clients draw
  it: what the agent said as text, with consecutive thinking and tool calls grouped under
  one expandable activity summary between messages. The summary shows "Thinking…" while
  active, then counts of reads, searches, edits, commands and other tools. Counts represent
  calls, including failed calls. A failure is visible in the summary and opens the group
  unless the operator has explicitly folded it. Expanded groups show the original ordered
  items, including tool names, states, targets and folded input and output. Tool outputs grow
  to at most 320px high and scroll vertically to show longer output. A finished attempt
  ends its activity indicator even if a tool has no result. While the step runs it follows new
  output while scrolled to the end, so scrolling up keeps the reading position, and a fold that was opened stays open when the screen refreshes. It reads Claude Code's
  `stream-json` events, Codex's `exec --json` items (a Codex item that starts and then
  completes is one row) and Antigravity's `stream-json` events (the chunks of one answer are
  joined). A line that is not an event is shown as text. A cut line that starts
  like an event (`{"type":"`) shows as one note instead of half-written JSON, and a tool it
  answers is marked done, or failed when the part that is left says so (its output is lost);
  any other cut line stays text. The output of an MCP tool call shows as its text. Events this
  version does not know are left out. Text is cleaned after the JSON is decoded and cut (8000
  characters for what is said, 4000 for an input or an output), and is never interpreted. A
  failed `result` event (Claude Code, Antigravity) or `turn.failed` (Codex) shows the message of the
  client, such as an exhausted balance, in a notice under "Failed". The chat only shows what
  the log kept: a log that reached its size limit says so, and the chat shows the last 512 KiB
  and 1000 lines. Text arrives one message at a time, not word by word.
- **Log.** The end of the redacted `.saio/runs/<run>/<step>-<instance>-<round>.jsonl`: at most
  512 KiB and 1000 lines of it, each cut at 2000 characters and shown as plain text. Terminal
  escape sequences (CSI and OSC) are dropped, control characters and the line and paragraph
  separators become spaces, and invisible format characters (zero-width, the bidirectional
  controls, the byte order mark) are dropped so they cannot hide or reorder text. A line still
  being written is left out, invalid UTF-8 is replaced, and a link is never followed (the run
  folder, its parents and the file are checked, and the names must be plain). With several
  instances or starts, a chooser picks one, the latest by default. When the step has failed or
  is blocked, its cause comes first as a notice, translated, so a step that left no log (the
  client was not found, or could not enforce a permission) is not just "empty". A test step
  keeps no log: SAIO runs its commands itself, so the tab shows the `TestReport.v1` of the
  step instead, each command with its exit code, passed or failed, and the end of its output
  (redacted by the runner, shown as plain text, folded and open for a failed command), then
  how many commands did not run. Activity shows the same notice and results above the
  chat.
- **Events.** Time, actor, event, step and detail. Kinds, actors, approval actions and
  codes are translated, and a code this version does not know is shown as it is.
- **Freshness.** The focused run is read when the runner announces a change and about once a
  second while it is live, never every frame. The shell takes the runner's notices in
  `SaioApp::tick` (`src/app.rs`), which runs when the `WakeSignal` that `Runner::on_notice` fires
  wakes GPUI's foreground loop, also while the window is minimized or hidden, and on a timer:
  every 500 ms while a run is live and every 100 ms while a start prepares. It refreshes the
  screens and toasts a failure translated as `error.<code>`.
- **Meaning.** Run and queue states are words as well as colors.

**Closing the window.** With a run or a conversation turn active, or a start preparing, the close
request is held back (`Window::on_window_should_close`, also a second one while the question is
open, and one that arrives while the window is minimized) and a dialog asks: **Stay**, or **Stop
work and quit**. Escape stays. If the store cannot say whether work is active, the guard asks
anyway. Stopping shuts the runners down on their own threads while the
dialog shows a spinner, so the window never freezes on Git, and the window closes when that is
done. The run is `interrupted`, ready to resume the next time the project opens. If the work ends
while the question is open, the window closes. With nothing active it closes at once.

Every string exists in the three catalogs, and a test checks the source for every failure code
the run module can emit, so a new code cannot ship without a label.

## App Settings

A global screen, opened from **Settings** in the sidebar footer and from the command palette. It
does not depend on the selected project. Its section buttons (**Appearance**, **Conversations**,
**Providers** and **Updates**) sit beside the settings on wide layouts and above them when
space is limited. App Settings uses the icon rail when the expanded sidebar leaves too little
room. Sidebar search expands the rail while the search field is open. The screen keeps the last
section while the app runs. The command palette's **Settings** entry opens Appearance, and
**Conversations**, **Providers** and **Updates** open their sections.

- **Appearance.** The theme (`System` / `Light` / `Dark`), the language (`English`,
  `Português (Brasil)`, `Español`) and the zoom persist per user. **Remember window position
  and size** is on by default. SAIO saves the window's position, size and maximized state shortly
  after the window moves or resizes while it is visible, when the app quits and when its close
  guard completes, so every way of closing the window keeps it. At launch it restores bounds
  that intersect a connected display, with a minimum size of 800 × 520, and moves bounds whose
  center is off-screen onto that display. A dimension more than twice the display's size
  shrinks to fit, subject to the minimum. With the setting off or no
  matching bounds, SAIO opens a centered 1280 × 820 window. **Zoom** scales the whole interface
  in steps: 50, 67, 75, 80, 90, 100, 110, 125, 150, 175 and 200%. `Ctrl+wheel`
  (`Cmd+wheel` on macOS) steps through them from any screen without scrolling it; over the
  workflow canvas the wheel zooms the canvas instead.
- **Conversations.** Conversation preferences in every project, persisted per user and
  applied right away, to running conversations too: **Send message shortcut** (`Enter` sends
  and `Ctrl+Enter` / `Cmd+Enter` adds a line by default, with an option to invert them),
  **Max queued messages** (default 10, 1 to
  100), **Max attached files per message** (default 8, 1 to 64) and **Close an idle conversation
  after (minutes)** (default 10, 1 to 1440).
  **Give agents a project memory** (on by default) gives run steps and conversations the
  [memory tools](../architecture.md#project-memory); it applies to the next run step and reopens
  a conversation's session.
- **Providers.** Split into three tabs: **Subscription** (the runnable native CLI clients: Claude
  Code, Codex and Antigravity), **Local** (llama.cpp and LM Studio, local model servers that run on
  Claude Code) and **API Key** (a catalog of direct API key providers — Anthropic
  API, OpenAI API and Google Gemini API — organized separately, marked as coming soon with no
  API key storage or direct provider calls). Under **Subscription**, enable the native clients
  once for every project. The enabled flag and the client check result and version are stored in
  the app database `<config_dir>/saio.db` (the same `Store` type as a project database, opened by
  `project::app_db_path()`). Switching a native client on runs the Test, which checks that the
  client answers `--version`. An enabled native client's card shows **Subscription usage**: a bar
  for each limit window with the percentage used, the time to its reset, the plan and when it was
  checked, and **Refresh**, which [asks the client](../architecture.md#providers). Showing the
  **Subscription** tab asks every enabled native client at once, whether or not it was asked
  before: on opening Providers, on selecting the tab, and on opening Settings or the command
  palette entry while Providers is the section on screen. A client that is already being
  asked is not asked twice. When the
  conversations stop working, SAIO asks again for the enabled providers that answered before, at
  most once a minute each. When a query fails, a card with an earlier answer keeps its bars and
  says so in a note; a card without one shows a warning. Provider records in a project database
  are ignored. Under **Local**,
  each server's card has a **Server address** field (`http://127.0.0.1:8080` for llama.cpp and
  `http://127.0.0.1:1234` for LM Studio by default) saved with **Save**; a new address clears the
  model list and the check, and checks again when the provider is on. Its Test also reads the
  server's models ([local servers](../security/agent-processes.md#local-servers)), which the card
  lists and the agent form and the conversation model selector offer. It has no usage
  section. SAIO never reads or stores provider credentials.
- **Updates.** Shows the current SAIO version and short commit SHA with a live status badge,
  per-user switches for **Check for updates on startup** (enabled by default) and **Show release
  notes after an update** (enabled by default), manual **Check for updates**, **Release Notes**,
  and download/restart actions ([auto-updates](../security.md#auto-updates-and-packaged-releases)).
  Opening **Release Notes** (from App Settings, the Update hover card, the Command Palette, or
  automatically once after an upgrade) renders the sanitized release body in SAIO's safe Markdown
  renderer alongside the post-update display checkbox and update actions. **Back** returns to
  the screen that opened the notes, including the Updates section of App Settings. After an
  automatic post-update opening, **Back** returns to the project view. Restarting to apply a
  staged update runs through SAIO's close confirmation guard so active runs or turns finish or are
  confirmed before `.saio/lock` is released.

## Acceptance criteria

- Opening a project restores its tasks and settings exactly as left, after a restart.
- Projects can run workflows concurrently in one window. A second process on a held
  project shows it as locked and can retry after the holder closes it.
- Creating a project by copying copies the selected budget and tool policy settings, skips
  tasks, and leaves source and copy independent.
- A save that changes nothing creates no version.
- A workflow with a cycle, an unbounded rework edge or an unknown global agent cannot be saved.
- Moving a node creates no version.
- Starting a run never freezes the window, even while Git is slow, and a second start
  while one is under way is refused. Neither does stopping a run to quit.
- The start dialog lists the current project tasks and global workflows every time it is opened,
  and a damaged run record does not stop Automations or flood the window with messages.
- A run that is waiting on an approval shows it, with the plan or report it asks about, before
  Approve and Reject. A run whose agent asked a question shows it, as plain text, with a box
  for the answer. Which agents may ask is a switch of their permissions. A run left active by a
  closed window comes back as interrupted and can be resumed or cancelled.
- Every visible string exists in all three catalogs, and the tests check key and
  placeholder parity.
- Enabling a provider, creating a role, editing an agent or saving a workflow in the global views
  makes it available in every project, and provider, agent or workflow records in a
  project database change nothing. Copy-from copies only project-scoped settings (budget and tool
  policy). Theme and language are set in App Settings.
- The sidebar lists conversations per project. Tasks and Automations open from the project's `⋯` menu
  and the command palette.
- Automated checks use fake clients, never real `claude`, `codex`, `agy`, `gh` or the network. All
  labels, states and errors are present in English, Brazilian Portuguese and Spanish.

## Out of scope

Artifacts, external task sources, and provider sign-in checks.
