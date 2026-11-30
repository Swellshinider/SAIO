# Local development

SAIO is a single Rust crate. Cargo is the command interface.

## Requirements

- [Rust](https://rustup.rs/) stable, at least the version in `rust-version` in
  [`Cargo.toml`](../Cargo.toml).
- A platform with a graphics driver that wgpu supports. On Linux the Wayland and X11
  development packages are needed to build the window.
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

Without a path, SAIO opens the current folder. A folder without `.saio/` starts at setup.
Use two terminals with two different folders to compare two projects open at once. To
install the binary, run `cargo install --path .` and then `saio` from any project.

Set `SAIO_LOCALE` (`en`, `pt-BR` or `es`) to choose the starting language. The language
menu in the window overrides it. `SAIO_CONFIG_DIR` moves the per-user state, which is the
recent projects list, the language and the sidebar layout, away from the platform config
directory. Use it to try SAIO without touching your own list.

## Try a run by hand

The tests never start a real client, so a real run is a manual check. It calls the client
you signed in with, so it uses your subscription. Use a scratch repository:

1. Have `git` on the PATH, and the `claude` or `codex` client you want, signed in. Make a
   scratch folder, run `git init` and make one commit (a run needs a Git repository with a
   commit, and the project folder must be its top level). Set `SAIO_CONFIG_DIR` to a scratch
   folder so SAIO leaves your recent projects list alone, then `cargo run -- <scratch repo>`
   and create the project.
2. Under Settings, Providers, enable the client's provider. Switching it on runs the Test
   at once (press Test to repeat it). A run is refused with `provider_disabled` while the
   provider is off and with `provider_not_checked` until the client was found.
3. Under Settings, Agents, make a profile that uses it (for example a worker that may read
   and write), and under Workflows a workflow with that agent. Add a task.
4. Open Runs (or Run in the task editor), pick the task and the workflow and start.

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

## Try a question by hand

The [two-turn PowerShell probe](../scripts/probe-agent-question.ps1) calls the selected
installed client using its native sign-in. It can incur charges. Get approval for the
specific calls before running it. Use PowerShell 7 and an existing empty scratch directory.
Run one pair per client with its default home, then one pair per client with an alternate
home already signed in through the client. Keep the alternate homes outside the scratch
worktree and do not copy credentials into it.

```powershell
./scripts/probe-agent-question.ps1 -Client claude -Scratch <scratch-directory>
./scripts/probe-agent-question.ps1 -Client codex -Scratch <scratch-directory>
```

Add `-ProviderHome <signed-in-alternate-home>` for the override pairs. Each invocation
uses up to two paid turns. The probe reports versions, exit statuses, usage, and
transcript path patterns with session IDs and machine-specific path components removed.
It leaves the scratch worktree and any provider transcripts for inspection.

Compare the two cost and token results for Claude Code and record whether the resume
reports the turn or the entire session. Record the tested budget flag and any limit event
separately from reported cost. A larger second cost alone cannot establish cumulative
accounting. For Codex, check for a successful JSON resume with the requested schema,
whether the thread start event repeats, and whether workspace-write created its marker
before the read-only resume recorded a denied write and left its marker absent.
If a measurement is inconclusive, record it as such in the ADR before relying on it.

## Commands

| Command | Purpose |
| --- | --- |
| `cargo run -- [path]` | Run SAIO on a project folder. |
| `cargo fmt --check` | Check formatting. |
| `cargo clippy --locked --all-targets -- -D warnings` | Lint with warnings denied. |
| `cargo test --locked` | Run the tests, including the headless UI and catalog checks. |

CI runs the same three checks on Linux and Windows.

## Code

[`docs/architecture.md`](architecture.md#code-layout) maps the modules. A new screen is a
module under `src/ui/` with a `State` and a `show` function, called from `src/app.rs`.
Screens use `Store` for data and never open the database themselves. The one worker that
does is `Runner::start`, which prepares a run off the UI thread with its own connection.
A screen that needs the runner takes it from `Ctx`, and tests build the app on a fake
backend (`run::fake`) so no client is started.

Product text goes in `i18n/<language>/<area>.json`, one file per area, with identical keys
and `{placeholders}` in English, Brazilian Portuguese and Spanish. The tests fail when a
key is missing or differs. Errors are machine-readable codes translated as
`error.<code>`. Use `theme::` helpers and its palette for styling, and `ui::widgets` for
form fields.

## Testing SAIO

Tests use temporary project folders and need no provider credentials or paid calls. The
UI is exercised headless: tests run each screen in every language and both themes without a
window, and drive the app through a run (start, approval, success, close guard) on a fake
backend. For UI changes also run the app and use it: create a project, copy settings from
another one, edit a task and a workflow, restart and compare. See the
[contribution guide](../CONTRIBUTING.md) for repository workflow.
