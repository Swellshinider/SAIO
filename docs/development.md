# Local development

SAIO is a single Rust crate. Cargo is the command interface.

## Requirements

- [Rust](https://rustup.rs/) stable, at least the version in `rust-version` in
  [`Cargo.toml`](../Cargo.toml).
- A platform with GPU graphics support for GPUI (DirectX on Windows,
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
  temporary PATH under the name `claude`, `codex`, `agy` or a test command. It reads standard input
  and prints what a scenario says, so the real process path runs on Linux and Windows. The
  installed `claude`, `codex` and `agy` are never started, and no test makes a provider call.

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
zoom, the sidebar layout and the app database `saio.db` (the enabled providers and their client check),
away from the platform config directory. Use it to try SAIO without touching your own list or
your own provider settings.

## Try a run by hand

The tests never start a real client, so a real run is a manual check. It calls the client
you signed in with, so it uses your subscription. Use a scratch repository:

1. Have `git` on the PATH, and the `claude`, `codex` or `agy` client you want, signed in. Make a
   scratch folder, run `git init` and make one commit (a run needs a Git repository with a
   commit, and the project folder must be its top level). Set `SAIO_CONFIG_DIR` to a scratch
   folder so SAIO leaves your recent projects list alone, then `cargo run -- <scratch repo>`
   and create the project.
2. Open App Settings from **Settings** (sidebar footer or rail), go to Providers and enable the
   client's provider. It applies to every project. Switching it on runs the Test
   at once (press Test to repeat it). A run is refused with `provider_disabled` while the
   provider is off and with `provider_not_checked` until the client was found.
3. Open **Agents** in the sidebar to create or edit a global profile that uses that provider
   (for example a worker that may read and write), and open **Workflows** in the sidebar to
   create a global workflow with that agent. Add a task in the project.
4. Choose **Start run** in the command palette (`Ctrl+K`), or **Run** in the task editor, pick
   the task and the workflow and start. The run opens as a conversation.

For a workflow with a plan and an approval gate, choose **Request changes**, enter the adjustment
and send it. Choose the agent step when the gate has several eligible targets. Check that the
planner receives the feedback and revises the plan, and that building waits for approval of that
revision. Repeat from a gate blocked by **Reject**, and check the same cycle in a run card inside
a conversation. Previous usage stays in the run's totals.

The default tool policy is strict on purpose (network off, paths such as `/etc/**`,
`~/.ssh/**`, `**/.env` and `**/.git/**` and commands such as `sudo *` denied). SAIO refuses to start a run
whose client cannot enforce what the profile and the policy ask for, instead of dropping the
control. So a Claude Code agent without a shell (read and write) runs with the defaults. An
agent with a shell needs every permission, no denied path and an open network in the
policy (or a guarded shell, whose rules are best effort), and Codex cannot enforce denied paths or commands, so it is refused until you empty
both lists under Limits and tools (Antigravity needs only
the denied paths empty). To let a read-only Claude Code agent run a command such as `cargo test`, add it as a tool under
Project settings → Limits and tools and tick the agent under **Allowed agents**. The table under
[Permissions](agents/agent-execution.md#permissions) lists what each client can enforce. The run ends
on the local branch `saio/<task>-<run>`, and a push or a pull request waits for your
approval. Worktrees live in `.saio/worktrees/` while the run is active.

## Commands

| Command | Purpose |
| --- | --- |
| `cargo run -- [path]` | Restore the saved projects or open the folder at `path`. |
| `cargo fmt --check` | Check formatting. |
| `cargo clippy --locked --all-targets -- -D warnings` | Lint with warnings denied. |
| `cargo test --locked` | Run the tests, including the headless UI and catalog checks. |
| `cargo clean` | Remove `target/` build, test, and documentation artifacts. |

CI runs `cargo fmt --check` on Linux, and clippy and the tests on Linux and Windows.

### Cleanup

- **Scratch directories**: remove any temporary repositories, `SAIO_CONFIG_DIR` folders, or scratch
  subdirectories created during tests or manual checks, and check `git status` so no stray
  untracked files remain.
- **Local packages**: remove local packages in `dist/` after verifying them.
- **Cargo build artifacts**: leave `target/` intact so incremental builds reuse compiled
  dependencies and caches. Cleaning `target/` with `cargo clean` (or targeted flags such as
  `cargo clean -p saio`, `cargo clean --doc`, or `cargo clean --release`) is a manual step when
  you want to reclaim disk space.

## Packaging and releases

The [releasing guide](releasing.md) covers [local packaging](releasing.md#local-packaging),
icon generation, versions and the release process.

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

Product text goes in `i18n/<language>/<area>.json`, one file per area, under the
[translation rules](../CONTRIBUTING.md#translations). Errors are machine-readable codes
translated as `error.<code>`. Use `theme::` helpers and its palette for styling, and
`ui::widgets` for form fields.

Lengths follow the interface zoom. UI files import `theme::px`, a rem-based length, in place
of the `gpui_kit` pixel one, and a test in `src/main.rs` checks it. Where window pixels are
required (resizable panels, painting, hit testing) use `theme::pixels`, and compare window
widths with layout breakpoints through `theme::viewport_width`.

Confirming the operator's own action is always a modal. A screen keeps the pending question in
its `State` and returns the `confirm::dialog` for it from its `render_confirm`. The shell draws
the dialog over the window, confines keyboard focus to it and suspends navigation shortcuts.
Escape, a click outside and the back button dismiss the question without taking the action.
Approvals and questions from agents stay in the conversation and run streams.

### Source files

A Rust source file aims for about 1000 lines and must stay at or under 1500; a test in
`src/main.rs` enforces the limit. A large file keeps `foo.rs` as the parent module and puts
cohesive children in `foo/` (for example `src/ui/workflows.rs` and `src/ui/workflows/canvas.rs`),
with its tests in `foo/tests.rs` or `foo/tests/`.

## Testing SAIO

Tests use temporary project folders and need no provider credentials or paid calls. The
UI is exercised headless: tests run screens in every language and both themes without a
window, and drive the app through runs and close guards on fake backends. Automated anti-drift
tests in `src/saio_help/tests.rs` and `src/config_mcp/tests.rs` verify that the embedded `/help`
guide (`src/saio_help.rs`) and `/config` tool registry (`src/config_mcp/`) cover SAIO's core
enums, screens, workflow node kinds, triggers, and tools; review both whenever user-facing
screens, settings, shortcuts, slash commands, workflow steps, triggers, or configuration schemas
change. For a shell
change, also use two scratch projects with one scratch `SAIO_CONFIG_DIR`. Open one with
`cargo run -- <path>`, add the second in the sidebar, and launch another window with the
first path to check the locked entry. Close that second window and use the first window to
switch projects, test setup with copy-from, and close and reopen the saved session. See the
[contribution guide](../CONTRIBUTING.md) for repository workflow.

Client builds are verified by hand, with the procedures under
[Verified clients](security/verified-clients.md#verify-a-client-build-for-conversations).
