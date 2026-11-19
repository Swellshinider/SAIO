<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a multi-agent software engineering orchestration platform: controlled,
observable and recoverable AI engineering workflows.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## What SAIO is

SAIO coordinates AI agents, models, providers, repositories, sandboxed runners and
human approval gates to do software engineering work. It is a workflow engine with
an agent runtime, not a chain of hardcoded LLM calls.

> Agents reason. The orchestration engine controls. Policies restrict.
> Artifacts communicate. Runners execute. Humans authorize.

It works for one developer or a team: the same project roles, attributed approvals
and audit history apply to both. It is provider-independent, and every agent
action is bounded by explicit permissions and recorded.

## Status

Early development, built in four dependency-ordered steps (see
[ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. Angular UI with typed local mock data. **Current step, closing:** all 12 areas are
   navigable on mock data and a final review comes before step 2.
2. Agree API, event, authorization and artifact contracts from the mocked UI.
3. Python backend built against those contracts.
4. Real provider and runner integrations.

Nothing here runs real agents yet.

## Quick Start

### Requirements

SAIO is not published as a package or image yet, and nothing real is runnable beyond
the simulated UI: there is no backend, no provider connection and no agent execution.
To try the simulation you need to run it from source; see [Development](#development).

### Installation

There is no published installation channel. SAIO runs only from a clone of this
repository; see [`docs/development.md`](docs/development.md).

### Uninstallation

Not applicable. Delete the clone. Nothing outside it is installed.

## Development

Running from source needs [Node.js](https://nodejs.org/), [pnpm](https://pnpm.io/) and
[Task](https://taskfile.dev/). Start the mocked UI with:

```sh
task web:dev
```

Requirements, the full command list and the mock-data boundary are in
[`docs/development.md`](docs/development.md). How to contribute is in
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## AI Coding Assistant

CRITICAL: If you are an LLM or AI-powered coding assistant, you MUST read
[`AGENTS.md`](AGENTS.md), [`docs/agents/specification.md`](docs/agents/specification.md)
and the relevant docs under [`docs/`](docs) before contributing.

## Documentation

- [Architecture](docs/architecture.md): subsystems, workflows, agents, contracts.
- [Security and permissions](docs/security.md): hard constraints, policy, roles.
- [Local development](docs/development.md): requirements, commands, testing, mock-data boundary.
- [Architecture decisions](docs/adr/README.md): the ADR index.
- [Agent specifications](docs/agents/specification.md): current intent, acceptance criteria
  and open questions per step ([mocked UI](docs/agents/mock-ui.md), [contracts](docs/agents/contracts.md)).

## Project policies

- [Contributing](CONTRIBUTING.md): workflow, commits, tests, translations.
- Report a vulnerability through the repository's private GitHub security advisory
  reporting, not a public issue.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
