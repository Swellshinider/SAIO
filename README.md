<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a local AI workflow tool for solo developers. Open a project folder in a native
window, keep its tasks, and configure its agents, workflows, providers and limits. Agents
do not run yet.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## Quick Start

### Requirements

[Rust](https://rustup.rs/) stable and a platform with a graphics driver that wgpu supports.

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
remove it. SAIO also keeps a small per-user file with your recent projects and language.

## Usage

Run `saio` inside a project folder, or `saio <path>` for another one. The first time, SAIO asks
to create the project and can copy selected settings from a project you opened before. After
that you can manage tasks on a board, and under Settings the agents, workflows, providers
and limits. Each folder opens in its own window, so several projects can be open at once.
Project data stays in `<project>/.saio/`, which is ignored by Git.

Testing a provider only checks that its command-line client is installed. SAIO makes no provider
calls. [Architecture decision](docs/adr/0008-native-rust-desktop-app.md)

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
- [Workflow runner](docs/agents/runner.md), specified and not built yet

## Project policies

- [Contributing](CONTRIBUTING.md)
- Report vulnerabilities through the repository's private GitHub security advisory reporting.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
