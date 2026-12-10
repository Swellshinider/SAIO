# Security and permission model

SAIO is a native desktop app that runs workflows on the native Claude Code and Codex
clients. The requirements below describe what the app guarantees. Runs and conversations
use the runner's Git layer and client adapters ([Git and gh](#git-and-gh),
[Agent clients and test commands](#agent-clients-and-test-commands)), and the tests cover
them with a fake client. One local operator controls each instance (see the
[process model](architecture.md#process-model)).

## Local access

The app opens no network port and makes no provider calls, so there is no listener to
protect. The only direct outbound HTTPS requests SAIO itself makes are opt-out auto-update checks
and downloads against allowlisted GitHub Releases hosts (see [Auto-updates and packaged releases](#auto-updates-and-packaged-releases)). A process may own several projects, each with an exclusive lock on its data
directory. A locked entry starts no workers and opens no store. Closing an owned project
waits for workers that can write its state before releasing the lock. Project data lives in
`.saio/` inside the project and stays out of version control through its own
`.gitignore`. Validate every path at the filesystem boundary before reading or writing
it. The app binds no socket, so no other process or web page can send it requests.

The processes SAIO can start are a provider client's `--version`, with a fixed
argument, no input and a timeout (it runs from a neutral folder and finds the client
only on the PATH, because the project folder is untrusted and may hold a script with the
client's name), the runner's `git` and `gh`, listed under [Git and gh](#git-and-gh), and
the runner's native clients, test commands and the call that stops them, listed under
[Agent clients and test commands](#agent-clients-and-test-commands).
SAIO also refuses links inside `.saio/` (the database, the lock, `runs` and `worktrees`),
so project content cannot make it write outside the data directory.

The [runner](agents/runner.md) starts the native clients. Each one is found only on the PATH, never in the project
folder, and starts with an environment allowlist. Clients run in an agent's worktree, and
their prompt goes through standard input, never an argument. Every new process the app
starts is listed here before it ships.

## Git and gh

The project folder and its Git configuration are untrusted: a copied repository can carry
hooks, a file system monitor, filters, merge drivers, remote programs and settings that
run programs. The runner starts these processes only through `src/run/git.rs`, from worker
threads and never inside a database transaction (starting a run, `prepare`, asks Git on its
caller's thread, for up to a minute per question, so a screen must call it off its UI thread):

| Process | When | Arguments | Constraints |
| --- | --- | --- | --- |
| `git rev-parse`, `git status --porcelain` | Starting a run, reading thread changes or checking a merge target | Fixed | Project folder or registered thread worktree. Reads only. Times out after a minute. |
| `git diff --no-ext-diff --no-textconv`, also with `--numstat` | Refreshing Changes or loading a file diff | Checked base commit (Worktree) or `HEAD` (Local), and a checked path after `--` for a file | Read only in the registered thread worktree or project checkout. Output is capped, sanitized and redacted plain text. |
| `git diff --no-index --no-ext-diff --no-textconv -- /dev/null <path>`, `git ls-files --others --exclude-standard -z` | Refreshing Changes or loading the diff of an untracked file | A checked path (no link, directory, `.git`, `.saio`, `\` or `:`); at most 32 files are counted per refresh | Read only in the registered thread worktree or project checkout. Output is capped, sanitized and redacted plain text. |
| `git symbolic-ref`, `git cat-file -t`, `git merge-base --is-ancestor`, `git rev-parse --verify` and `--absolute-git-dir`, `git diff HEAD <tree>` | Reading the project's branch, a thread's changes and branch tip, and checking a merge target | Names that passed the name check, then `--` where Git allows it | Read only. |
| `git merge-tree --write-tree --no-messages HEAD <ref>` | Preview of an operator Merge, before the checkout is touched | A full `refs/heads/...` name | Writes the merge result as objects in the repository's object store only, never to the checkout. A conflict stops the Merge. |
| `git config --show-scope --includes --list --name-only` | Before a command that could reach what the repository defines | Fixed | Reads the repository's configuration (its file, what it includes, the worktree's), runs nothing. |
| `git worktree add`, `list`, `prune` | Making and removing a worktree | Branch and folder names that passed the name check, then `--` | Only under `.saio/worktrees/<run>/` or `.saio/worktrees/<thread>/`. One at a time. |
| `git add -A`, `diff-index`, `commit --no-verify --no-gpg-sign -m <text>` | After a writer finishes | The text is one argument | Only inside a worktree SAIO made and has checked. The author is the profile and `<id>@saio.invalid`. |
| `git add -A`, `diff-index`, `commit --no-verify --no-gpg-sign --file -` | Operator Commit in a Worktree thread | Editable multi-line message on standard input | Only in the registered worktree after identity checks. No shell, editor, hooks or signing. No commit when nothing changed. |
| `git reset --hard`, `git clean -ffdxq` | After a read-only role finishes, or confirmed thread Discard | Fixed | Only inside a worktree SAIO made and has checked. Never the project checkout. |
| `git merge --no-ff --no-verify --no-verify-signatures --no-gpg-sign` | Integration, and the tree of a test pipeline | A full `refs/heads/...` name | Only inside a worktree SAIO made and has checked. A conflict is aborted. |
| `git merge --no-ff --no-verify --no-verify-signatures --no-gpg-sign`, `git merge --abort` | Operator Merge of a thread into its recorded base branch | Checked thread branch; fixed abort arguments | Project checkout only when on `base_branch`, clean and not mid-merge or rebase. A conflict aborts and leaves the checkout exactly as it was. |
| `git branch -d -- <branch>` | A thread's worktree was made and its start failed | A branch name that passed the name check, then `--` | Never `-D`: a branch with unmerged work stays. Run after the tree is removed. |
| `git remote get-url [--push] -- origin` | Source control or a thread Git job | Fixed | Reads the repository's configuration. |
| `git ls-remote --exit-code --heads --upload-pack=git-upload-pack -- <url> refs/heads/<branch>` | Source control, reconciliation or a thread Git job | The run or thread branch | Read only. Network. |
| `git push --no-verify --no-signed --receive-pack=git-receive-pack -- <url> <ref>:<ref>` | After that action's push approval | The approved run or thread branch | Never forced. Network. |
| `git config --system\|--global --includes --get-regexp` and `--get-all` | Before a network call | `credential.*helper` and `core.sshCommand` | Reads the operator's own files, never the repository's. |
| `gh pr list --head <branch> --state open --json number` | Source control, reconciliation or a thread PR job | The run or thread branch | Read only. Network. |
| `gh pr create --head <branch> --title=<title> --body-file -` | After that action's pull request approval | The title is one `--title=` argument and the body goes on standard input | Network. Separate approval from push. |

Thread Git actions require an idle, unarchived Worktree thread. Local threads expose only
read-only Changes against `HEAD`. Commit and discard operate only on a registered thread
worktree after the tree and identity checks. Discard requires confirmation. Merge is the
explicit exception that writes to the project checkout: it requires the recorded `base_branch`
to be known and validated with `is_safe_branch`, the checkout to be on that branch and clean,
and no merge or rebase in progress. Otherwise it refuses with `base_branch_unknown`,
`merge_base_dirty` or `merge_base_moved`; a conflict is aborted with the checkout unchanged.

An operator requests Push and Open pull request separately. Each creates a persisted `GitJob`
for one action, bound to its thread, branch and the head SHA at request time. Only approval of
that pending request permits its job; a denied, withdrawn, stale or replayed request grants
nothing, and a changed head requires a new request (`git_approval_stale`). An approval is
consumed once, never reused for the other action. The approved job checks whether the remote
already has that head or the PR already exists before acting, so retries do not duplicate the
effect. Push is never forced. Push and `gh` run on their own workers, off the supervisor and
UI threads. These are operator jobs, separate from the agent-turn effect gate: `git_push_denied`
still denies an agent's push before any prompt, in every permission mode.

Changes paths and diff text are untrusted. Git output is bounded by `OUTPUT_LIMIT`, then
sanitized with the agent file-diff helpers (`sanitize_multiline`/`strip_unsafe`) and redacted;
the Inspector renders plain text only and marks truncation. Diff commands are in the Git
layer's `CHECKED` list and always use `--no-ext-diff --no-textconv`. External diff and textconv
programs never run, including ones named by repository configuration or attributes.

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
  input is null, except for a thread commit message or the body of `gh pr create`. Standard
  error is dropped and standard output is read to a limit (where an answer depends on all of
  it, output beyond the limit is a failure, never a guess), and
  raw process output is never stored: events carry codes and numbers only, Git job details
  contain short sanitized codes or PR/branch notes, and Changes exposes only bounded,
  sanitized and redacted text.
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
- **Gets only checked names.** Run, node and task ids, and generated branch components, are
  lowercase letters, digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..`, no `.lock` ending
  and at most 64 characters (a node's worktree name `<node>-<n>` as well), are passed after
  `--` where Git accepts it, and a worktree path is made only under
  `.saio/worktrees/<run>/` or `.saio/worktrees/<thread>/`, refusing a link at any step on the way.
  A thread's recorded base branch is checked with `is_safe_branch` before any use.
- **Checks owned worktrees before changing them.** SAIO notes the Git folder, the `.git` file
  and the branch of every worktree it makes. Before it commits, discards or merges there it checks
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
- A timeout kills the whole tree of the process: on Windows by parent (`taskkill /T`), on
  Linux and macOS the process group each program is the leader of (see
  [Agent clients and test commands](#agent-clients-and-test-commands)).
- An agent that runs in a worktree can write to it, its `.git` file included. The checks
  above stop that file, the branch and the Git folder from redirecting a commit, but not
  the agent from running Git itself in the worktree. The client's sandbox, not SAIO's Git
  layer, limits that.

## Agent clients and test commands

The runner starts the native clients and the test commands of a workflow. The code is in
`src/run/backend.rs`, `agent.rs`, `process.rs` and `redact.rs`, and the Runs screen starts
it, only after the operator starts a run. The screen reads the logs back through
`src/run/logs.rs`, which accepts only plain run and step names, refuses a link at every part
of the path, reads at most 512 KiB from the end and shows the redacted text as plain text,
without terminal escape sequences, control characters or invisible format characters (zero-width
and bidirectional controls), so a client cannot draw over the screen or reorder what is read.
The Agent view reads the same lines as a conversation (`src/run/transcript.rs`). It cleans each
string after the JSON is decoded, because an escape such as `` only becomes a control
character then, and cuts it to a bound. Agent messages and expanded reasoning render through
[safe Markdown](#safe-markdown). Tool I/O, diffs, approvals, agent questions, errors and raw
logs render as plain text, and agent output is never treated as a path, clickable link or
command.
These are the processes:

| Process | When | Arguments | Constraints |
| --- | --- | --- | --- |
| `claude` | An agent node whose profile uses Claude Code (a tool's command runs inside it, as `Bash`, and is never an argument) | Fixed flags, a checked model name, a number and a path relative to the worktree (`../../../runs/<run>/<file>`), and the inline schema where the program is started directly. See [Permissions](agents/runner.md#permissions). | The agent's worktree. The prompt on standard input. |
| `codex` | An agent node whose profile uses Codex | Fixed flags and `-c key=value` settings from a fixed set, a checked model name, `-`, and the same relative path. | The same. |
| A test command | A `TestPipeline` node | The words of the operator's command, with quotes grouping and nothing expanded. | The test worktree. No shell, a bare program name from the PATH, no input. |
| `taskkill /T /F /PID <pid>` (Windows), `/bin/kill -9 -- -<pid>` (Linux and macOS) | A timeout or a stop | The pid of a process SAIO started. | Stops that process and what it started: on Windows by parent, on Unix the process group the client was made the leader of. |

Every client and test command:

- **Is found only on the PATH**, in absolute entries outside the project folder, like `git`
  (see [Git and gh](#git-and-gh)), and is started as a direct executable. On Windows a real
  `.exe` wins over an npm `.cmd` shim. A shim is started through `cmd.exe`, so it only
  receives arguments made of letters, digits and `. _ : / = , + @ -`, and its own path may only
  hold letters, digits, spaces and `. _ - :  /`, or nothing starts (`client_unsafe`). No task text, schema text, project path
  or user-written value is ever such an argument: the prompt is on standard input, the rules
  and the schema are in files SAIO writes, and the model name is checked.
- **Starts with an environment allowlist**, listed under
  [Client environment](#client-environment): the system and temporary folders,
  the home and `XDG_*` variables a client needs to find its own sign-in, and for a client
  alone `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS` and its own `CLAUDE_CONFIG_DIR` or
  `CODEX_HOME` (a test command gets none of those), the locale, the proxy and certificate variables, and a
  `PATH` rebuilt without relative or project entries. **No `GIT_*` variable, no `GH_TOKEN` or
  `GITHUB_TOKEN`, no `SSH_AUTH_SOCK`, no `NODE_OPTIONS`, and no provider key passes.** SAIO
  never reads, stores or injects provider credentials: a client signs in with its own login.
- **Runs with a timeout and a stop signal**, and a timeout or a stop ends the process and
  what it started. Standard error is read with standard output, and both are read to their
  end by a thread, in chunks. No line over 1 MiB is held, a log stops at 32 MiB, and what a
  client prints after it ended is ignored.
- **Is limited by the client's own controls** as configured from the profile and the tool
  policy, which SAIO refuses to start without (`permission_not_enforceable`), and by the
  profile's turn and tool-call limits, counted from the event stream. Claude Code is also checked
  against its own start-up event (see below).
- **Writes its output redacted.** The log of an agent is `.saio/runs/<run>/<node>-<n>-<round>.jsonl`.
  It is redacted before it is written (see [Logs and redaction](#logs-and-redaction)), made with the
  folders above it checked for links and the file created new, and events and errors carry
  codes only. The same files hold the settings and schema SAIO wrote for the client.

What remains exposed, and is not neutralized:

- **Custom tools are commands the operator wrote.** A tool is one exact shell command
  ([custom tools](agents/runner.md#custom-tools)), stored with the tool policy and checked against its
  denied commands. Claude Code allows it with one exact rule per tool, so a read-only agent can
  run it and no other command, but the command itself is not confined by the client's file or
  network rules and may read, write or reach the network as the command does (a test run
  executes repository code). An agent that can write and has no shell is refused a tool, because
  it could write code and run it through the tool. Codex cannot allow a list of commands, so an
  agent with a tool gets a full shell inside its sandbox, and the sandbox is all that bounds it.
- **A client has the operator's sign-in and the network.** Its own provider calls are the
  point. The sandbox of Codex bounds writes and, in a `workspace-write` sandbox, network
  commands. Claude Code's shell tool is not confined by its file or network rules, so it is
  only given to a profile that may do everything, with the network open and no denied
  paths (the exception is the exact commands of custom tools, see the item above). Denied
  commands are text rules in both clients, and a determined agent can disguise a command.
- **The repository is untrusted input to the client.** It reads `CLAUDE.md`, `AGENTS.md` and
  the files it is pointed at, and may follow instructions in them, within the permissions
  above. For Claude Code no settings source is read but SAIO's own file (`--setting-sources=`,
  verified: neither the user's allow rules, folders and hooks nor the project's apply), and
  MCP servers, skills and slash commands are off. Its start-up event is checked: the
  permission mode (which comes only from SAIO's file, so it shows the file was read and valid),
  the tools and the MCP servers must be what was planned, or the client is stopped
  (`client_mismatch`). What is not seen: a rule inside a valid file that the client drops
  without a word, and `CLAUDE.md` files, which are instructions it follows. For Codex the user's
  configuration and rules are not loaded, and sixteen features that act outside the profile
  (apps, browsers, computer use, plugins, hooks, other agents, image generation, a daemon, ...)
  are off, but it gives no start-up report, so none of this is checked at run time. A
  project's own configuration applies only if Codex trusts the project, which SAIO never asks
  it to. Codex also cannot be told to have no shell: `shell_tool` is turned off without
  `shell_execute`, but `unified_exec` stays on when asked to go (checked on Codex 0.172), so
  `shell_execute` does not limit its commands, only the sandbox does.
- **Test commands run code with the operator's rights and in no sandbox.** They run the
  repository's own tests, which include what an agent just wrote. They get the allowlisted
  environment, no shell, a timeout and a stop, and nothing else bounds them. Run workflows
  only on repositories and with agents whose output the operator would run.
- **The redactor is pattern matching.** What it takes out, and what it does not (a secret in a
  sentence, one split over lines other than as a PEM block, hex or percent encodings, an
  unquoted password with a space, a line over 1 MiB) is listed under
  [Logs and redaction](#logs-and-redaction).
- **A race on the logs folder.** SAIO checks that `.saio/runs` and the run's folder are not
  links and creates files new, but a process that can write into `.saio` between the check
  and the creation, such as an agent whose shell is not confined, could swap a folder.
- **Agent questions use saved answer history.** SAIO retains the conversation data it needs
  in the instance history. The question is untrusted agent text, cut to 1000 characters,
  redacted and drawn as plain text. The operator's answer is redacted and bounded to
  4000 characters. Fresh prompts label and delimit that history as data. An answer grants
  no tool, sandbox, or approval permissions. A continued instance gets its remaining
  allowance and can reuse its worktree after the Git ownership checks pass.
- **Session recovery stores plaintext in a dedicated local profile.** The operator opts in
  and signs in through the client. SAIO keeps IDs, worktree checkpoints and usage with
  the run, and uses the client's own transcript for context. It resumes only from the
  expected profile and verifies the session, worktree and file ownership. It reapplies
  the run's saved controls and remaining limits. Cleanup checks manifest ownership again
  and removes only verified transcripts for work that completed or ended. The client can
  retain other profile files, and transcripts in ordinary provider homes are outside this
  cleanup. The history stays in the profile in plain text until cleanup or the provider's own
  retention removes it. Only [verified client builds](#verified-clients) are resumed, and
  [Recovery](agents/runner.md#recovery) describes the lifecycle.
- **Plan items and decisions are untrusted text.** A fan-out takes at most 16 items (more block
  the step, they are never cut), each cut to 200 characters (title), 8,192 (description) and
  16 paths of 300, redacted with the report that held them. A decision's choice must equal one
  of the options the operator wrote, its `reason` is at most 512 characters, and its count is a
  number up to 32 that is then kept between the node's own `min_instances` and
  `max_instances`, so an agent cannot start more instances than the workflow allows, and the
  concurrency and budget limits still apply. An item reaches only the prompt of its own
  instance (the planner's report and other per-item nodes' reports are left out of it), and
  the Runs screen as plain text. It never becomes a path, a branch name (those come from the
  node id and the instance number), an argument or a command. In the prompt the item sits
  between BEGIN and END lines that carry a code made for that prompt (128 random bits from the
  standard library's randomly keyed hasher, which the operating system seeds, with a counter,
  the clock and the process id, never reused), which the agent that wrote the item cannot
  know, and any run of three or more hyphens (or lookalikes) in it shrinks to two, so it cannot
  close its section or open another. That is all that is guaranteed: a model may still follow
  words inside the item, which is bounded only by its permissions, like any other prompt text.
- **Orphans.** On Windows only the tree of a client that is still running is stopped. What a
  client left behind after it ended itself keeps running. On Unix the whole process group
  is stopped, when `/bin/kill` or `/usr/bin/kill` exists.
- **What a stopped attempt spent can be more than the run sees.** A failure carries what the
  client reported, or for Claude Code the tokens its messages used so far, and a cost only
  once its result came. A client stopped before that has spent an amount that is not counted.
  `--max-budget-usd` caps each Claude Code call, not the run.
- **Git.** A shell that is not confined (Claude Code's) can run Git on the project itself, and
  the `git.read` and `git.commit` rules for it are text rules it can get around. What an agent
  commits in its own worktree stays on its branch, because SAIO checks the Git folder, the
  `.git` file and the branch before it commits, discards or merges there. The Codex sandbox has
  no rule about Git.

### Client environment

A client or a test command starts with an allowlist and nothing else of SAIO's environment:

- `PATH`, rebuilt from the operator's without relative entries or entries inside the project,
  and `NoDefaultCurrentDirectoryInExePath=1`, `NO_COLOR=1`.
- System and temporary folders (`SystemRoot`, `windir`, `SystemDrive`, `ComSpec`, `PATHEXT`,
  `ProgramFiles`, `ProgramFiles(x86)`, `ProgramW6432`, `ProgramData`, `PROCESSOR_ARCHITECTURE`,
  `NUMBER_OF_PROCESSORS`, `OS`, `TEMP`, `TMP`, `TMPDIR`), the account (`USERNAME`, `USERDOMAIN`,
  `USER`, `LOGNAME`, `SHELL`) and the locale (`LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`).
- The home and `XDG_*` variables a client uses to find its own sign-in and settings (`HOME`,
  `USERPROFILE`, `HOMEDRIVE`, `HOMEPATH`, `APPDATA`, `LOCALAPPDATA`, `XDG_CONFIG_HOME`,
  `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`). A client alone also gets
  `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` (for a keyring), and only its own
  `CLAUDE_CONFIG_DIR` and `CLAUDE_CODE_GIT_BASH_PATH`, or `CODEX_HOME`. A test command gets
  none of those.
- Proxy and certificate variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and
  the lower case forms, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`).

No `GIT_*` variable, no `GH_TOKEN` or `GITHUB_TOKEN`, no `SSH_AUTH_SOCK`, no `NODE_OPTIONS`
or loader variable, and no provider key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, ...) passes.
The model is the native subscription model: the client signs in with its own login, which
keeps the sign-in in its own configuration. SAIO never reads, stores or injects provider
credentials, so a setup that only works with a key in the environment must sign in instead.
The agent process still shares the operator's account, and the client's own sign-in is
available to it by design.

### Logs and redaction

Output (standard output and standard error together) is written line by line to
`.saio/runs/<run>/<node>-<instance>-<round>.jsonl` as it streams, next to the settings and
schema files of that start. Each line is redacted first. A JSON object line over 16 KiB keeps
its structure: each string in it is redacted again once decoded (so an escaped secret cannot
hide) and cut to 4 KiB with `…` at its end, and to 1 KiB and then 256 bytes if the encoded line
is still over 16 KiB. Keys are not cut, and the key order and the escaping may differ from what
the client wrote. A line that is not a JSON object, was cut, or still does not fit is cut at
16 KiB and wrapped as `{"saio":"text",...}`, so the log stays JSON lines. A line over 1 MiB is
cut before it is read and is not read as an event, a log stops at 32 MiB with a
`{"saio":"log_full"}` line while the stream is still read to its end, and invalid UTF-8 is
replaced. After the client has ended, its output is read until the pipe closes, or until
nothing has come for a second (a process it left behind, or one that started at that moment
on Windows, can hold the pipe open), and for 10 seconds at most. The run folder is made
without following a link, a file is made only if it is new (an older one of the same name is
replaced, a link never followed), and an event's detail stays a code, never output.

The redactor (`src/run/redact.rs`) works on text, one line at a time, and is a small pattern
matcher with a ceiling. It takes out:

- the values of the secret-looking variables that were passed on (a name with `token`,
  `secret`, `password`, `key` or `auth` in it, or a proxy address with a password), and the
  base64 forms of each (standard and URL-safe alphabet, with and without padding);
- the value after a key named like a secret (`token`, `secret`, `password`, `passphrase`,
  `api_key`, `credential`, anything ending in `key`, ...) and `:` or `=`: up to the closing
  quote when it is quoted (spaces and all, escaped quotes inside JSON text included), else
  up to the next space or closing character;
- the value of a header named `Cookie`, `Set-Cookie` or `Authorization` (and the like): the
  rest of the line, or in a JSON line up to the end of the string;
- a flag that names a secret followed by its value (`--token abc`, `--api-key 'two words'`),
  and `-p <value>` or `-p<value>` after `mysql`, `mysqldump`, `mysqladmin`, `mariadb` or
  `mariadb-dump`;
- `Bearer` and `Basic` credentials, and the user and password of a URL, up to the last `@`
  before the host (`postgres://user:p@ss@host`);
- PEM blocks, whole: in one line, or over many lines, where the rows between `-----BEGIN` and
  `-----END` are replaced one by one, up to 1000 lines or 128 KiB if the end never comes;
- tokens that begin like a provider's keys (`sk-`, `ghp_`, `github_pat_`, `AKIA`, `eyJ`, ...).

Redaction comes first and the cut after it, for log lines and for the excerpt of a test
command, and a report's strings are redacted before the report is written out as JSON, so what
was taken out can neither leave the tail of a secret nor break the JSON. That is its ceiling.
Not caught: a secret a model writes into a sentence with none of the above around it, one
that is split over lines in any way but a PEM block, one in an encoding other than the
base64 of a known value (hex, percent), a short `-p` after a program that is not on the list,
a password that is not quoted and holds a space, and one in a line longer than 1 MiB, which
is cut before it is read.

## Safe Markdown

Agent messages and expanded reasoning summaries in conversations (`ThreadItemKind::AgentMessage`,
`ThreadItemKind::Reasoning`) and in the Runs Agent view (`Entry::Text`, `Entry::Thinking`), the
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
refused when the run starts and is never silently dropped. Container isolation
is out of scope: it would need Docker and a way to sign the client in inside the
container.

## Approvals

Keep human approval for sensitive effects such as expanding tool access,
pushing changes and merging a pull request. Record the requested action and
scope, the local operator's decision and the time. An approval covers the
stated action once. An answer to an agent's question is not an approval: it adds no
permission, and the agent keeps the controls it started with.

## Audit

Record important decisions and side effects with the project, run and actor
(operator, agent or system). Retain this history with the owning project and
redact secrets. Record base commits and detect drift before integrating agent
changes. Preserve deterministic test results and reject malformed
machine-readable artifacts at the workflow boundary.

## Interactive sessions

Each open project runs a `ThreadSupervisor` (`src/run/thread.rs`) under the project's
exclusive `.saio/lock`, shutting down live sessions and withdrawing pending approvals before
the lock is released. On open, `Store::interrupt_threads` reconciles any active turn as
`interrupted` and withdraws any outstanding approval without ever granting it or replaying the
turn.

### Session lifecycle

- The supervisor opens one interactive session per active thread through `Backend`
  (`Backend::open_session`), keeps the client's standard input open, reads bounded
  newline-delimited protocol messages from standard output and drains standard error
  separately. It reuses the runner's executable lookup, environment allowlist and process
  cleanup in `src/run/process.rs`.
- Each thread admits one turn at a time, and at most one `Local` turn runs per project. Stop
  interrupts the turn. If the client cannot confirm the interruption, the session is closed and
  the turn reconciled.
- An idle session process is closed after `DEFAULT_IDLE_TIMEOUT` (10 minutes). Sessions open
  with `resumable: false`, because no client build is verified for resume (see
  [Verified clients](#verified-clients)): a lost or closed process is never resumed. The next
  message opens a fresh session, and the conversation stays available in the project.
- When a new session process opens on an existing thread (after idle shutdown, a restart, or a
  profile, policy, model, mode or skills change that needs a fresh process), SAIO prepends a
  bounded (at most 12,000 characters total, 2,000 per message), freshly sanitized and redacted
  excerpt of recent conversation messages wrapped in
  `-----BEGIN CONVERSATION HISTORY <nonce>-----` / `-----END CONVERSATION HISTORY <nonce>-----`
  markers using the 128-bit random nonce and hyphen neutralization from `src/run/agent.rs`. The
  prompt labels the excerpt as untrusted context data that grants no permissions and overrides
  no rules, and SQLite stores only the operator's clean message.

### Permission modes and the effect gate

A thread takes its mode from the profile and may change it between turns. A profile without
write permission defaults to Read-only, any other to Ask.

- **Read-only** prevents writes, including through commands.
- **Ask** requires a distinct operator approval before each write, command or network effect.
- **Auto** permits actions within the thread's workspace and effective policy without an
  inline prompt.

No mode grants anything beyond the profile and the project policy. `src/run/session.rs`
enforces the fail-closed effect gate (`evaluate_effect`) in every mode: `.saio/` and `.git/`
metadata writes and deletes, `ToolPolicy::denied_paths`, `ToolPolicy::denied_commands`,
`git push` (`git_push_denied`), network hosts the policy does not allow, and capabilities
outside the profile are denied at once (`PolicyDenied`), recorded as denied, and never
prompt. In `Ask`, a one-time approval reply is bound to its live
`(session_epoch, turn, request_id)` and exact action; stale or replayed replies are rejected
with `approval_stale`. A reply never grants a session-wide or persistent permission, and
pending requests are denied before a session shuts down. Push and pull request creation are
separate operator [Git jobs](#git-and-gh), never agent effects.

All streaming fragments, reasoning summaries, tool I/O, diffs, approval descriptions and
queued follow-up messages pass through boundary-aware redaction and ANSI and bidirectional
control stripping before storage. Native routing IDs are kept apart from display text. Agent
messages and expanded reasoning render as [safe Markdown](#safe-markdown); tool I/O, diffs,
approvals, errors and operator and queued messages render as plain text. Queued messages are
bounded to `MAX_QUEUED_MESSAGES` (10) per thread, pop atomically only when a turn is admitted,
and never auto-dispatch after Stop, turn failure, budget exhaustion or crash and restart
recovery (`Store::interrupt_threads`).

The first turn of every new interactive session process includes the sanitized, redacted
profile identity, role, preset and custom instructions (each instruction field bounded to 4,000
characters), plus its active mode and effective permission and capability boundaries (listing
only enabled, policy-permitted assigned custom commands in `Ask` and `Auto`, as operator text).
The preamble forbids effects in Read-only mode, warns about disabled writing and shell
execution, and states that operator chat cannot override permissions. This is model guidance;
the runtime and client controls still enforce permissions. SQLite stores only the clean
operator message, without the preamble or conversation-history wrapper. Reused live sessions
receive only that message, including Claude Code `Ask` ↔ `Auto` switches.

### Thread budget

A thread starts with the project's run budget as its allowance
(`ThreadBudget::from_project_budget`): cost, turns (the project's `max_agent_runs`), tokens and
active runtime. Admitted operator turns count as turns. Observed tokens, USD and active time are
charged, including usage reported before a stop or a failure, and time waiting on an operator
approval is not counted. Cumulative counters are normalized only where their meaning is
verified (see [Verified clients](#verified-clients)), and unavailable cost is shown apart from
measured usage. Hard limits apply before another turn is admitted and as soon as reported usage
or elapsed time reaches one during a turn. At the warning threshold the configured action
applies once: `warn` records it, and `pause_for_approval` and `stop` stop the turn and hold the
next send for the operator. **Extend limit** (`ThreadCommand::ExtendBudget`) raises the thread's
persisted allowance for the exhausted dimension and keeps the consumption already recorded.
Accounting from client events can arrive after the spending it reports.

### Worktree threads

A `Worktree` thread works in `.saio/worktrees/<thread>/<thread>`, made and verified with the
runner's Git layer. The effect gate resolves paths against that folder, so an absolute path inside
it is judged by its part below the folder (`.git` and `.saio` there stay protected) and any path
outside it, the project's own checkout included, is denied. A tree whose registration, `.git`
file or branch does not match what SAIO saved is refused with `worktree_failed`, and a thread
that has a branch but no saved checkpoint is never rebuilt blind. Because the folder may then
hold uncommitted work, the error asks the operator to save what they need before deleting it.
Archiving runs `git add -A` and a commit (`SAIO <saio@saio.invalid>`, no hooks, no signing) in
the tree, so it saves any secret the agent wrote to a file Git does not ignore, takes
`.gitattributes` filters such as LFS as not applied, turns a nested repository into a link
without its contents, and then deletes files Git ignores along with the folder. The branch
stays. A `Local` thread requires an explicit choice and works in the project checkout.

### Client adapters

`RealBackend::open_session` starts the native adapters only for the
[verified client builds](#verified-clients) (`session_unverified` otherwise, before a worktree
is made). The client is found and started the way the runner starts it: the PATH lookup, plain
arguments for a `.cmd` shim, the environment allowlist, and a process-tree kill on shutdown,
close or crash. Every message goes over stdin. SAIO opens no network listener and no MCP
server. The wire format alone cannot certify a permission mode, so each adapter checks the
client's start-up controls before it accepts a turn.

- Claude Code runs with `--restricted`, no setting sources but SAIO's file, no MCP servers and
  the host permission protocol. Its settings file allows only the read tools, so every write,
  command and web request reaches the effect gate as a `can_use_tool` request. Because `Ask` and
  `Auto` launch with the same tool list and settings file while `ThreadSupervisor` evaluates the
  active `permission_mode` on every `can_use_tool` request, `ClaudeSession` reuses the live
  process across `Ask` ↔ `Auto` transitions; any transition to or from `ReadOnly` restarts the
  client with its narrowed or restored tool list.
- Codex runs `app-server` with the runner's disabled features, a `read-only` or
  `workspace-write` sandbox with no extra writable roots, `approvalPolicy: "untrusted"` and
  `approvalsReviewer: "user"`. Every command and file change therefore reaches the gate as an
  approval request, and never goes to Codex's own reviewer agent. Outside Auto, the gate and the
  operator apply the denied commands and paths. In Auto, a policy that denies commands or paths
  refuses the Codex thread (`permission_not_enforceable`), because a disguised command or a read
  would run unasked. Every Codex mode switch starts a fresh session process.
- Codex input to a running terminal (`writeStdin`) and requests for a writable root grant are
  declined without asking. A multi-file patch is one opaque request, so it is always asked, even
  in Auto. Web search, which asks no one, is on only in Auto.

### Attached files, skills, search and export

- **Attached workspace files (`@file`) are confined, bounded, redacted untrusted data.**
  `src/run/file_context.rs` lists readable files off the UI thread (skipping symlinks, `.git`,
  `.saio`, build and dependency folders, `ToolPolicy::denied_paths`, and paths outside the
  profile's `allowed_paths`). At turn admission, every attached path is validated again against
  the active `workdir` (the verified worktree for `Worktree` threads, or the project root for
  `Local` threads): profiles without `filesystem.read` are refused (`file_read_denied`), and
  absolute paths, traversal (`..`), `.git` and `.saio` (`protected_path`),
  `ToolPolicy::denied_paths` (`denied_path`), paths outside `allowed_paths`
  (`path_not_allowed`), directories and any symlink component (`unsafe_path`), missing files
  (`attachment_not_found`), binary or non-UTF-8 files (`attachment_binary`), and more than 8
  files (`too_many_attachments`) fail closed before a turn starts or a session opens. Reads are
  capped at 64 KiB per file, sanitized and redacted to at most 12,000 characters per file and
  32,000 characters total, neutralized against delimiter spoofing with a 128-bit random per-turn
  nonce (`-----BEGIN ATTACHED FILES <nonce>-----` / `-----END ATTACHED FILES <nonce>-----`), and
  labeled as untrusted context data. Raw file contents are never stored in SQLite; only relative
  paths and truncation flags persist on `OperatorMessage`.
- **[Agent skills](architecture.md#agent-skills) are bounded, redacted operator guidance
  (`src/skills.rs`).** SAIO turns off the native clients' skill and settings loaders, so
  app-wide skills stored in `<config_dir>/saio.db` are resolved and injected by SAIO itself into
  both interactive session preambles (`ThreadSupervisor`) and workflow runs (snapshotted in
  `Run.skills` by `prepare_with_guidance`). Every skill name, description and body is sanitized
  (`sanitize_line` / `sanitize_multiline`), passed through `Redactor`, neutralized against
  delimiter spoofing with a random 128-bit per-invocation nonce
  (`-----BEGIN AGENT SKILLS <nonce>-----` / `-----END AGENT SKILLS <nonce>-----`), and capped at
  16 active skills per agent, 16,000 characters per skill, and 32,000 characters total. Skills
  are labeled as operator guidance and never expand permissions, tools, sandbox, or approval
  boundaries. Importing `SKILL.md` files from disk rejects symlinks, non-regular files, non-UTF-8
  content, and files larger than 128 KiB.
- **[Agent instructions](architecture.md#agent-instructions) use the same bounded operator
  guidance protections as skills.** Names, descriptions and bodies are sanitized, redacted and
  protected against delimiter spoofing with a random per-invocation nonce in
  `BEGIN AGENT INSTRUCTIONS` / `END AGENT INSTRUCTIONS` markers. The independent instruction
  block allows up to 16 items, 16,000 characters per body and 32,000 characters total, with
  omitted items reported. Instructions do not expand permissions or approve actions. Their
  effective fingerprint refreshes conversation sessions before the next turn; immutable
  `Run.instructions` snapshots preserve retry and resume behavior.
- **Local search snippets and Markdown transcript export are bounded, sanitized and redacted.**
  `Store::search_project` scans bounded SQLite slices (`MAX_SEARCH_ITEM_SCAN = 500`,
  `MAX_SEARCH_RUN_SCAN = 200`, `MAX_SEARCH_QUERY_CHARS = 200`), skips corrupt JSON rows, and
  sanitizes and redacts every excerpt (`sanitize_line` and `Redactor`, capped at 120 characters)
  before returning plain text to the sidebar, command palette or Inbox. `src/run/export.rs`
  formats Markdown transcripts for clipboard copy through `Redactor` and control and bidi
  stripping, capped at 512 KiB, listing `@file` attachment relative paths only (never raw file
  contents or unredacted tool inputs). Restoring an archived `Worktree` conversation
  (`Store::unarchive_thread` through `ThreadCommand::Unarchive`) preserves `worktree_branch`,
  `base_commit` and `worktree_checkpoint`, so the next turn validates the tree again and
  rebuilds it through `resume_worktree` under the same Git ownership checks.

### Guided conversations

[Guided conversations](agents/runner.md#guided-conversations) send each stage as an ordinary
operator turn. The stage text comes from workflow configuration: the node's `brief` (editable
per `Agent` and `HumanApproval` step in the Workflows editor), or the node profile's role and
instructions when the brief is empty. It is text only, sanitized, redacted and capped like
other text a session is given, so a brief can ask for more than the profile allows and the gate
and the client still refuse it. The conversation's own profile, permission mode, budget and
workspace stay in charge, and the node's profile adds no permission, tool or approval. The
effect gate, one-time approvals and budget apply to a stage exactly as to any other turn. A
gate stage waits for the operator's Approve. Only guide-eligible workflows start
(`flow_not_guided`), and a second guide is refused (`guide_active`).

### Run results in chat

When a conversation hosts a multi-agent run (a run card), the next chat turn gets a bounded,
redacted block of that run's results, so the chat agent can discuss them.
`src/run/run_context.rs` builds it from the run's stored reports, called by
`build_run_context` in `src/run/thread.rs`. The run engine, its reports and its storage are not
involved.

- **Scope.** Runs that finished since the conversation's last turn began, or every finished run
  when the native session is newly opened, newest first, at most 3 runs.
- **Contents.** For each run: the flow and status, the failure cause, the plan summary and up
  to 10 items, the worker summaries and up to 20 changed paths, the review verdict and up to 10
  findings, and any other report as one short line.
- **Bounds.** At most 3,000 characters per run and 6,000 for the whole body, not counting the
  preface. A run that does not fit is left out with a note.
- **Untrusted data.** Each field is sanitized and redacted like other stored agent text, then
  neutralized: the prompt's code is removed and any run of three or more hyphens shrinks, as in
  other prompts. The body sits between BEGIN RUN RESULTS and END RUN RESULTS lines carrying a
  code made for that turn, goes ahead of the operator's message, and the preface labels it as
  data that grants no permission and overrides no rule. A model may still follow words inside
  the block, which is bounded only by the conversation's permissions.
- **Runs in progress.** Each run still going adds one status line outside the block, made of
  the workflow name and node ids on one line.
- **Storage.** SQLite stores only the operator's clean message, never the block.

### Known gaps

- Claude Code runs a read-only shell command it recognizes, such as `echo`, without asking, in
  every mode. The settings file sets `ask: ["Bash"]` against it, which is not verified.
- Codex sessions load the operator's own Codex configuration (MCP servers,
  `~/.codex/AGENTS.md` and other settings), because `app-server` has no equivalent of
  `codex exec --ignore-user-config` and `-c` overrides do not remove them. SAIO sets the
  approval policy, reviewer and sandbox explicitly, but other settings can still change what
  the client does.
- Sessions open only on Windows. Elsewhere they are refused with `session_unverified`.
- Claude Code reports usage when the turn ends, so a budget is checked after the turn rather
  than during it.

## Verified clients

Interactive sessions and session recovery open only on client builds whose protocol and
controls were checked by hand.
[Verify a client build for conversations](development.md#verify-a-client-build-for-conversations)
and [Verify session recovery by hand](development.md#verify-session-recovery-by-hand) describe
the procedures. Record the sanitized evidence for a build here before enabling it.

### Interactive session builds

`SESSION_VERIFIED` in `src/run/backend.rs` enables Claude Code `2.1.*` and Codex `0.172.*`,
matched by major and minor version, on Windows only. Any other build or platform is refused
with `session_unverified` before a worktree is made. On Linux and macOS the clients run
commands through another shell, and their list of commands safe to run unasked may differ.

The evidence: on Windows x64, Claude Code 2.1.332 (`claude-haiku-4-5`) and codex-cli 0.172.0
(`gpt-5.6-luna`), each with the operator's own sign-in, ran three short turns on one process in
a scratch Git repository: one write approved, one command denied, Stop during the second turn,
then a third turn. The protocol shapes the adapters depend on:

**Claude Code** (`src/run/session_claude.rs`)

- Arguments: `-p --input-format stream-json --output-format stream-json --verbose
  --include-partial-messages --permission-prompt-tool stdio --restricted --setting-sources=
  --strict-mcp-config --disable-slash-commands --no-session-persistence`, plus the model, the
  tool list and a settings file under `.saio/sessions/<thread>/`.
- The settings file allows only the read tools, keeps the profile's deny rules and sets
  `ask: ["Bash"]`. Writes, commands and web access therefore arrive as `can_use_tool` control
  requests, and SAIO's effect gate decides them in every mode, Auto included.
- `--restricted` and the runner's environment allowlist are both required: without them, a
  `Write` to the client's own scratch folder outside the workspace runs without a request.
- An `initialize` control request is answered before any turn.
- `system/init` comes at the start of every turn. It is checked for no MCP servers and no tool
  outside the plan, otherwise the session closes with `client_mismatch`.
- An `interrupt` control request ends the turn with a `result` of subtype
  `error_during_execution`, and the next turn runs normally.
- `total_cost_usd` is cumulative for the process. The per-turn cost is the sum of
  `model_usage_since_last_result[*].costUSD`, and `usage` is per turn.

**Codex** (`src/run/session_codex.rs`)

- Starts as `app-server` with every `CODEX_OFF` feature disabled. Then: `initialize`, then
  `initialized`, then `thread/start` with the workdir, the model, the sandbox (`read-only` or
  `workspace-write`), `approvalPolicy: "untrusted"` and `ephemeral: true`.
- With `untrusted`, every command and every file change arrives as an approval request, even
  `git branch`. SAIO's gate decides each one.
- `approvalsReviewer: "user"` is set on the thread and on every turn, so the operator's Codex
  configuration cannot route requests to Codex's own reviewer agent.
- Input to a running terminal (`kind: writeStdin`) and `grantRoot` requests, which would widen
  the sandbox for the rest of the session, are declined without asking.
- A file-change request names only its item. The matching `item/started` arrives first and
  carries the paths and diff.
- Commands arrive wrapped in the client's shell (`pwsh.exe -Command '…'` on Windows). Only that
  exact form is unwrapped for the gate; any other wrapper is denied as `shell_wrapper_denied`.
- `turn/interrupt` ends the turn as `interrupted`, and the next `turn/start` works.
- `thread/tokenUsage/updated` carries a cumulative `total` and a `last` that can repeat, so
  usage is counted from the change in `total`. Codex reports no cost.
- `codex app-server generate-json-schema --out <scratch>` writes the installed build's protocol
  schema without a provider call.

Both clients exit when stdin closes. The adapters still stop the whole process tree on
shutdown. Codex on Windows is an npm `.cmd` shim, so only plain arguments are passed, and every
message goes over stdin.

### Session recovery builds

No client build is enabled for recovery: `VERIFIED` in `src/run/recovery_profile.rs` is empty.
Runs therefore keep Claude Code's `--no-session-persistence` and Codex's `--ephemeral`, and use
fresh-start recovery. A combination of provider, version, OS and architecture is enabled only
after a check verifies same-session context, transcript ownership, permission enforcement and
usage accounting, including the Claude Code resume budget.

What is known about the clients:

- Both clients can create a transcript on a failed start, so transcript ownership is
  established before launch (see [Recovery](agents/runner.md#recovery)).
- Claude Code writes `<CLAUDE_CONFIG_DIR>/projects/<encoded-worktree>/<id>.jsonl` and honors a
  preassigned session ID in its start-up event. An empty `CLAUDE_CONFIG_DIR` has its own
  sign-in state. On Windows, Claude Code 2.1.332 could not sign in for a headless turn, so its
  resume, cumulative cost and budget flag are not verified.
- Codex writes `~/.codex/sessions/YYYY/MM/DD/rollout-YYYY-MM-DDTHH-MM-SS-<id>.jsonl`, or the
  same relative path under an empty `CODEX_HOME`, which has its own sign-in state. Codex 0.172.0
  on Windows resumed the same thread (one `thread.started` with the original ID and output
  matching the schema), but no completed shell command exercised either sandbox setting, so
  sandbox enforcement on resume is not verified.
- A client can be stopped once event counters show an overage, and a client that does not
  report USD cannot supply an exact cost.

## Auto-updates and packaged releases

SAIO's auto-updater (`src/update.rs`) uses an isolated `UpdateBackend` boundary (faked in all automated tests) and enforces strict
fail-closed rules for its direct HTTPS client (`ureq` with `rustls` and OS trust verification):

- **Allowlisted HTTPS hosts only.** Every request and every redirect hop (up to 5) must use
  `https://` with no embedded credentials or custom ports and an exact host match in
  `api.github.com`, `github.com`, `objects.githubusercontent.com`, or
  `release-assets.githubusercontent.com`. Non-matching hosts fail closed with `update_unsafe_url`.
- **Channel-bound release selection.** The check reads GitHub's `/releases?per_page=10` (capped at
  1 MiB), skips drafts and unparsable tags, and only offers a release whose stage
  (`dev < alpha < beta < rc < stable`) is at least as stable as the installed build. Stable builds
  never see pre-releases. GitHub's `/releases/latest` lists only stable releases, so the channel
  is chosen from the list. See [docs/releasing.md](releasing.md#update-channels).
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
  `SHA256SUMS.txt`, `saio-update-manifest.json`, and GitHub SLSA Build Provenance Attestations
  (`gh attestation verify <file> -R Swellshinider/SAIO`). Release binaries are unsigned:
  there is no Windows Authenticode or Apple Developer ID certificate.
