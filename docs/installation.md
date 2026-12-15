# Installation

## Requirements

- [Git](https://git-scm.com/) 2.40 or later on your `PATH`.
- [Claude Code](https://claude.com/claude-code), [Codex](https://openai.com/codex/) or
  [Antigravity CLI](https://antigravity.google/) (`agy` `1.5.x`), installed and signed in.
- [GitHub CLI](https://cli.github.com/) (`gh`), only to open pull requests.
- A system with GPU graphics: DirectX on Windows, Metal on macOS (13 or later, Apple
  Silicon), Vulkan on Linux.

Chat is [checked](security/verified-clients.md) on Windows with Claude
Code `2.1.x` and Codex `0.172.x`, and is not verified on macOS and Linux.
Workflow runs work on Windows, macOS and Linux.

## Install

Download a file from [GitHub Releases](https://github.com/Swellshinider/SAIO/releases).

### Windows (x64)

- **Installer:** run `saio-<version>-x86_64-setup.exe`. Choose **Install for me only** (no
  administrator rights) or **Install for all users**, and optionally add `saio` to `PATH`.
- **Portable:** extract `saio-<version>-x86_64-pc-windows-msvc.zip`.

### macOS (Apple Silicon)

- **App:** open `SAIO-<version>-aarch64.dmg` and drag **SAIO** to Applications.
- **Portable command line:** extract `saio-<version>-aarch64-apple-darwin.tar.gz`.

### Linux (x64)

- **Debian and Ubuntu:** `sudo apt install ./saio_<version>_amd64.deb`.
- **Portable:** extract `saio-<version>-x86_64-unknown-linux-gnu.tar.gz`. It needs the
  graphics and windowing libraries that the `.deb` package declares.

## First launch

The binaries are unsigned, so Windows SmartScreen or macOS Gatekeeper may ask for
confirmation.

## Verify a download

Every release includes `SHA256SUMS.txt` and GitHub build provenance attestations:

```sh
gh attestation verify <file> -R Swellshinider/SAIO
```

## Updates

SAIO checks GitHub Releases and shows an **Update** button in the title bar when a newer
version is available. Downloads are verified against `SHA256SUMS.txt`.

| You installed | Applying an update |
| --- | --- |
| Windows installer or a portable archive | SAIO applies it and restarts |
| macOS `.dmg` | SAIO opens the downloaded `.dmg` for you to install |
| Linux `.deb` | SAIO shows the `apt` command to run |

A stable build is offered stable releases. A pre-release build (`alpha`, `beta`, `rc`) is
also offered newer pre-releases of the same or a more stable stage. See
[update channels](releasing.md#update-channels).

## Build from source

You need [Rust](https://rustup.rs/) stable, at least the `rust-version` in
[`Cargo.toml`](../Cargo.toml). Linux also needs the development libraries listed in the
[development guide](development.md#requirements).

```sh
git clone https://github.com/Swellshinider/SAIO.git
cd SAIO
cargo install --path .
```

## Uninstall

| You installed with | To remove |
| --- | --- |
| Windows installer | Uninstall **SAIO** from Installed Apps |
| macOS `.dmg` | Move `SAIO.app` to the Trash |
| Linux `.deb` | `sudo apt remove saio` |
| Portable archive | Delete the extracted files |
| Cargo | `cargo uninstall saio` |

Uninstalling keeps your data.

## Where your data lives

**In each project**, the `.saio/` folder holds its tasks, conversations, runs and settings.

**Per user**, one folder holds your recent and open projects, preferences, enabled providers,
skills, instructions and downloaded updates:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\SAIO` |
| macOS | `~/Library/Application Support/SAIO` |
| Linux | `$XDG_CONFIG_HOME/saio`, or `~/.config/saio` |

Set `SAIO_CONFIG_DIR` to use another folder.

To erase everything, delete both folders. Branches named `saio/...` that conversations and
runs create stay in your repository; list them with `git branch --list "saio/*"`, then run
`git worktree prune`.
