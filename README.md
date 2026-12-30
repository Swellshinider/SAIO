<p align="center">
  <img src="assets/icons/saio.svg" alt="SAIO logo" width="160" height="160">
</p>

<h1 align="center">Super AI Orchestrator (SAIO)</h1>

SAIO is a desktop app that puts AI coding agents to work on your projects, your way. Open a
project folder, chat with an agent or hand it a task, then review what it changed. It uses the
Claude Code, Codex or Antigravity client you already have, and is free and open source. SAIO is
in **Beta**.

<p align="center">
  <b>English</b> | <a href="README.pt-BR.md">Português (Brasil)</a> | <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img src="docs/images/workflow.png" alt="A workflow open in the SAIO editor" width="900">
</p>

## Download

Open the [releases page](https://github.com/Swellshinider/SAIO/releases), pick the version at the
top and download the file for your system from its **Assets**:

| System | File | Then |
| --- | --- | --- |
| Windows (x64) | `saio-<version>-x86_64-setup.exe` | Run it and follow the installer |
| Ubuntu 24.04, Debian 13 or later (x64) | `saio_<version>_amd64.deb` | `sudo apt install ./saio_<version>_amd64.deb` |

**Windows shows a "Windows protected your PC" message?** The installer is not code-signed. If you
downloaded it from the page above, click **More info**, then **Run anyway**. You can
[verify the download](docs/installation.md#verify-a-download) first.

SAIO tells you when a newer version is available. The [installation guide](docs/installation.md)
covers portable versions, updates and [uninstalling](docs/installation.md#uninstall).

## What you need

- [Git](https://git-scm.com/) 2.40 or later, and a project folder that is a Git repository with at
  least one commit.
- One AI client, installed and signed in: [Claude Code](https://claude.com/claude-code),
  [Codex](https://openai.com/codex/) or [Antigravity CLI](https://antigravity.google/)
  (`agy` `1.5.x`). To run a model on your own computer, use Claude Code with a
  [llama.cpp or LM Studio server](docs/user-guide.md#use-a-local-model-llamacpp-or-lm-studio).
- [GitHub CLI](https://cli.github.com/) (`gh`), only to open and merge pull requests.

| | Windows | Linux |
| --- | --- | --- |
| Chat | Yes | Not verified |
| Workflow runs | Yes | Yes |

Chat is checked on Windows with Claude Code `2.1.x` and Codex `0.172.x`.

## First steps

1. Open SAIO, click **Add project** and choose your project folder.
2. Give the project a **Name** and click **Create**.
3. Open **Settings → Providers** and enable the AI client you use under **Subscription**.
4. Click **New conversation**, pick a model, describe what you want and press **Send**.
   The agent edits your files directly; choose **Worktree** to give it a separate copy.
5. Check the files the agent changed, then commit them. In a **Worktree** conversation you can also
   merge them or open a pull request.

Codex and Antigravity need a few extra settings to run workflows. See the user guide for
[Codex](docs/user-guide.md#use-codex-instead-of-claude-code) and
[Antigravity](docs/user-guide.md#use-antigravity-instead-of-claude-code).

## What you can do

- **Chat with an agent** in your project folder or on a separate copy of it. Type `/plan` to approve
  an approach before anything is edited.
- **Build workflows** on a visual canvas: chain agents, commands, files, conditions and loops, and
  run them on a task.
- **Automate** workflows on a schedule, when files change or when a task or Git event
  happens.
- **Stay in control:** choose what each agent may do, and approve pushes, pull requests and merges
  before they happen, or let them run on their own.
- **Work on several projects** in one window, and see in the **Inbox** what is waiting for you.
- **Make it yours** with your own agents, roles, skills, instructions and spending limits.

The [user guide](docs/user-guide.md) explains each of these.

## Your data

- Project data stays on your computer, in a `.saio/` folder inside each project that Git ignores.
- SAIO makes no AI provider calls itself. Agents run through your own client and account, under
  that provider's terms and prices.

The [security model](docs/security.md) describes permissions and safety limits.

## Get help

- In a conversation, type `/help` to ask where a feature or setting lives, or `/config` to have
  SAIO configured for you.
- Found a bug or have an idea? [Open an issue](https://github.com/Swellshinider/SAIO/issues).
- Found a vulnerability? [Report it privately](https://github.com/Swellshinider/SAIO/security/advisories/new),
  not in an issue.

## For developers

SAIO is a native desktop app written in Rust with GPUI. To run it from source you need
[Rust](https://rustup.rs/) stable and, on Linux, the libraries in the
[development guide](docs/development.md#requirements):

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo run
```

Read the [contribution guide](CONTRIBUTING.md) before opening a pull request. AI coding assistants
follow the [agent instructions](AGENTS.md).

- [Local development](docs/development.md)
- [Architecture](docs/architecture.md)
- [Specifications](docs/agents/specification.md)
- [Security and permissions](docs/security.md)
- [Versioning and releases](docs/releasing.md)
- [Writing documentation](docs/documentation.md)

## License

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
