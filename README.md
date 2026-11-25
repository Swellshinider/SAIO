<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a local AI workflow tool for solo developers. The Angular prototype lets you
open project workspaces, inspect tasks and runs, and configure each project separately.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## Quick Start

### Requirements

A web browser to use the prototype after starting it from source.

### Installation

The prototype is available from source. See the [local development guide](docs/development.md#run-from-source).

### Uninstallation

Stop the development server to close the prototype. Project changes live in memory and
reset on reload.

## Usage

Open Projects and choose a workspace. Use Tasks and Runs to explore example work, or
open Settings to edit the project. When creating a project, you can copy selected
settings from an existing project and edit the copy independently.

All project data and runs are simulated. The planned local runtime will let you run a
separate SAIO instance for each project on the same machine. [Architecture decision](docs/adr/0007-local-solo-projects.md)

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

## Project policies

- [Contributing](CONTRIBUTING.md)
- Report vulnerabilities through the repository's private GitHub security advisory reporting.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
