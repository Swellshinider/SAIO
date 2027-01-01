# Security and permission model

SAIO is a native desktop app that runs workflows on the native Claude Code, Codex and
Antigravity clients. This page and the ones below describe what the app guarantees. Runs and
conversations use the runner's Git layer and client adapters, and the tests cover them with a
fake client. One local operator controls each instance (see the
[process model](architecture.md#process-model)).

- [Git and gh](security/git.md#git-and-gh): the `git` and `gh` processes and how a hostile
  repository configuration is contained.
- [Agent clients and test commands](security/agent-processes.md#agent-clients-and-test-commands):
  the native clients of a run, their environment, logs and redaction.
- [Interactive sessions](security/sessions.md#interactive-sessions): conversations, permission
  modes, the effect gate, attachments, skills and known gaps.
- [Verified clients](security/verified-clients.md#verified-clients): the client builds checked
  by hand, and how to verify one.

## Local access

The app opens no network port and makes no calls to hosted providers, so there is no listener to
protect. Direct outbound HTTPS/HTTP requests are limited to:

- opt-out auto-update checks and downloads against allowlisted GitHub Releases hosts (see
  [Auto-updates and packaged releases](#auto-updates-and-packaged-releases));
- **Test** on a local server provider: `GET /v1/models` to the loopback address the operator saved
  ([local servers](security/agent-processes.md#local-servers)), with no proxy, no redirect, a 5
  second timeout and a body of at most 1 MiB, of which at most 200 model ids that pass the model
  name check are kept;
- workflow `HttpRequest` and `DiscordWebhook` nodes executed through the runner backend against
  explicitly configured per-project authorized destinations (`ProjectDestination`), with no
  redirects, a 30 second timeout, a 2 MiB response cap and origin-escape checks. Discord webhooks
  accept only `https://discord.com/api/webhooks/` and `https://discordapp.com/api/webhooks/`.
  Secrets referenced by destinations are stored encrypted via OS facilities (Windows DPAPI under
  `.saio/secrets/`, macOS Keychain via `security -i`, or Linux keyring via `secret-tool`) and are
  never written to workflow JSON, logs, prompts, or diffs.

A process may own several projects, each with an exclusive lock on its data directory. A locked
entry starts no workers and opens no store. Closing an owned project waits for workers that can
write its state (including run-preparation threads) before releasing the lock. Project data lives
in `.saio/` inside the project and stays out of version control through its own `.gitignore`.
Validate every path at the filesystem boundary before reading or writing it, rejecting backslashes
and symlinks at every path component. Non-Git workflows isolate execution inside
`.saio/workspaces/<run_id>/` respecting `denied_paths` and apply writes according to each node's
`FileOutputPolicy` (`RunOnly`, `AwaitDiffReview`, or `AutoWrite`). The app binds no socket, so no
other process or web page can send it requests.

The processes SAIO can start are:

- a provider client's `--version`, with a fixed argument, no input and a timeout (it runs from
  a neutral folder and finds the client only on the PATH, because the project folder is
  untrusted and may hold a script with the client's name), and the call that stops it;
- a native client asked for its subscription limits or available model catalog, with fixed
  arguments, no model turn and a timeout (see
  [Subscription usage query](security/agent-processes.md#subscription-usage-query) and
  [Model catalog discovery](security/agent-processes.md#model-catalog-discovery));
- the runner's `git` and `gh`, listed under [Git and gh](security/git.md#git-and-gh);
- hardened `Command` and `GitHub` workflow nodes started through `src/run/process.rs` with PATH
  filtering excluding the project folder, an allowlisted environment, `GIT_TERMINAL_PROMPT=0`
  and `core.hooksPath` neutralization for `git`/`gh`, command denylist checks, and the step's
  timeout when one is set (none by default); cancelling the run stops them;
- OS secret store commands (`security -i` / `find-generic-password` / `delete-generic-password`
  on macOS and `secret-tool` on Linux) for per-project secrets;
- the native clients of runs and [conversations](security/sessions.md#client-adapters), test
  commands and the call that stops them, listed under
  [Agent clients and test commands](security/agent-processes.md#agent-clients-and-test-commands);
- the SAIO executable itself as `saio --memory-mcp <project folder>`, the stdio server of the
  [project memory](architecture.md#project-memory) tools that a native client starts when the
  tool is on (see [Project memory](security/sessions.md#project-memory));
- the SAIO executable itself as `saio --config-mcp <config_dir> <project_root>`, the stdio server
  of the `/config` tools that a native client starts only in `/config` conversations (reads stdio
  only, opens no socket, enforces symlink checks on the config and project directories, validates
  every write through `Store`, and never reads or writes secret values; see
  [SAIO Config and Help modes](security/sessions.md#saio-config-and-help-modes));
- the SAIO executable itself as `saio --subagent-mcp <project_root> <thread_id> <token>`, the
  stdio server for delegated subagents in `ChatMode::Project` conversations (reads stdio only,
  opens no socket, communicates with `ThreadSupervisor` through atomic, symlink-checked IPC files
  under `.saio/sessions/<thread_id>/subagent_ipc/` authenticated by a per-session 128-bit token,
  never attaches itself to child subagents, and enforces monotone permission narrowing; see
  [Delegated subagents](security/sessions.md#delegated-subagents));
- the updater's hand-off when the operator applies a staged update: the verified Windows
  installer with fixed arguments or the SAIO executable after a portable swap (see
  [Auto-updates and packaged releases](#auto-updates-and-packaged-releases)).

SAIO also refuses links inside `.saio/` (the database, the lock, `runs`, `worktrees`, `workspaces`, `secrets`, `memory` and
`sessions`), so project content cannot make it write outside the data directory. A conversation's
folder under `sessions/` is used only when its id is a plain folder name, and the files SAIO writes
there replace whatever has their name.

The [runner](agents/runner.md) starts the native clients. Each one is found only on the PATH, never in the project
folder, and starts with an environment allowlist. Clients run in an agent's worktree, and
their prompt goes through standard input, never an argument. Every process the app starts is
listed here or in a table linked here.

## Safe Markdown

Agent messages and expanded reasoning summaries in conversations (`ThreadItemKind::AgentMessage`,
`ThreadItemKind::Reasoning`) and in a run card's activity (`Entry::Text`, `Entry::Thinking`), the
Skills preview and release notes render through SAIO's own Markdown parser and GPUI renderer,
`src/ui/markdown.rs`. A general Markdown widget with HTML, image or link handlers could open
URLs, read local paths or run HTML from untrusted text, so the renderer enforces these rules by
construction:

- **Sanitized input only.** Text is redacted and stripped of ANSI escapes, control characters
  and invisible or bidirectional format characters before it reaches the renderer.
- **Structural and typographic subset.** Headings (`#` to `######`), paragraphs, bold, italic
  (guarded at word boundaries for `_`, so `snake_case` stays intact), strikethrough, inline
  code, fenced code blocks (unclosed streaming fences included, with a Copy button), ordered,
  unordered and nested lists with task checkboxes, blockquotes, horizontal rules and GFM tables.
- **No HTML.** Raw HTML tags are never parsed or interpreted and render as literal text.
- **No images or resource loads.** `![alt](url)` never reads a local file or fetches a URL; it
  renders as inert muted text `[alt] (url)`.
- **No clickable links.** `[label](url)` never creates an interactive link or opens a URL; it
  renders as inert text `label (url)`, so a destination cannot be hidden.
- **Bounded parsing.** Input over 64 KiB, more than 256 top-level blocks, nesting deeper than 4,
  or a table over 12 columns or 64 rows falls back to plain text.
- **Plain-text surfaces.** Operator and queued messages, tool inputs and outputs, file diffs,
  raw logs, approval descriptions and targets, agent questions, plan items, reports and errors
  render as plain text, never as Markdown.

## Roles and permissions

The local operator can manage the project and decide approvals. There are no user
accounts or roles beside the operator. Agents get explicit capabilities determined by their profile, project policy,
workflow stage and applicable approval. System policy bounds the result.
Enforce it in the runtime and tools. The UI can display policy decisions.

An agent may request additional capabilities. Ambiguous or unauthorized
actions fail closed. Repository content is untrusted input and cannot raise
permissions or override instructions from the runtime. Keep writable paths,
shell commands, network access, Git actions and secret use within explicit
limits.

## Secrets

Store credentials outside project settings, using an encrypted store or a
provider-supported native mechanism. Resolve only the credentials needed for
the action. Keep values out of logs, artifacts and the UI. Cloning project
settings excludes both credentials and references. Use native subscription
authentication only through the provider's supported client and mechanisms. The app-wide
provider configuration in `<config_dir>/saio.db` holds only the enabled flag and the client
check result and version. SAIO never reads or stores provider credentials there or anywhere
else.

## Sandbox

Real agent tools require isolated execution. Use separate worktrees for
concurrent writers and control filesystem access, network, environment,
resources and process lifetime. Deny host filesystem and Docker socket access
by default. The runner isolates with a worktree per agent instance and the
client's own sandbox and permission controls, which the runner configures from
the profile and the tool policy. A permission the client cannot enforce is
refused when the run starts and is never silently dropped. The one exception is a profile
the user gives a guarded shell ("Shell with best-effort rules"), where the file, path and Git
rules the shell could get around become text rules, and destructive commands are denied to
Claude Code and Antigravity in a workflow and asked of the operator in a conversation. Container isolation
is out of scope: it would need Docker and a way to sign the client in inside the
container.

## Approvals

How far an agent or a workflow goes is the operator's choice. SAIO imposes no behaviour
restriction of its own beyond what a client cannot hold and a few accepted limits; the rest
is each user's configuration. By default a profile leaves commit, push and pull requests to
the operator (Manual), and a source control step asks before it pushes, opens a pull request
and merges it. The operator sets each Git action of a profile to Autonomous, sets a step to
skip those approvals, to merge with a chosen method and to force push with a lease, and
chooses in the tool policy whether SAIO's own Git runs the repository's hooks and signs
commits. A conversation's Push and Open pull request buttons act at the operator's click.
Record the requested action and
scope, the local operator's decision and the time. An approval covers the
stated action once. An answer to an agent's question is not an approval: it adds no
permission, and the agent keeps the controls it started with.

## Audit

Record important decisions and side effects with the project, run and actor
(operator, agent or system). Retain this history with the owning project and
redact secrets. Record base commits and detect drift before integrating agent
changes. Preserve deterministic test results and reject malformed
machine-readable artifacts at the workflow boundary.

## Task automation and CI sync

Per-project task automation (`src/run/automation.rs`) and pull request CI/base-branch sync enforce
fail-closed local boundaries:

- **Boot-paused automation.** Opening a project whose saved `AutomationConfig` has `enabled = true`
  starts `AutomationHandle` in `Paused { reason: "reopened" }`. Automated runs never start on app
  launch until the operator clicks **Resume**.
- **One claim per task.** A picker start checks that the task is still open and not in the run
  queue, in the transaction that marks it in progress. The picker does not offer queued tasks. A
  workflow with a Task Picker step refuses any start without a task.
- **Read-only AI Task Picker.** `task_picker_profile` forces `AgentPermissions::read_only()` (no
  file writes, file deletion, shell, network or Git mutations) and `TaskPickReport.v1` output
  validation, while `task_picker_policy` strips all custom tools. Task data and optional picker
  criteria are bounded and nonce-delimited as untrusted text, and any `task_id` that does not match
  an existing `Open` task fails closed with `invalid_task_pick`. Activity log reasons and stored
  picker prompts pass through secret redaction.
- **Safe fast-forward base branch sync.** When a `SourceControl` step has `update_base_branch`
  enabled, SAIO fetches `refs/heads/<base_branch>` into `FETCH_HEAD` after the pull request
  merges and fast-forwards only when local `<base_branch>` is an ancestor of `FETCH_HEAD`. When
  the repository checkout is on `base_branch`, it runs `git merge --ff-only --no-overwrite-ignore`
  only if the working tree is clean, not mid-merge/rebase, and has no colliding local gitignored
  files. When checked out on another branch, it fast-forwards `refs/heads/<base_branch>` via
  `git update-ref` without touching the working tree. Dirty working trees, colliding ignored
  files, diverged branches and detached HEAD states skip the sync cleanly and log a `Warning`
  event without discarding or rewriting local changes.

## Auto-updates and packaged releases

SAIO's auto-updater (`src/update.rs`) uses an isolated `UpdateBackend` boundary (faked in all automated tests) and enforces strict
fail-closed rules for its direct HTTPS client (`ureq` with `rustls` and OS trust verification):

- **Allowlisted HTTPS hosts only.** Every request and every redirect hop (up to 5) must use
  `https://` with no embedded credentials or custom ports and an exact host match in
  `api.github.com`, `github.com`, `objects.githubusercontent.com`, or
  `release-assets.githubusercontent.com`. Non-matching hosts fail closed with `update_unsafe_url`.
- **Channel-bound release selection.** The check reads GitHub's `/releases?per_page=10` (capped at
  1 MiB), skips drafts and unparsable tags, and only offers a release on the installed build's
  [update channel](releasing.md#update-channels), so stable builds never see pre-releases.
- **Zero telemetry or project leakage.** Requests carry only `User-Agent: SAIO/<version>` and
  `Accept`. No project data, paths, provider settings, or credentials are sent. Startup checks can
  be disabled anytime in **App Settings → Updates**.
- **Mandatory SHA-256 verification and safe staging.** Before any downloaded package is extracted
  or launched, SAIO fetches `SHA256SUMS.txt` (capped at 256 KiB), parses the exact matching asset
  digest, downloads the artifact (capped at 256 MiB) into symlink-checked
  `<config_dir>/updates/<version>/`, and verifies its SHA-256 digest (`update_checksum_mismatch`
  deletes the file immediately). `.zip` and `.tar.gz` extraction rejects path traversal (`..`),
  absolute paths, symlinks, hardlinks, and oversized entries.
- **Untrusted release notes.** Release bodies are sanitized (`sanitize_multiline`, capped at 64
  KiB) and rendered exclusively through [safe Markdown](#safe-markdown), with no HTML, no remote
  images, and inert links.
- **Safe handoff and privilege boundary.** Restarting to apply a staged update runs through SAIO's
  `Quit` close guard so active runs, conversation turns, and `.saio/lock` finish reconciling first.
  Windows Inno Setup upgrades re-verify the installer digest and spawn it directly (no shell) with
  `/SILENT /CLOSEAPPLICATIONS /RELAUNCHSAIO=1` (Windows prompts UAC only for global/all-users
  installs). Portable installs re-verify the extracted binary's SHA-256, copy it completely into a
  unique `create_new` sibling temporary file on the same filesystem, and swap via same-directory
  renames before spawning the new executable. System-managed Linux `.deb` installs never invoke
  `sudo`; SAIO displays the verified `.deb` path and a copyable POSIX-quoted `sudo apt install`
  command. Staging and cache writes always create unique temporary files with `create_new(true)` so
  pre-existing symlinks cannot be followed.
- **Release provenance.** Every GitHub Release built by `.github/workflows/release.yml` ships
  `SHA256SUMS.txt`, `saio-update-manifest.json` and GitHub SLSA Build Provenance Attestations
  (`gh attestation verify <file> -R Swellshinider/SAIO`). Release binaries are unsigned:
  there is no Windows Authenticode certificate.
