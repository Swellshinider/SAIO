# Security and permission model

SAIO is a native desktop app and does not run agents yet. The requirements below
describe what the app guarantees today and what real workflows must add. The runner's Git
layer exists and is covered by tests ([Git and gh](#git-and-gh)), but no screen starts it. One local
operator controls each instance. See the [local architecture decision](adr/0007-local-solo-projects.md)
and the [native app decision](adr/0008-native-rust-desktop-app.md).

## Local access

The app opens no network port and makes no provider calls, so there is no listener to
protect. Each process owns one project and takes an exclusive lock on its data
directory, so two processes never write the same project. Project data lives in
`.saio/` inside the project and stays out of version control through its own
`.gitignore`. Validate every path at the filesystem boundary before reading or writing
it. If a local service is added later, bind it to loopback and protect state-changing
calls against requests from other origins.

The processes SAIO can start are a provider client's `--version`, with a fixed
argument, no input and a timeout (it runs from a neutral folder and finds the client
only on the PATH, because the project folder is untrusted and may hold a script with the
client's name), and the runner's `git` and `gh`, listed under [Git and gh](#git-and-gh).
SAIO also refuses links inside `.saio/` (the database, the lock, `runs` and `worktrees`),
so project content cannot make it write outside the data directory.

The runner ([specification](agents/runner.md), [ADR-0009](adr/0009-workflow-runner.md))
will add the native clients. Each one is found only on the PATH, never in the project
folder, and starts with an environment allowlist. Clients run in an agent's worktree, and
their prompt goes through standard input, never an argument. Every new process the app
starts is listed here before it ships.

## Git and gh

The project folder and its Git configuration are untrusted: a copied repository can carry
hooks, a file system monitor, filters and settings that run programs. The runner starts
these processes, from worker threads and never inside a database transaction:

| Process | When | Arguments | Constraints |
| --- | --- | --- | --- |
| `git rev-parse`, `git status --porcelain` | Starting a run | Fixed | Project folder. Reads only. Times out. |
| `git config --local --includes --name-only --get-regexp` | Before a command that could run a filter or merge driver | A fixed pattern for `filter.*` and `merge.*` keys | Reads the repository's configuration, runs nothing. |
| `git worktree add`, `remove`, `prune` | Making and removing a worktree | Branch and folder names that passed the name check, then `--` | Only under `.saio/worktrees/<run>/`. One at a time. |
| `git add -A`, `diff-index`, `commit --no-verify --no-gpg-sign -m <text>` | After a writer finishes | The text is one argument | Only inside a worktree. The author is the profile and `<id>@saio.invalid`. |
| `git reset --hard`, `git clean -ffdxq` | After a read-only role finishes | Fixed | Only inside a worktree. |
| `git merge --no-ff --no-edit --no-verify` | Integration, and the tree of a test pipeline | A full `refs/heads/...` name | Only inside a worktree. A conflict is aborted. |
| `git ls-remote --exit-code --heads -- origin <ref>` | Source control, reconciliation | The run branch | Only `origin`. Network. |
| `git push --no-verify -- origin <ref>:<ref>` | After the push approval | The run branch | Never forced. Network. |
| `git config --system\|--global --get-all` | Before a network call | `credential.helper`, `core.sshCommand` | Reads the operator's own files, never the repository's. |
| `gh pr list --head <branch> --state open --json number` | Source control, reconciliation | The run branch | Network. |
| `gh pr create --head <branch> --title=<title> --body-file -` | After the pull request approval | The title is one `--title=` argument and the body goes on standard input | Network. |

Every one of them:

- **Is found only on the PATH**, in absolute entries outside the project folder, never in
  the project folder or the current directory (`NoDefaultCurrentDirectoryInExePath=1`).
  It runs as a direct executable, not through `cmd` or a shell, so no task, title or
  branch text reaches a shell.
- **Starts with an environment allowlist**: `PATH`, the system and temporary folders, the
  home variables Git and `gh` use to find the operator's own configuration, `SSH_AUTH_SOCK`
  and, for `gh` only, its sign-in variables (`GH_TOKEN`, `GITHUB_TOKEN`, their enterprise
  forms, `GH_HOST`, `GH_CONFIG_DIR`). `GIT_TERMINAL_PROMPT=0`, an empty `GIT_ASKPASS` and
  `GH_PROMPT_DISABLED=1` mean no credential prompt. Standard input is null, except for the
  body of `gh pr create`. Standard error is dropped and standard output is read to a
  limit, and none of it is stored: events carry codes and numbers only.
- **Runs with a timeout** and, on Windows, kills the process tree.
- **Has the code-running settings overridden**: `core.hooksPath` points at an empty
  folder SAIO owns (if anything is found in it, Git is not started), `core.fsmonitor=false`,
  `protocol.ext.allow=never`, `GIT_ALLOW_PROTOCOL=file:https:http:ssh` (no `ext::` and no
  `git://` with its proxy command), `commit.gpgsign=false`, `gc.auto=0` and
  `maintenance.auto=false`. Hooks are also skipped with `--no-verify`. Attributes are read
  from the empty tree (`GIT_ATTR_SOURCE`, Git 2.40 and later), so a `.gitattributes` in the
  repository cannot attach a filter program to a file or a custom merge driver. Because
  `$GIT_DIR/info/attributes` is still read, every `filter.<name>.clean|smudge|process`
  and `merge.<name>.driver` that the repository's own configuration defines is blanked
  with `-c` (and `filter.<name>.required` turned off) before a command that could run
  one: an empty filter does nothing and an empty merge driver is the built-in merge. `gh`
  gets the settings above through `GIT_CONFIG_COUNT` for the `git` it starts.
- **Uses the operator's credential helpers and ssh command, not the repository's.** For
  the two network calls the repository's `credential.helper` is cleared and replaced by
  the ones in the user and system configuration, and `GIT_SSH_COMMAND` is the user's
  `core.sshCommand` or plain `ssh`.
- **Gets only checked names.** Run, node and task ids, and branches, are lowercase letters,
  digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..`, no `.lock` ending
  and at most 64 characters, are passed after `--` where Git accepts it, and a worktree
  path is made only under `.saio/worktrees/<run>/`, refusing a link at any step on the way.

What remains exposed, and is not neutralized:

- Before Git 2.40 the attribute source is ignored, so a `.gitattributes` in the repository
  can still name a filter or merge driver. The blanking above covers the repository's
  `.git/config` and what it includes, not a per-worktree `config.worktree`, nor a driver
  that a `diff` command would use (SAIO runs no `git diff`). Use a recent Git and a
  repository you trust.
- A repository's other configuration is still read: `url.<base>.insteadOf`, `http.proxy`,
  `remote.origin.*` and anything else Git reads and runs that this list does not name.
  The remote that receives the push is the repository's
  `origin`, and the push needs the operator's approval.
- A credential helper that only the repository's configuration names is not used, so a
  push to such a remote fails with `push_failed`.
- `safe.directory` is not set: a repository owned by another user is refused as
  `not_a_git_repo`.
- On Linux and macOS only the child is killed on a timeout, not what it started. On
  Windows the whole tree is.
- Large-file filters (such as Git LFS) are not applied, because attributes are ignored.
  An LFS project gets pointer files in its worktrees.
- An agent that runs in a worktree can write its `.git` file and its worktree's Git
  configuration. The client's sandbox, not SAIO's Git layer, limits that.

## Roles and permissions

The local operator can manage the project and decide approvals. The earlier
team role matrix belongs to the [historical contract design](agents/contracts.md#authorization).
Agents get explicit capabilities determined by their profile, project policy,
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
authentication only through the provider's supported client and mechanisms.

## Sandbox

Real agent tools require isolated execution. Use separate worktrees for
concurrent writers and control filesystem access, network, environment,
resources and process lifetime. Deny host filesystem and Docker socket access
by default. The runner isolates with a worktree per agent instance and the
client's own sandbox and permission controls, which the runner configures from
the profile and the tool policy. A permission the client cannot enforce is
refused when the run starts and is never silently dropped. Container isolation
is not part of the first runner. The app without a runner needs only the Rust
toolchain.

## Approvals

Keep human approval for sensitive effects such as expanding tool access,
pushing changes and merging a pull request. Record the requested action and
scope, the local operator's decision and the time. An approval covers the
stated action once.

## Audit

Record important decisions and side effects with the project, run and actor
(operator, agent or system). Retain this history with the owning project and
redact secrets. Record base commits and detect drift before integrating agent
changes. Preserve deterministic test results and reject malformed
machine-readable artifacts at the workflow boundary.
