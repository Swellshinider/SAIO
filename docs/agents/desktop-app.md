# Desktop app

## Intent

Let a solo developer open a project folder, keep its tasks, configure how AI agents work
on it, and run a workflow on a task with the native clients they already use. The data is
real and local.

## Launch

- `saio` opens the project in the current folder. `saio <path>` opens the project in
  `path`. `saio --help` prints usage.
- A folder without `.saio/` shows setup. Creating the project writes `.saio/` with the
  database, a lock file and a `.gitignore` containing `*`.
- A project open in another process is refused with a message, and nothing changes.
- The window title is the project name. A sidebar on the left shows the project name and
  folder, then Tasks and Runs, then the settings screens (Agents, Workflows, Providers,
  Limits and tools), with the language menu at its foot. Before a project is open, a slim
  bar shows the app name and the language menu instead.
- The sidebar folds to a narrow icon rail with the toggle at its top (the labels become
  tooltips, the language menu a globe), or drag its edge to resize it between 200 and 420
  points. Dragging it narrower than the rail folds it. Whether it is folded and how wide it
  is are kept per user, with the recent projects and the language.
- The language menu switches between English, Brazilian Portuguese and Spanish and the
  choice is remembered.
- Screens share one visual language (`src/theme.rs`): a warm neutral palette in light and
  dark, one cobalt accent, titled cards, pages that fill the window (running text stays at
  most 720 points wide), and the same button order everywhere (secondary, then primary;
  destructive actions apart).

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

- **Tasks.** A board with Open, In progress, Blocked and Done. Create and edit tasks with
  a title, description, acceptance criteria, priority and labels. Drag a card to another
  column, or select it and change its status, which is the keyboard path. Delete asks for
  confirmation.
- **Runs.** Start a workflow on a task, follow the run (steps, approvals, totals against the
  budget, the end of each step's log and the event trail), and approve, reject, cancel,
  resume, retry, extend a limit or skip. A workflow with dynamic steps (a fan-out, a decision, per-item or
  conditional agents) runs too, and the screen shows the plan items, the decision and the
  steps left out. The task editor has a Run button too. Closing the window with a run
  active asks first. A run needs `git` on the PATH and the `claude` or `codex` client the
  workflow's agents use. The [workflow runner](runner.md#screens) specifies the screen.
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
- A second process on the same project is refused. Another project opens normally.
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

## Not in this slice

Artifacts, external task sources, and provider sign-in and quota checks.
