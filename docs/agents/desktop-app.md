# Desktop app

## Intent

Let a solo developer open a project folder, keep its tasks, and configure how AI agents
will work on it. The data is real and local. Agents do not run yet.

## Launch

- `saio` opens the project in the current folder. `saio <path>` opens the project in
  `path`. `saio --help` prints usage.
- A folder without `.saio/` shows setup. Creating the project writes `.saio/` with the
  database, a lock file and a `.gitignore` containing `*`.
- A project open in another process is refused with a message, and nothing changes.
- The window title is the project name. The header shows the name and folder.
- The language menu switches between English, Brazilian Portuguese and Spanish and the
  choice is remembered.

## Setup

1. Enter the project name (the folder name by default) and an optional description.
2. Optionally choose another project, from those opened on this machine, and the
   settings to copy: agents, workflows, providers, budget and tool policy. Workflows
   require agents.
3. Create the project. It opens at once.

Unselected settings start with defaults. An invalid combination or a missing source shows
an error and creates nothing. Tasks, credentials and provider check results are never
copied. The copy has its own ID and folder and changes independently of its source.

## Workspace

- **Tasks.** A board with Open, In progress, Blocked and Done. Create and edit tasks with
  a title, description, acceptance criteria, priority and labels. Drag a card to another
  column, or select it and change its status, which is the keyboard path. Delete asks for
  confirmation.
- **Agents.** Profiles with role, provider and model, instructions, permissions and limits.
  A change that alters something creates a new version. A profile can be disabled or
  duplicated.
- **Workflows.** Definitions edited as settings, a node table and a rework table. Issues
  update as the operator edits. Errors block saving, warnings do not.
- **Providers.** Enable the providers the project uses. Test checks that a native client
  answers `--version`. API providers are never contacted.
- **Limits and tools.** The budget and the tool policy (network mode, allowed hosts,
  denied paths and commands, escalation).

## Acceptance criteria

- Opening a project restores its tasks and settings exactly as left, after a restart.
- A second process on the same project is refused. Another project opens normally.
- Creating a project by copying keeps agent references in the copied workflows, skips
  tasks and check results, and leaves source and copy independent.
- A save that changes nothing creates no version.
- A workflow with a cycle, an unbounded rework edge or an unknown agent cannot be saved.
- Every visible string exists in all three catalogs, and the tests check key and
  placeholder parity.

## Not in this slice

Agent execution, runs, approvals, artifacts, external task sources, provider sign-in and
quota checks, and a visual flow canvas. Execution is specified in the
[workflow runner](runner.md).
