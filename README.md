<!-- markdownlint-disable-file MD033 MD041 -->
<p align="center">
  <!-- TODO: When available, replace with the proper logo 
  <img src="docs/images/logo.svg" width="200" alt="SAIO" /> 
  -->
</p>
<h1 align="center">Super AI Orchestrator (SAIO)</h1>
<p align="center">
    <!--
    TODO: Badges
    -->
</p>

<p align="center">
  A multi-agent software engineering orchestration platform: controlled,
  observable and recoverable AI engineering workflows.
</p>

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

Early development. The project is being built in four dependency-ordered steps
(see [ADR-0003](docs/adr/0003-mock-first-implementation-order.md)):

1. Angular UI with typed local mock data. **Current step.**
2. Agree on API, event, authorization and artifact contracts from the mocked UI.
3. Python backend built against those contracts.
4. Real provider and runner integrations.

Nothing here runs real agents yet.

## Quick Start

### Requirements

Current step (mocked UI):

- [Node.js](https://nodejs.org/) and [pnpm](https://pnpm.io/);
- [Task](https://taskfile.dev/), the command interface for contributors.

From the backend step, also:

- [Docker](https://www.docker.com/) with the Compose plugin;
- [Python](https://www.python.org/) and [uv](https://docs.astral.sh/uv/).

### Commands

Run `task --list` to see what exists in the current step.

| Command | Purpose |
| --- | --- |
| `task web:dev` | Run the mocked UI locally, no Docker. |
| `task web:check` | UI tests, lint and build. |
| `task i18n:validate` | Check the `en`, `pt-BR` and `es` catalogs. |
| `task check` | Run every check available in the current step. |

Backend commands (`infra:up`, `api:dev`, `db:migrate`, `stack:up`) arrive with
step 3. See [`docs/development.md`](docs/development.md).

## Documentation

- [Architecture](docs/architecture.md): subsystems, workflows, agents, contracts.
- [Security and permissions](docs/security.md): hard constraints, policy, roles.
- [Local development](docs/development.md): commands, testing, mock-data boundary.
- [Architecture decisions](docs/adr/README.md): the ADR index.
- [Contributing](CONTRIBUTING.md).

## AI Coding Assistant

CRITICAL: If you are an LLM or AI-powered coding assistant, you MUST read
[`AGENTS.md`](AGENTS.md) and the relevant docs under [`docs/`](docs) before
contributing.

## License

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
