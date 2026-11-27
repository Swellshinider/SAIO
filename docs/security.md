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
hooks, a file system monitor, filters, merge drivers, remote programs and settings that
run programs. The runner starts these processes, from worker threads and never inside a
database transaction (starting a run, `prepare`, asks Git on its caller's thread, for up
to a minute per question, so a screen must call it off its UI thread):

| Process | When | Arguments | Constraints |
| --- | --- | --- | --- |
| `git rev-parse`, `git status --porcelain` | Starting a run | Fixed | Project folder. Reads only. Times out after a minute. |
| `git config --show-scope --includes --list --name-only` | Before a command that could reach what the repository defines | Fixed | Reads the repository's configuration (its file, what it includes, the worktree's), runs nothing. |
| `git worktree add`, `list`, `prune` | Making and removing a worktree | Branch and folder names that passed the name check, then `--` | Only under `.saio/worktrees/<run>/`. One at a time. |
| `git add -A`, `diff-index`, `commit --no-verify --no-gpg-sign -m <text>` | After a writer finishes | The text is one argument | Only inside a worktree SAIO made and has checked. The author is the profile and `<id>@saio.invalid`. |
| `git reset --hard`, `git clean -ffdxq` | After a read-only role finishes | Fixed | Only inside a worktree SAIO made and has checked. |
| `git merge --no-ff --no-verify --no-verify-signatures --no-gpg-sign` | Integration, and the tree of a test pipeline | A full `refs/heads/...` name | Only inside a worktree SAIO made and has checked. A conflict is aborted. |
| `git remote get-url [--push] -- origin` | Source control | Fixed | Reads the repository's configuration. |
| `git ls-remote --exit-code --heads --upload-pack=git-upload-pack -- <url> refs/heads/<branch>` | Source control, reconciliation, before any approval | The run branch | Read only. Network. |
| `git push --no-verify --no-signed --receive-pack=git-receive-pack -- <url> <ref>:<ref>` | After the push approval | The run branch | Never forced. Network. |
| `git config --system\|--global --includes --get-regexp` and `--get-all` | Before a network call | `credential.*helper` and `core.sshCommand` | Reads the operator's own files, never the repository's. |
| `gh pr list --head <branch> --state open --json number` | Source control, reconciliation, before any approval | The run branch | Read only. Network. |
| `gh pr create --head <branch> --title=<title> --body-file -` | After the pull request approval | The title is one `--title=` argument and the body goes on standard input | Network. |

Every one of them:

