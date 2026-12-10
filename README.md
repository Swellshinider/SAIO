<p align="center">
  <img src="assets/icons/saio.svg" alt="SAIO logo" width="160" height="160">
</p>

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

Download a prebuilt package from [GitHub Releases](https://github.com/Swellshinider/SAIO/releases):

- **Windows (x64)**: run `saio-<version>-x86_64-setup.exe` (lets you choose **Install for me only** without admin rights or **Install for all users** system-wide, with an option to add `saio` to `PATH`), or extract the portable `saio-<version>-x86_64-pc-windows-msvc.zip`.
- **macOS (Apple Silicon)**: open `SAIO-<version>-aarch64.dmg` and drag **SAIO** to Applications, or extract the portable CLI binary from `saio-<version>-aarch64-apple-darwin.tar.gz`.
- **Linux (x64)**: install `saio_<version>_amd64.deb` (`sudo apt install ./saio_<version>_amd64.deb`), or extract `saio-<version>-x86_64-unknown-linux-gnu.tar.gz`.

Every release includes `SHA256SUMS.txt` and GitHub SLSA build provenance attestations (`gh attestation verify <file> -R Swellshinider/SAIO`). Release binaries are unsigned, so Windows SmartScreen or macOS Gatekeeper may ask for confirmation on first launch.

SAIO is in **Alpha**: versions follow SemVer with `alpha`, `beta` and `rc` pre-releases before each stable release. The in-app updater stays on the channel you installed: a stable build only offers stable releases, and a pre-release build also offers newer pre-releases of the same or a more stable stage. See [docs/releasing.md](docs/releasing.md).

Or build from source and put `saio` on your PATH:

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

See the [local development guide](docs/development.md) to run it without installing.

### Uninstallation

- **Windows installer**: uninstall **SAIO** from Windows Installed Apps / Add or Remove Programs.
- **macOS `.dmg`**: move `SAIO.app` to the Trash.
- **Linux `.deb`**: run `sudo apt remove saio`.
- **Cargo install**: run `cargo uninstall saio`.

A project's data lives in its `.saio/` folder — delete that folder to remove it. SAIO also keeps small per-user files with your recent projects, language, theme, update preferences and sidebar layout, the open project list and selection, staged updates, and the app database `saio.db` with your enabled providers, global agent skills and reusable instructions, in the platform config directory (or `SAIO_CONFIG_DIR`).

## Usage

Run `saio` to restore the last project list and selection, or `saio <path>` to open just
that folder. Use **Add project** in the sidebar to choose folders with the native folder dialog
and open them in the same window, or press `Ctrl+K` (`Cmd+K` on macOS) to open the Command Palette
for quick navigation, project switching and actions.
For a new project, the setup can copy selected settings from a project you opened before.

The sidebar is chat first, with a compact header holding **Filter** and **Search** triggers
(`Ctrl+Shift+F` / `Cmd+Shift+F`), top links to **New conversation**, **Add project**, **Inbox**,
**Skills** and **Instructions**, a flat **Projects** list (with a `⋯` menu on each project row to open its Tasks board, Runs stream,
Project settings, New conversation or Close project), and a collapsible **Recents** section below
scoped to the selected project or all open projects with status/archived filtering and live
message search. Press `Ctrl+K` (`Cmd+K` on macOS) to search commands, projects, global skills and instructions, conversations
(including archived threads and message snippets), tasks and runs across all open workspaces. A unified **New conversation**
composer chats with an agent profile — optionally pre-filled and editable from an existing task,
with `@file` project file context attachments, per-conversation **Skills** overrides with live token totals, `Ctrl+Enter` (`Cmd+Enter` on macOS) sending, and
queued follow-up messages while a turn runs — or launches a workflow run from a prompt,
conversation composer or task, embedding a live run card synced with Runs for status, approvals
and agent questions. The next turn after a run sees a bounded, redacted summary of its results.
Open conversations support **Find in conversation** (`Ctrl+F` / `Cmd+F`), redacted Markdown
transcript copying, and restoring archived conversations.
**Skills** manages app-wide reusable instructions shared across all projects (`Global`, `By role`,
or `Assigned` per agent profile, plus per-conversation overrides), with a visual token footprint
dashboard (stacked bar, per-role/agent impact simulator, configurable soft token budget, and
real-time editor metering), optional starter templates, and portable `SKILL.md` import/export.
**Instructions** manages a separate app-wide library of custom guidance, with global,
role-based and per-agent activation, per-conversation overrides, Markdown preview and live
token estimates. Profiles can keep their own custom text, which takes precedence over
Instructions; Instructions take precedence over Skills. Runtime permissions and approvals
bound all guidance. Runs keep a fixed snapshot, and conversations reload changed guidance
before their next turn.
**Inbox** gathers pending approvals, agent questions, and searchable recent and archived
conversations and runs across all open workspaces, with project filtering and inline restore. In Runs you can follow the agent stream, steps, logs, cost and approvals,
answer questions, cancel, resume, retry or skip. **Request changes** sends your comments back to
the planner and waits for approval of the revised plan, in Runs and guided conversations.

A conversation can also follow a guided workflow, such as the default "Guided: plan, approve,
build, review", or any custom linear chain of agent and approval steps with editable stage briefs
in the Workflows editor. The same chat agent
runs each stage as a turn and shows it as a stage card (with stage progress in the Inspector), you
approve at the gates, and you can pause
or cancel and go back to a normal chat. No task, run or extra branch is made. Agent responses in
Conversations and Runs render with safe formatted Markdown (headings, lists, tables, inline code
and copyable code blocks, without HTML, images or clickable links).

**Settings** in the sidebar footer opens App Settings, which are global: Appearance (theme and
language), Updates (check GitHub Releases on startup, show in-app Release Notes after an update,
manual check and verified downloads), and Providers. Enable a provider once and it works in every
project. When a newer SAIO release is available, a compact **Update** button appears in the title
bar with a hover card showing version details and a **Release Notes** view rendered with safe
Markdown. Downloads are verified against `SHA256SUMS.txt` before applying.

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
[Multi-project shell](docs/architecture.md#process-model) · [GPUI desktop UI](docs/architecture.md#stack-and-ui)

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
- [Writing documentation](docs/documentation.md)
- [Agent specifications](docs/agents/specification.md)
- [Workflow runner](docs/agents/runner.md)

## Project policies

- [Contributing](CONTRIBUTING.md)
- Report vulnerabilities through the repository's private GitHub security advisory reporting.

## LICENSE

SAIO is licensed under the [GNU Affero General Public License v3.0](LICENSE).
