<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a local AI workflow tool for solo developers. Open a project folder in a native
window, keep its tasks, configure its agents, workflows, providers and limits, and run a
workflow on a task with the Claude Code or Codex client you already use. Each agent works in
its own Git worktree, and a run ends on a local branch.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## Quick Start

### Requirements

[Rust](https://rustup.rs/) stable and a platform with a graphics driver that wgpu supports. To run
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
remove it. SAIO also keeps a small per-user file with your recent projects, language and
sidebar layout.

## Usage

Run `saio` inside a project folder, or `saio <path>` for another one. The first time, SAIO asks
to create the project and can copy selected settings from a project you opened before. After
that you can manage tasks on a board, and under Settings the agents, workflows, providers
and limits. The Runs tab starts a workflow on a task, shows its steps, logs, cost and
approvals, and lets you approve, reject, answer or decline an agent's question, cancel, resume, retry or
skip. Each folder opens in
its own window, so several projects can be open at once. Project data stays in
`<project>/.saio/`, which is ignored by Git.

A run starts the client you chose, with the permissions of the agent's profile, and nothing is
pushed or opened as a pull request without your approval. SAIO itself makes no provider calls, and
testing a provider only checks that its client is installed. The [workflow runner](docs/agents/runner.md)
and the [security model](docs/security.md) have the details, and the
[development guide](docs/development.md#try-a-run-by-hand) shows how to try a run.
[Architecture decision](docs/adr/0008-native-rust-desktop-app.md)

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