- **Is found only on the PATH**, in absolute entries outside the project folder (compared
  with links resolved, without a `\\?\` prefix and, on Windows, ignoring case), never in
  the project folder or the current directory (`NoDefaultCurrentDirectoryInExePath=1`). It
  runs as a direct executable, not through `cmd` or a shell, so no task, title or branch
  text reaches a shell. What it starts gets a `PATH` rebuilt the same way, so a program
  the project plants in a relative or project entry is not found by it either.
- **Starts with an environment allowlist**: the system and temporary folders, the home
  and `XDG_*` variables Git and `gh` use to find the operator's own configuration,
  `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` (a keyring on Linux), `SSH_AUTH_SOCK`,
  `LANG`, the proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and the
  lower case forms, which may carry the operator's own proxy credentials) and
  `SSL_CERT_FILE` and `SSL_CERT_DIR`. For `gh` only, `GH_HOST` and `GH_CONFIG_DIR`. **No
  `GIT_*` variable and no token is passed on**: `GH_TOKEN`, `GITHUB_TOKEN` and the
  enterprise forms are not forwarded, because `gh` starts `git` and a token in the
  environment would reach everything that `git` runs. The operator signs in with
  `gh auth login`, which keeps the sign-in in `gh`'s own configuration. `GIT_TERMINAL_PROMPT=0`,
  an empty `GIT_ASKPASS` and `GH_PROMPT_DISABLED=1` mean no credential prompt. Standard
  input is null, except for the body of `gh pr create`. Standard error is dropped and
  standard output is read to a limit (where an answer depends on all of it, output beyond the limit is a failure, never a guess), and
  none of it is stored: events carry codes and numbers only.
- **Runs with a timeout** and, on Windows, kills the process tree.
- **Has the code-running settings overridden**, for every command that could reach them:
  - `core.hooksPath` points at an empty folder SAIO owns (if anything is found in it, or it
    is a link, Git is not started, and starting a run fails with `git_setup_unsafe`),
    `core.fsmonitor=false`, `protocol.ext.allow=never`,
    `GIT_ALLOW_PROTOCOL=file:https:http:ssh` (no `ext::` and no `git://` with its proxy
    command), `commit.gpgsign`, `tag.gpgsign` and `push.gpgsign` off, `gc.auto=0` and
    `maintenance.auto=false`. Hooks are also skipped with `--no-verify`.
  - **Signatures are never checked.** `merge.verifySignatures=false` (and
    `--no-verify-signatures`), `gpg.program`, `gpg.openpgp.program`, `gpg.x509.program`,
    `gpg.ssh.program` and `gpg.ssh.defaultKeyCommand` are blank, so a commit that carries a
    forged `gpgsig` header cannot make Git start the repository's program.
  - **Attributes** are read from the empty tree (`GIT_ATTR_SOURCE`, Git 2.40 and later), so
    a `.gitattributes` in the repository cannot attach a filter or a merge driver to a file.
    `$GIT_DIR/info/attributes` is still read, so the repository's own configuration is
    listed (its file, what it includes, and the worktree's `config.worktree`) and every
    `filter.<name>.clean|smudge|process` is blanked, with `filter.<name>.required` turned
    off (an empty filter does nothing), and every `merge.<name>.driver` is replaced by
    `git merge-file`, the same three-way text merge Git does itself. A blank driver would
    not do: Git cannot start it and reports a conflict on every merge. If the repository
    defines more settings than the output limit, Git is not run for that command.
  - **Remotes** are used by URL, as `git remote get-url` gives it (the push URL for a push),
    and `--upload-pack` and `--receive-pack` name Git's own programs. The repository's
    `remote.<name>.uploadpack`, `receivepack` and `vcs` would run a program on a lookup or a
    push, and cannot be overridden by a later setting, so the remote is not used by name. A
    URL that names a transport helper (`<helper>::<address>`) is refused.
  - **Credential helpers** are the operator's. For the two network calls every
    `credential.helper` and `credential.<url>.helper` list that the repository defines is
    reset, and the helpers of the user and system configuration (and what they include,
    the ones `gh auth setup-git` writes for one URL included) are added back, in order.
    The reset comes before all of them, because a reset clears what came before it.
    `GIT_SSH_COMMAND` is the user's `core.sshCommand` or plain `ssh`. A helper that only the
    repository's own configuration names is not used, so a push to such a remote fails
    with `push_failed`.
  - `gh` gets the same settings through `GIT_CONFIG_COUNT` for the `git` it starts.
- **Gets only checked names.** Run, node and task ids, and branches, are lowercase letters,
  digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..`, no `.lock` ending
  and at most 64 characters (a node's worktree name `<node>-<n>` as well), are passed after
  `--` where Git accepts it, and a worktree path is made only under
  `.saio/worktrees/<run>/`, refusing a link at any step on the way.
- **Works only on a worktree it made.** SAIO notes the Git folder, the `.git` file and the
  branch of every worktree it makes. Before it commits, discards or merges there it checks
  that they are unchanged, and it names the Git folder to Git (`GIT_DIR`), so a `.git`
  file an agent rewrote to point at the project's own repository, or a checkout of
  another branch, is refused with `worktree_failed` and moves nothing.
- **Removes worktrees without following links.** A link is removed as a link. A worktrees
  folder or a run folder that is a link, and a run that started again since the removal
  was asked for, are left alone.

What remains exposed, and is not neutralized:

- **Reconciliation contacts the repository's `origin` before the push is approved**: a
  read-only `ls-remote` and `gh pr list`. The URL is the repository's own choice
  (`remote.origin.url`, `pushurl`, and any `url.<base>.insteadOf` or `pushInsteadOf`),
  restricted to the `file`, `https`, `http` and `ssh` protocols and never a transport
  helper. A hostile repository can therefore make SAIO send those two lookups to a host it
  names, and, with `http.proxy`, through a proxy it names, or turn off `http.sslVerify`. They
  carry only the branch name and the operator's own credentials for that host. That is the
  same exposure as running `git fetch` in the repository, and the push still needs the
  operator's approval. `gh pr list` also asks the repository host.
- `core.alternateRefsCommand`, `core.gitProxy`, `core.pager`, `core.editor` and other
  settings that name programs but are used only by commands SAIO does not run, or only for
  protocols it does not allow, are not blanked.
- Before Git 2.40 the attribute source is ignored, so a `.gitattributes` in the repository
  can still name a filter or merge driver. The blanking above covers the repository's
  configuration, so what it names is still stopped. Use a recent Git and a repository you
  trust.
- **Attributes that are not programs are ignored too**, which is a deliberate trade-off:
  `text`, `eol`, `binary` and the like are not applied, so a repository with `*.sh eol=lf`
  gets scripts with the line endings of its checkout setting (`core.autocrlf`), not the
  ones the attribute asks for, and Git LFS pointer files are not turned into files in the
  worktrees. The files are committed back as they are.
- `safe.directory` is not set: a repository owned by another user is refused as
  `not_a_git_repo`.
- On Linux and macOS only the child is killed on a timeout, not what it started. On
  Windows the whole tree is.
- An agent that runs in a worktree can write to it, its `.git` file included. The checks
  above stop that file, the branch and the Git folder from redirecting a commit, but not
  the agent from running Git itself in the worktree. The client's sandbox, not SAIO's Git
  layer, limits that.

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
