# Local development

Task is the contributor command interface. It uses pnpm for the Angular app
and installs dependencies from the lockfile. Run `task --list` to see commands.

## Requirements

- [Node.js](https://nodejs.org/) and [pnpm](https://pnpm.io/). The pnpm version
  is listed in [the web manifest](../apps/web/package.json).
- [Task](https://taskfile.dev/).

## Run from source

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
task web:dev
```

Open `http://localhost:4200` and select a project. Start two browser tabs with
different projects to compare their workspaces. The Angular server runs the
prototype with in-memory fixtures. Refreshing a tab restores its fixtures.

## Commands

| Command | Purpose |
| --- | --- |
| `task web:dev` | Serve the Angular prototype locally. |
| `task web:check` | Run UI and catalog validator tests, lint and build. |
| `task i18n:validate` | Validate English, Brazilian Portuguese and Spanish catalog coverage. |
| `task check` | Run all project checks. |

## Frontend

`apps/web/src/app/core/` contains the typed domain models, `SaioApi` and
the mock implementation. Components use `SaioApi` instead of directly
importing fixtures. ESLint enforces the mock import boundary. The mock
specification describes the [prototype behavior](agents/mock-ui.md).

Use `templateUrl` and `styleUrl` with sibling HTML and SCSS files, Angular CDK
for behavior and shared SCSS tokens for styling. Product copy goes in the
Transloco catalogs under `apps/web/public/i18n`. The catalog check validates
keys, values and placeholders. Fixture names and other record content stand
in for user data.

Shared building blocks (buttons, controls, cards, tabs, tables and the status
badge) live in `apps/web/src/styles/_components.scss`. A page stylesheet keeps
only its own layout. A status is a dot and a label, so use `.badge` with a
`--success`, `--warning`, `--danger`, `--info` or `--neutral` tone instead of a
colored fill. The simulation banner is the only place that says data is
simulated; pages do not repeat it.

## Testing SAIO

Run `task check` before submitting changes. Tests use mock data and require
no live provider credentials or paid provider calls. For UI changes, manually
exercise the launcher, a project workspace and its copy settings option.
Compare a source and a destination after editing the destination. See the
[contribution guide](../CONTRIBUTING.md) for repository workflow.
