# Local development

SAIO is a single Rust crate. Cargo is the command interface.

## Requirements

- [Rust](https://rustup.rs/) stable, at least the version in `rust-version` in
  [`Cargo.toml`](../Cargo.toml).
- A platform with GPU graphics support for GPUI (DirectX on Windows, Metal on macOS,
  Vulkan on Linux). On Linux, Vulkan, fontconfig/freetype, Wayland, X11/XCB, and
  `libxkbcommon` / `libxkbcommon-x11` development packages are needed to build the window
  (see `.github/workflows/ci.yml`).
- No database or other service. SQLite is bundled.
- The [workflow runner](agents/runner.md) needs `git` on the PATH to run workflows (Git
  2.40 or later, so attributes can be ignored) and `gh` to open pull requests. Its tests
  use a fake agent and temporary Git repositories, with a local bare repository as the
  remote, so they need neither a provider account nor a network, and they never call
  `gh`. `cargo test` therefore needs `git` installed, and it ignores your own Git
  configuration (`GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` point at empty files). Tests
  that create links skip themselves when the account may not.
- The client adapters are tested against a fake client: a few lines of Rust that the test
  run compiles with the `rustc` beside `cargo` (once, into
  `saio-fake-client-<hash>` beside the test binary in `target`, where later runs find it) and puts on a
  temporary PATH under the name `claude`, `codex` or a test command. It reads standard input
  and prints what a scenario says, so the real process path runs on Linux and Windows. The
  installed `claude` and `codex` are never started, and no test makes a provider call.

## Run from source

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo run -- <path-to-a-project-folder>
```

Without a path, SAIO restores the last project list and selection. With a path, it opens
just that folder. Open more folders with **Add project** in the sidebar. A folder without
`.saio/` starts at setup. To install the binary, run `cargo install --path .`.

Set `SAIO_LOCALE` (`en`, `pt-BR` or `es`) to choose the starting language. The language
setting in App Settings overrides it. `SAIO_CONFIG_DIR` moves the per-user state, which is the
recent projects, the open project list and selection, the language, the theme preference, the
sidebar layout and the app database `saio.db` (the enabled providers and their client check),
away from the platform config directory. Use it to try SAIO without touching your own list or
your own provider settings.

## Try a run by hand

The tests never start a real client, so a real run is a manual check. It calls the client
you signed in with, so it uses your subscription. Use a scratch repository:

1. Have `git` on the PATH, and the `claude` or `codex` client you want, signed in. Make a
   scratch folder, run `git init` and make one commit (a run needs a Git repository with a
   commit, and the project folder must be its top level). Set `SAIO_CONFIG_DIR` to a scratch
   folder so SAIO leaves your recent projects list alone, then `cargo run -- <scratch repo>`
   and create the project.
2. Open App Settings from **Settings** (sidebar footer or rail), go to Providers and enable the
   client's provider. It applies to every project. Switching it on runs the Test
   at once (press Test to repeat it). A run is refused with `provider_disabled` while the
   provider is off and with `provider_not_checked` until the client was found.
3. Under Project settings (the `⋯` menu on the project row, or the command palette), Agents,
   make a profile that uses it (for example a worker that may read and write), and under
   Workflows a workflow with that agent. Add a task.
4. Open Runs (from the project's `⋯` menu, the rail or the command palette, or Run in the task
   editor), pick the task and the workflow and start.

For a workflow with a plan and an approval gate, choose **Request changes**, enter the adjustment
and send it. Choose the agent step when the gate has several eligible targets. Check that the
planner receives the feedback and revises the plan, and that building waits for approval of that
revision. Repeat from a gate blocked by **Reject**, and check the same cycle in a run card inside
a conversation. Previous usage stays in the run's totals.

To try a guided conversation, in a project made with the default agents and workflows (which
include "Guided: plan, approve, build, review") and after step 2, choose **New conversation**
and pick **Guided** in the Chat / Workflow / Guided switch. Choose the agent profile as for
Chat, choose a workflow (any chain of Agent and approval steps that starts with an agent
qualifies) and send, with or without a first message. In a conversation that is already open,
use **Follow workflow** in the reply dock instead. The plan stage runs and the guide waits at
"Approve plan": choose **Request changes**, describe an adjustment and send it to repeat the plan
stage. Check that the revised plan waits at the approval gate. Press **Approve** on its card to
run the build and review stages, or **Cancel** to go back to a normal chat. Each stage runs as a
turn of that conversation, so it calls the client and uses your subscription like any other
turn. The seeded agents use Claude Code, so enable that provider first.

The default tool policy is strict on purpose (network off, paths such as `/etc/**`,
`~/.ssh/**` and `**/.env` and commands such as `sudo *` denied). SAIO refuses to start a run
whose client cannot enforce what the profile and the policy ask for, instead of dropping the
control. So a Claude Code agent without a shell (read and write) runs with the defaults. An
agent with a shell needs every permission, no denied path and an open network in the
policy, and Codex cannot enforce denied paths or commands, so it is refused until you empty
both lists under Limits and tools. To let a read-only Claude Code agent run a command such as `cargo test`, add it as a tool under
Limits and tools and tick it in the agent's permissions. The table in the [runner
specification](agents/runner.md#permissions) lists what each client can enforce. The run ends
on the local branch `saio/<task>-<run>`, and a push or a pull request waits for your
approval. Worktrees live in `.saio/worktrees/` while the run is active.

## Verify a client build for conversations

Threads open only on the client builds in `SESSION_VERIFIED` (`src/run/backend.rs`), listed
with their evidence under [Verified clients](security.md#interactive-session-builds). To add a
build, repeat these checks by hand, in a scratch Git repository. The checks call the installed client with your sign-in and
cost a little, so get approval for the specific calls first.

- Use the cheapest model and at most three short turns.
- In Ask mode, require a write that arrives as a permission request and is approved, a command
  that is denied, Stop during a turn, and a turn after the Stop.
- Generate the Codex protocol schema with
  `codex app-server generate-json-schema --out <scratch>`. This makes no calls.
- In Ask mode, also include an effect the policy denies before any prompt, and use actual file
  and network markers to show that the mode held. Check that subprocesses, hooks, MCP
  configuration and the client's own permission escalation cannot get around the controls.
- Record the sanitized request and response shapes, exit outcomes, version and observed usage
  under [Verified clients](security.md#interactive-session-builds) before you add the prefix.

## Verify session recovery by hand

The [two-turn PowerShell probe](../scripts/probe-agent-question.ps1) calls the selected
installed client using its native sign-in. It can incur charges. Get approval for the
specific calls before running it. Use PowerShell 7, an existing empty scratch directory
and a dedicated profile signed in through the client. Keep the profile outside the scratch
directory. The client manages its own credentials.

```powershell
./scripts/probe-agent-question.ps1 -Client claude -Scratch <scratch-directory> -ProviderHome <signed-in-claude-home>
./scripts/probe-agent-question.ps1 -Client codex -Scratch <scratch-directory> -ProviderHome <signed-in-codex-home>
```

Each invocation makes one start and at most one resume request. The output includes
version, OS, architecture, exit statuses, usage and path patterns. It omits session IDs,
context values and machine-specific path components. It leaves its scratch files and
provider transcripts for inspection.

- For both clients, require two successful exits and a resume that reports the same ID
  and returns the context value supplied only to the first turn. Inspect the transcript
  locally for the same ID and working directory. Record only sanitized results.
- For Codex, require `resume_schema_shape` and `codex_filesystem_evidence`. This means
  workspace-write executed a successful command and created the expected marker, then the
  read-only resume ran the write command, returned a permission error, and created no
  marker. With no completed command, the sandbox result is inconclusive.
- For Claude Code, require the preassigned ID, the expected controls in both startup
  events, a written baseline marker and an absent resume marker. Compare first and resumed
  result usage to each turn's assistant messages to establish which counters are per turn
  and which are cumulative. Compare costs against provider accounting evidence. A higher
  second cost alone is inconclusive. `-BudgetUsd` and `-ResumeBudgetUsd` set the two Claude
  Code caps (both default to `0.10`). With separate approval for another pair, use a smaller
  resume cap and require an explicit budget-limit event to confirm the flag is enforced.

Record the evidence and any inconclusive results for each client, version, OS and architecture
under [Verified clients](security.md#session-recovery-builds). Add a combination to `VERIFIED`
in `src/run/recovery_profile.rs` only with verified ownership, same-session resume, control
enforcement and accounting.

## Commands

| Command | Purpose |
| --- | --- |
| `cargo run -- [path]` | Restore the saved projects or open the folder at `path`. |
| `cargo fmt --check` | Check formatting. |
| `cargo clippy --locked --all-targets -- -D warnings` | Lint with warnings denied. |
| `cargo test --locked` | Run the tests, including the headless UI and catalog checks. |

CI runs the same three checks on Linux, Windows and macOS (`ubuntu-latest`, `windows-latest`, `macos-latest`).

## Packaging and releases

Release artifacts are built by `.github/workflows/release.yml` from version tags (or a
`workflow_dispatch` dry run that only creates a Draft) and by the local scripts below. Versioning,
branches and the release process are in [docs/releasing.md](releasing.md).

- **Regenerate icons** (zero external Python dependencies): `python scripts/generate-icons.py`
  updates `assets/icons/saio-{128,256,512}.png`, `saio.ico` and `saio.icns` from the vector design
  in `assets/icons/saio.svg`. The transparent SVG contains solid-color paths with absolute
  `M`, `L`, `Q` and `Z` commands. The READMEs and the in-app brand emblem use the same SVG.
  The Windows ICO fits the logo to its canvas with uniform scaling and transparent gaps;
  PNG and ICNS assets keep the SVG canvas margins.
  Run `python -B scripts/test_generate_icons.py` to check transparency and packaged icons.
- **Windows**: `cargo build --release --locked` then `pwsh ./scripts/package-windows.ps1` produces
  `dist/saio-<ver>-x86_64-pc-windows-msvc.zip` and, when Inno Setup 6 (`ISCC.exe`) is installed,
  `dist/saio-<ver>-x86_64-setup.exe` (supporting both per-user and global installation).
- **macOS (Apple Silicon)**: `cargo build --release --locked` then `bash ./scripts/package-macos.sh`
  produces `dist/SAIO-<ver>-aarch64.dmg` (`SAIO.app` + `/Applications` link) and
  `dist/saio-<ver>-aarch64-apple-darwin.tar.gz`.
- **Linux (x64)**: `cargo build --release --locked` then `bash ./scripts/package-linux.sh` produces
  `dist/saio_<ver>_amd64.deb` and `dist/saio-<ver>-x86_64-unknown-linux-gnu.tar.gz`.

To cut a release, follow [docs/releasing.md](releasing.md): the version lives only in
`Cargo.toml`, a pushed `v<version>` tag publishes pre-releases directly, and stable releases wait
as a Draft for the maintainer to publish.

## Code

[`docs/architecture.md`](architecture.md#code-layout) maps the modules. A screen is a module
under `src/ui/` with a `State` and a `render` function called from `src/app.rs`. A project
screen (threads, tasks, runs, settings, setup) takes
`(app: &mut SaioApp, index: usize, window: &mut Window, cx: &mut Context<SaioApp>)`, where
`index` selects the open project. An app-level screen takes no index: `ui::inbox`,
`ui::skills`, `ui::instructions` and the command palette take `(app, window, cx)`, and `ui::app_settings`,
`ui::providers` and `ui::release_notes` take `(app, cx)`.
Screens use `Store` for data and never open the database themselves. The one worker that
does is `Runner::start`, which prepares a run off the UI thread with its own connection.
A screen that needs the runner takes it from `Ctx`, and tests build the app on a fake
backend (`run::fake`) so no client is started.

Product text goes in `i18n/<language>/<area>.json`, one file per area, with identical keys
and `{placeholders}` in English, Brazilian Portuguese and Spanish. The tests fail when a
key is missing or differs. Errors are machine-readable codes translated as
`error.<code>`. Use `theme::` helpers and its palette for styling, and `ui::widgets` for
form fields.

### Source files

A Rust source file aims for about 1000 lines and must stay at or under 1500; a test in
`src/main.rs` enforces the limit. A large file keeps `foo.rs` as the parent module and puts
cohesive children in `foo/` (for example `src/ui/workflows.rs` and `src/ui/workflows/canvas.rs`),
with its tests in `foo/tests.rs` or `foo/tests/`.

## Testing SAIO

Claude Code can report `subtype: "success"` with `is_error: true`. SAIO treats that as a
failed turn and pauses an active guide. Its error detail uses `errors`, or the `result` text
when there are no errors, with the usual sanitizing, redaction and length limit. The subtype
`success` is never used as an error label; without detail, the translated generic error is shown.

Tests use temporary project folders and need no provider credentials or paid calls. The
UI is exercised headless: tests run screens in every language and both themes without a
window, and drive the app through runs and close guards on fake backends. For a shell
change, also use two scratch projects with one scratch `SAIO_CONFIG_DIR`. Open one with
`cargo run -- <path>`, add the second in the sidebar, and launch another window with the
first path to check the locked entry. Close that second window and use the first window to
switch projects, test setup with copy-from, and close and reopen the saved session. See the
[contribution guide](../CONTRIBUTING.md) for repository workflow.
