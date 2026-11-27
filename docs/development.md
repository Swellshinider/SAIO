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
recent projects list and the language, away from the platform config directory. Use it to
try SAIO without touching your own list.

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
Screens use `Store` for data and never open the database themselves.

Product text goes in `i18n/<language>/<area>.json`, one file per area, with identical keys
and `{placeholders}` in English, Brazilian Portuguese and Spanish. The tests fail when a
key is missing or differs. Errors are machine-readable codes translated as
`error.<code>`. Use `theme::` helpers and its palette for styling, and `ui::widgets` for
form fields.

## Testing SAIO

Tests use temporary project folders and need no provider credentials or paid calls. The
UI is exercised headless: tests run each screen in every language and both themes without a
window. For UI changes also run the app and use it: create a project, copy settings from
another one, edit a task and a workflow, restart and compare. See the
[contribution guide](../CONTRIBUTING.md) for repository workflow.
