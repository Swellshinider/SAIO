<p align="center">
  <img src="assets/icons/saio.svg" alt="SAIO logo" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a desktop app that puts AI coding agents to work on your projects, your way. Open a
project folder, chat with an agent or hand it a task, using the Claude Code, Codex or Antigravity
client you already use. SAIO is in **Alpha**.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

## Quick Start

### Requirements

- [Git](https://git-scm.com/), and a project folder that is a Git repository with at least one
  commit.
- [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) or
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`), installed and signed in.
- [GitHub CLI](https://cli.github.com/) (`gh`), only to open and merge pull requests.

| | Windows x64 | macOS 13+ (Apple Silicon) | Linux x64 |
| --- | --- | --- | --- |
| Chat and guided conversations | Yes | No | No |
| Workflow runs | Yes | Yes | Yes |

Chat and guided conversations are checked on Windows with Claude Code `2.1.x` and Codex `0.172.x`.

### Installation

Download SAIO from [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

| Platform | File | Then |
| --- | --- | --- |
| Windows | `saio-<version>-x86_64-setup.exe` | Run it |
| macOS | `SAIO-<version>-aarch64.dmg` | Drag **SAIO** to Applications |
| Linux | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

The binaries are unsigned, so Windows or macOS may ask for confirmation on first launch. The
[installation guide](docs/installation.md) covers portable archives, download verification,
updates and building from source.

### Uninstallation

Remove SAIO the way you remove any app on your system. Your project data stays on disk; see
[uninstalling](docs/installation.md#uninstall).

## First steps

1. Open SAIO, click **Add project** and choose your project folder.
2. Give the project a **Name** and click **Create**. SAIO keeps its data in a `.saio/` folder
   that Git ignores.
3. Open **Settings → Providers** and enable Claude Code, Codex or Antigravity.
4. Click **New conversation**, pick an agent, describe what you want and press **Send**. On
   macOS and Linux, choose **Workflow** and press **Run**.

The default agents use Claude Code. If you use another client, change them as described in the
user guide for [Codex](docs/user-guide.md#use-codex-instead-of-claude-code) or
[Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## What you can do

- **Chat with an agent** on a separate copy of your project, check every changed file, then
  commit, merge or open a pull request.
- **Follow a guided workflow:** plan, approve, build, review.
- **Decide how far agents go:** push permission is set per agent, and each workflow step sets
  whether to push, open and merge the pull request with or without your approval.
- **Hand a task to a team of agents** and follow the run: steps, logs, cost and questions.
- **Work on several projects** in one window, each with its own tasks.
- **Reuse skills and instructions** across projects, with token estimates.
- **See what is waiting for you** in the Inbox.
- **Make it yours:** define your own agents, permissions, workflows and limits.

The [user guide](docs/user-guide.md) explains each of these.

## Your data

- Project data stays on your computer, in `<project>/.saio/`.
- SAIO makes no AI provider calls itself. Agents run through your own client and account.

The [security model](docs/security.md) describes permissions and safety limits.

## Development

SAIO is written in Rust. See the [development guide](docs/development.md) for requirements,
commands and tests, and the [contribution guide](CONTRIBUTING.md) for the repository workflow.

## AI Coding Assistant

Read the [agent instructions](AGENTS.md), the [specification](docs/agents/specification.md)
and the documentation relevant to your change before editing the project.

## Documentation

Using SAIO:

- [Installation](docs/installation.md)
- [User guide](docs/user-guide.md)

Working on SAIO:

- [Architecture](docs/architecture.md)
- [Security and permissions](docs/security.md)
- [Local development](docs/development.md)
- [Versioning and releases](docs/releasing.md)
- [Specifications](docs/agents/specification.md)
- [Writing documentation](docs/documentation.md)

## Project policies

- [Contributing](CONTRIBUTING.md)
- Report vulnerabilities through the repository's private GitHub security advisory reporting.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
