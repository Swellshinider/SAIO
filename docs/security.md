# Security and permission model

SAIO is a native desktop app that runs workflows on the native Claude Code and Codex
clients. The requirements below describe what the app guarantees today. Runs and Threads & Chat
use the runner's Git layer and client adapters ([Git and gh](#git-and-gh),
[Agent clients and test commands](#agent-clients-and-test-commands)), and the tests cover
them with a fake client. One local
operator controls each instance. See the [local architecture decision](adr/0007-local-solo-projects.md)
and the [native app decision](adr/0008-native-rust-desktop-app.md).

## Local access

The app opens no network port and makes no provider calls, so there is no listener to
protect. The only direct outbound HTTPS requests SAIO itself makes are opt-out auto-update checks
and downloads against allowlisted GitHub Releases hosts (see [Auto-updates and packaged releases](#auto-updates-and-packaged-releases)). A process may own several projects, each with an exclusive lock on its data
directory. A locked entry starts no workers and opens no store. Closing an owned project
waits for workers that can write its state before releasing the lock. Project data lives in
`.saio/` inside the project and stays out of version control through its own
`.gitignore`. Validate every path at the filesystem boundary before reading or writing
it. If a local service is added later, bind it to loopback and protect state-changing
calls against requests from other origins.

The processes SAIO can start are a provider client's `--version`, with a fixed
argument, no input and a timeout (it runs from a neutral folder and finds the client
only on the PATH, because the project folder is untrusted and may hold a script with the
client's name), the runner's `git` and `gh`, listed under [Git and gh](#git-and-gh), and
the runner's native clients, test commands and the call that stops them, listed under
[Agent clients and test commands](#agent-clients-and-test-commands).
SAIO also refuses links inside `.saio/` (the database, the lock, `runs` and `worktrees`),
so project content cannot make it write outside the data directory.

The runner ([specification](agents/runner.md), [ADR-0009](adr/0009-workflow-runner.md))
starts the native clients. Each one is found only on the PATH, never in the project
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
worktree after the existing tree/identity checks. Discard requires confirmation. Merge is the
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
SAIO's safe Markdown subset (`src/ui/markdown.rs`, [ADR-0019](adr/0019-safe-markdown-rendering.md)):
headings, lists, tables, inline emphasis/code and fenced code blocks only, with hard parser bounds
(64 KiB / 256 blocks), no HTML parsing, no image loading, and inert non-clickable links (`label
(url)`). Tool I/O, diffs, approvals, agent questions, errors and raw logs remain strictly plain
text, and agent output is never treated as a path, clickable link or command.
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
- **Starts with an environment allowlist**, listed in the
  [runner specification](agents/runner.md#environment): the system and temporary folders,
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
  It is redacted before it is written (see the ceiling in the specification), made with the
  folders above it checked for links and the file created new, and events and errors carry
  codes only. The same files hold the settings and schema SAIO wrote for the client.

What remains exposed, and is not neutralized:

- **Custom tools are commands the operator wrote.** A tool is one exact shell command
  ([ADR-0010](adr/0010-custom-tools.md)), stored with the tool policy and checked against its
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
  it to. Codex also cannot be told to have no shell (`unified_exec` stays on), so
  `shell_execute` does not limit its commands, only the sandbox does.
- **Test commands run code with the operator's rights and in no sandbox.** They run the
  repository's own tests, which include what an agent just wrote. They get the allowlisted
  environment, no shell, a timeout and a stop, and nothing else bounds them. Run workflows
  only on repositories and with agents whose output the operator would run.
- **The redactor is pattern matching.** What it takes out, and what it does not (a secret in a
  sentence, one split over lines other than as a PEM block, hex or percent encodings, an
  unquoted password with a space, a line over 1 MiB) is listed in the
  [specification](agents/runner.md#logs).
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
  retain other profile files, and older transcripts in ordinary provider homes are outside
  this cleanup. [ADR-0013](adr/0013-native-session-recovery.md) defines the release gate.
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
authentication only through the provider's supported client and mechanisms. The app-wide
provider configuration in `<config_dir>/saio.db` holds only the enabled flag and the client
check result and version. SAIO never reads or stores provider credentials there or anywhere
else ([ADR-0017](adr/0017-app-wide-providers.md)).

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
`interrupted` and withdraws any outstanding approval without ever granting it.

`src/run/session.rs` enforces the fail-closed effect gate (`evaluate_effect`) in every mode:
`.saio/` and `.git/` metadata writes/deletes, `ToolPolicy::denied_paths`,
`ToolPolicy::denied_commands`, `git push` (`git_push_denied`), unauthorized network hosts, and
capabilities outside the profile are immediately denied (`PolicyDenied`) before any approval
prompt is shown.
In `Ask`, one-time approval replies are bound to the live `(session_epoch, turn, request_id)`;
stale or replayed replies are rejected with `approval_stale`. At most one `Local` turn may run
per project at a time. All streaming fragments, tool I/O, diffs, approval descriptions and queued follow-up messages pass
through boundary-aware redaction and ANSI/bidi stripping before storage. Agent messages and
expanded reasoning render with SAIO's safe Markdown subset (`src/ui/markdown.rs`,
[ADR-0019](adr/0019-safe-markdown-rendering.md): no HTML, no images, no clickable links, bounded
parsing), while tool I/O, diffs, approvals, errors and operator/queued messages render strictly as
plain text. Queued messages are bounded to `MAX_QUEUED_MESSAGES` (10) per thread, pop atomically
only when a turn is admitted, and never auto-dispatch after Stop, turn failure, budget exhaustion
or crash/restart recovery (`Store::interrupt_threads`).

The first turn of every new interactive session process includes the sanitized, redacted
profile identity, role, preset and custom instructions (each instruction field bounded to 4,000
characters), plus its active mode and effective permission/capability boundaries (listing only
enabled, policy-permitted assigned custom commands in `Ask`/`Auto`, as operator text). The preamble
explicitly forbids effects in Read-only mode, warns about disabled writing and shell execution,
and states that operator chat cannot override permissions. This is model guidance; the runtime
and client controls still enforce permissions. SQLite stores only the clean operator message,
without the preamble or conversation-history wrapper. Reused live sessions receive only that
message, including Claude Code `Ask` ↔ `Auto` switches.

A `Worktree` thread works in `.saio/worktrees/<thread>/<thread>`, made and verified with the
runner's Git layer. The effect gate resolves paths against that folder, so an absolute path inside
it is judged by its part below the folder (`.git` and `.saio` there stay protected) and any path
outside it, the project's own checkout included, is denied. A tree whose registration, `.git`
file or branch no longer matches what SAIO saved is refused with `worktree_failed`, and a thread
that has a branch but no saved checkpoint is never rebuilt blind. Because the folder may then
hold uncommitted work, the error asks the operator to save what they need before deleting it.
Archiving runs `git add -A` and a
commit (`SAIO <saio@saio.invalid>`, no hooks, no signing) in the tree, so it saves any secret the
agent wrote to a file Git does not ignore, takes `.gitattributes` filters such as LFS as not applied,
turns a nested repository into a link without its contents, and then deletes files Git ignores
along with the folder. The branch stays.

`RealBackend::open_session` starts the native adapters of
[ADR-0015](adr/0015-interactive-sessions.md#verified-client-protocols) only for client builds
verified by hand (`session_unverified` otherwise). The client is found and started the way the
runner starts it: the PATH lookup, plain arguments for a `.cmd` shim, the environment allowlist,
and a process-tree kill on shutdown, close or crash. Every message goes over stdin. SAIO opens
no network listener and no MCP server.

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
  refuses the Codex thread, because a disguised command or a read would run unasked.
- Codex input to a running terminal (`writeStdin`) and requests for a writable root grant are
  declined without asking. A multi-file patch is one opaque request, so it is always asked, even
  in Auto. Web search, which asks no one, is on only in Auto.
- When a new session process opens on an existing thread (after idle shutdown, restart, or a
  profile, policy, model, or mode change that requires a fresh process), SAIO prepends a bounded
  (at most 12,000 characters total, 2,000 per message), freshly sanitized and redacted excerpt of
  recent conversation messages wrapped in `-----BEGIN CONVERSATION HISTORY <nonce>-----` /
  `-----END CONVERSATION HISTORY <nonce>-----` markers using the 128-bit random nonce and
  hyphen-neutralisation from `src/run/agent.rs`. The prompt labels the excerpt as untrusted
  context data that grants no permissions and overrides no rules, and SQLite stores only the
  operator's clean message.
- A reply never grants a session-wide or persistent permission.
- **Attached workspace files (`@file`) are strictly confined, bounded, redacted untrusted data.**
  `src/run/file_context.rs` lists readable files off the UI thread (skipping symlinks, `.git`,
  `.saio`, build/dependency folders, `ToolPolicy::denied_paths`, and paths outside the profile's
  `allowed_paths`). At turn admission, every attached path is re-validated against the active
  `workdir` (the verified worktree for `Worktree` threads, or project root for `Local` threads):
  profiles without `filesystem.read` are refused (`file_read_denied`), absolute paths, traversal
  (`..`), `.git`/`.saio` (`protected_path`), `ToolPolicy::denied_paths` (`denied_path`), paths
  outside `allowed_paths` (`path_not_allowed`), directories and any symlink component
  (`unsafe_path`), missing files (`attachment_not_found`), binary or non-UTF-8 files
  (`attachment_binary`), and more than 8 files (`too_many_attachments`) fail closed before a turn
  starts or a session opens. Reads are capped at 64 KiB per file, sanitized and redacted to at
  most 12,000 characters per file and 32,000 characters total, neutralized against delimiter
  spoofing with a 128-bit random per-turn nonce (`-----BEGIN ATTACHED FILES <nonce>-----` /
  `-----END ATTACHED FILES <nonce>-----`), and labeled as untrusted context data. Raw file
  contents are never stored in SQLite; only relative paths and truncation flags persist on
  `OperatorMessage`.
- **Global agent skills are strictly bounded, redacted operator guidance (`src/skills.rs`,
  [ADR-0023](adr/0023-global-agent-skills.md)).** Because SAIO disables native client skill and
  settings loaders, app-wide skills stored in `<config_dir>/saio.db` are resolved and injected by
  SAIO itself into both interactive session preambles (`ThreadSupervisor`) and workflow runs
  (snapshotted immutably in `Run.skills` at `prepare_with_skills` time). Every skill name,
  description and body is sanitized (`sanitize_line` / `sanitize_multiline`), passed through
  `Redactor`, neutralised against delimiter spoofing with a random 128-bit per-invocation nonce
  (`-----BEGIN AGENT SKILLS <nonce>-----` / `-----END AGENT SKILLS <nonce>-----`), and capped at
  16 active skills per agent, 16,000 characters per skill, and 32,000 characters total. Skills
  are labeled as operator guidance and never expand permissions, tools, sandbox, or approval
  boundaries. Importing `SKILL.md` files from disk rejects symlinks, non-regular files, non-UTF-8
  content, and files larger than 128 KiB.
- **Local search snippets and Markdown transcript export are bounded, sanitized and redacted.**
  `Store::search_project` scans bounded SQLite slices (`MAX_SEARCH_ITEM_SCAN = 500`,
  `MAX_SEARCH_RUN_SCAN = 200`, `MAX_SEARCH_QUERY_CHARS = 200`), skips corrupt JSON rows leniently,
  and sanitizes + redacts every excerpt (`sanitize_line` + `Redactor`, capped at 120 characters)
  before returning plain text to the sidebar, Command Palette or Inbox. `src/run/export.rs`
  formats Markdown transcripts for clipboard copy through `Redactor` and control/bidi stripping,
  capped at 512 KiB, listing `@file` attachment relative paths only (never raw file contents or
  unredacted tool inputs). Restoring an archived `Worktree` conversation (`Store::unarchive_thread`
  via `ThreadCommand::Unarchive`) preserves `worktree_branch`, `base_commit` and
  `worktree_checkpoint`, so the next turn revalidates and rebuilds the tree through
  `resume_worktree` under the same Git ownership checks.

### Guided conversations and run results

- **Stage text comes from workflow configuration.** A guided stage is sent as an ordinary operator
  turn. Its text is the node's `brief` (editable per `Agent` and `HumanApproval` step in the
  Workflows editor), or the node profile's role and instructions when the brief is empty. It is text
  only, sanitized, redacted and capped like other text a session is given. The
  conversation's own profile, permission mode, budget and workspace stay in charge, and the node's
  profile adds no permission, tool or approval. The effect gate, one-time approvals and budget apply to a stage exactly as to any
  other turn. A gate stage waits for the operator's Approve. Only guide-eligible workflows start
  (`flow_not_guided`), and a second guide is refused (`guide_active`).
- **Run results in chat context are untrusted data.** When a conversation hosts a multi-agent
  run, the next chat turn gets a block built from the run's stored reports: the flow and status,
  the plan summary and up to 10 items, the worker summaries and up to 20 changed paths, and the
  review verdict and up to 10 findings, plus the failure cause and other reports as one short
  line. It covers runs finished since the last turn began (all finished runs in a newly opened
  session), newest first. The body is bounded to 3 runs, 3,000 characters per run and 6,000 in
  all. Each field is sanitized and redacted like other stored agent text, then neutralised: the
  prompt's code is removed and any run of three or more hyphens shrinks, as in other prompts. The
  body sits between BEGIN RUN RESULTS and END RUN RESULTS lines carrying a code made for that
  turn, and the preface labels it as data that grants no permission and overrides no rule. Each
  run still going adds one status line outside the block, made of the workflow name and node ids
  on one line. A model may still follow words inside the block, which is bounded only by the
  conversation's permissions. SQLite stores only the operator's clean message.

Known gaps:

- Claude Code runs a read-only shell command it recognizes, such as `echo`, without asking, in
  every mode.
- Codex sessions load the operator's own Codex configuration (MCP servers, `AGENTS.md` and
  other settings), because `app-server` cannot ignore it. SAIO sets the approval policy,
  reviewer and sandbox explicitly, but other settings can still change what the client does.
- The protocols were verified on Windows only. Elsewhere, sessions are refused with
  `session_unverified`.
- Claude Code reports usage when the turn ends, so a budget is checked after the turn rather
  than during it.

## Auto-updates and packaged releases

SAIO's auto-updater (`src/update.rs`, [ADR-0021](adr/0021-packaging-distribution-and-auto-update.md))
uses an isolated `UpdateBackend` boundary (faked in all automated tests) and enforces strict
fail-closed rules for its direct HTTPS client (`ureq` with `rustls` and OS trust verification):

- **Allowlisted HTTPS hosts only.** Every request and every redirect hop (up to 5) must use
  `https://` with no embedded credentials or custom ports and an exact host match in
  `api.github.com`, `github.com`, `objects.githubusercontent.com`, or
  `release-assets.githubusercontent.com`. Non-matching hosts fail closed with `update_unsafe_url`.
- **Channel-bound release selection.** The check reads GitHub's `/releases?per_page=10` (capped at
  1 MiB), skips drafts and unparsable tags, and only offers a release whose stage
  (`dev < alpha < beta < rc < stable`) is at least as stable as the installed build. Stable builds
  never see pre-releases. See [docs/releasing.md](releasing.md#update-channels).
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
  KiB) and rendered exclusively through SAIO's safe Markdown renderer (`src/ui/markdown.rs`,
  [ADR-0019](adr/0019-safe-markdown-rendering.md)) with no HTML, no remote images, and inert links.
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
  (`gh attestation verify <file> -R Swellshinider/SAIO`). Release binaries are currently unsigned
  (no Windows Authenticode or Apple Developer ID certificate yet).
