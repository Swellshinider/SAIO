<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a local AI workflow tool for solo developers. Open project folders in a native
window, chat with an agent, keep their tasks, configure their agents, workflows and limits, and
run a workflow on a task or walk a conversation through one, with the Claude Code or Codex
client you already use. Each agent in a run works in its own Git worktree, and a run ends on a
local branch.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## Quick Start

### Requirements

[Rust](https://rustup.rs/) stable (matching `rust-version` in `Cargo.toml`) and a platform with GPU
graphics support (DirectX on Windows, Metal on macOS, Vulkan on Linux). To run
workflows you also need `git` on your PATH, the `claude` or `codex` client signed in, and `gh` to
open pull requests.

### Installation

Build from source and put `saio` on your PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

See the [local development guide](docs/development.md) to run it without installing.

### Uninstallation

Run `cargo uninstall saio`. A project's data lives in its `.saio/` folder. Delete that folder to
remove it. SAIO also keeps small per-user files with your recent projects, language, theme and
sidebar layout, the open project list and selection, and the app database `saio.db` with your
enabled providers, in the platform config directory (or `SAIO_CONFIG_DIR`).

## Usage

Run `saio` to restore the last project list and selection, or `saio <path>` to open just
that folder. Use **Add project** in the sidebar to choose folders with the native folder dialog
and open them in the same window, or press `Ctrl+K` (`Cmd+K` on macOS) to open the Command Palette
for quick navigation, project switching and actions.
For a new project, the setup can copy selected settings from a project you opened before.

The sidebar is chat first, with a compact header holding **Filter** and **Search** triggers
(`Ctrl+Shift+F` / `Cmd+Shift+F`), top links to **New conversation** and **Inbox**, a flat
**Projects** list (with a `⋯` menu on each project row to open its Tasks board, Runs stream,
Project settings, New conversation or Close project), and a collapsible **Recents** section below
scoped to the selected project or all open projects with status/archived filtering and live
message search. Press `Ctrl+K` (`Cmd+K` on macOS) to search commands, projects, conversations
(including archived threads and message snippets), tasks and runs across all open workspaces. A unified **New conversation**
composer chats with an agent profile — optionally pre-filled and editable from an existing task,
with `@file` project file context attachments, `Ctrl+Enter` (`Cmd+Enter` on macOS) sending, and
queued follow-up messages while a turn runs — or launches a workflow run from a prompt,
conversation composer or task, embedding a live run card synced with Runs for status, approvals
and agent questions. The next turn after a run sees a bounded, redacted summary of its results.
Open conversations support **Find in conversation** (`Ctrl+F` / `Cmd+F`), redacted Markdown
transcript copying, and restoring archived conversations.
**Inbox** gathers pending approvals, agent questions, and searchable recent and archived
conversations and runs across all open workspaces, with project filtering and inline restore. In Runs you can follow the agent stream, steps, logs, cost and approvals,
answer questions, cancel, resume, retry or skip.

A conversation can also follow a guided workflow, such as the default "Guided: plan, approve,
build, review", or any custom linear chain of agent and approval steps with editable stage briefs
in the Workflows editor. The same chat agent
runs each stage as a turn and shows it as a stage card (with stage progress in the Inspector), you
approve at the gates, and you can pause
or cancel and go back to a normal chat. No task, run or extra branch is made. Agent responses in
Conversations and Runs render with safe formatted Markdown (headings, lists, tables, inline code
and copyable code blocks, without HTML, images or clickable links).

**Settings** in the sidebar footer opens App Settings, which are global: Appearance (theme and
language) and Providers. Enable a provider once and it works in every project.

Runs and conversations continue when you switch projects. If another window holds a project, it appears
locked and you can retry or remove it from the list. Closing a project or window with an active
run or conversation turn asks for confirmation. Project data stays in `<project>/.saio/`, which is
ignored by Git.

In a conversation, the Inspector's **Changes** tab shows changed files and diffs. Worktree
conversations offer commit, merge into the recorded base branch, discard with confirmation, and
push and open pull request as two separately approved jobs; Local conversations show changes only.

A run starts the client you chose, with the permissions of the agent's profile, and nothing is
pushed or opened as a pull request without your approval. SAIO itself makes no provider calls, and
testing a provider only checks that its client is installed. The [workflow runner](docs/agents/runner.md)
and the [security model](docs/security.md) have the details, and the
[development guide](docs/development.md#try-a-run-by-hand) shows how to try a run.
[Architecture decisions](docs/adr/0014-multi-project-harness.md) · [GPUI desktop UI](docs/adr/0016-gpui-desktop-ui.md)

## Development

See the [development guide](docs/development.md) for requirements, commands and tests,
and the [contribution guide](CONTRIBUTING.md) for repository workflow.

## AI Coding Assistant

Read the [agent instructions](AGENTS.md), the [specification](docs/agents/specification.md)
and the documentation relevant to your change before editing the project.

## Documentation

- [Architecture](docs/architecture.md)
- [Security and permissions](docs/security.md)
- [Local development](docs/development.md)
- [Architecture decisions](docs/adr/README.md)
- [Agent specifications](docs/agents/specification.md)
- [Workflow runner](docs/agents/runner.md)

## Project policies

- [Contributing](CONTRIBUTING.md)
- Report vulnerabilities through the repository's private GitHub security advisory reporting.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
