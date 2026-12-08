<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a local AI workflow tool for solo developers. Open project folders in a native
window, keep their tasks, configure their agents, workflows, providers and limits, and run a
workflow on a task with the Claude Code or Codex client you already use. Each agent works in
its own Git worktree, and a run ends on a local branch.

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
remove it. SAIO also keeps a small per-user file with your recent projects, language, theme and
sidebar layout, plus the open project list and selection.

## Usage

Run `saio` to restore the last project list and selection, or `saio <path>` to open just
that folder. Use **Add project** in the sidebar to choose folders with the native folder dialog
and open them in the same window, or press `Ctrl+K` (`Cmd+K` on macOS) to open the Command Palette
for quick navigation, project switching and actions.
For a new project, the setup can copy selected settings from a project you opened before.

Each project has its own Threads & Chat view (a unified **New thread** composer to chat with an
agent profile — optionally pre-filled and editable from an existing task, with queued follow-up
messages while a turn runs — or launch a workflow run
from a prompt, thread composer or task, embedding a live run card synced with Runs for status,
approvals and agent questions), Tasks board, Runs stream with a collapsible right-hand Inspector, and
unified Settings, while **Inbox** in the sidebar gathers pending approvals, agent questions, and
recent threads and runs across all open workspaces. In Runs you can follow the agent stream,
steps, logs, cost and approvals, answer questions, cancel, resume, retry or skip.
Runs and threads continue when you switch projects. If another window holds a project, it appears
locked and you can retry or remove it from the list. Closing a project or window with an active
run or conversation turn asks for confirmation. Project data stays in `<project>/.saio/`, which is
ignored by Git.

In Threads & Chat, the Inspector's **Changes** tab shows changed files and diffs. Worktree
threads offer commit, merge into the recorded base branch, discard with confirmation, and push
and open pull request as two separately approved jobs; Local threads show changes only.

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
