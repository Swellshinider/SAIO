# Git and gh

The project folder and its Git configuration are untrusted: a copied repository can carry
hooks, a file system monitor, filters, merge drivers, remote programs and settings that
run programs. The runner starts these processes only through `src/run/git.rs`, from worker
threads and never inside a database transaction (starting a run, `prepare`, asks Git on its
caller's thread, for up to a minute per question, so a screen must call it off its UI thread).
`--no-verify` is passed and `core.hooksPath` set (see below) unless the policy's "Run
repository Git hooks" is on, and `--no-gpg-sign` and `--no-signed` are passed unless its "Sign
commits" is on; `--no-verify-signatures` is always passed:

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
| `git rev-parse --verify`, `rev-list --parents -n 1`, `for-each-ref --contains`, `commit-tree <tree> -p <parent> -p <parent> [-S] -F -`, `update-ref <ref> <new> <old>` | A source control step with instructions, giving its join's merge commit the message an agent wrote | The run branch and a commit id SAIO recorded; the message, redacted, one line, on standard input | Same tree and parents. Only a merge commit at the tip of the run branch that no other local branch contains and no push of the run was started since or is waiting, and no join with an open conflict. `update-ref` refuses a branch that moved. The author is `SAIO`. `-S` only when Sign commits is on and `commit.gpgsign` is true. |
| `git add -A`, `diff-index`, `commit --no-verify --no-gpg-sign --file -` | Operator Commit in a thread | Editable multi-line message on standard input | In a Worktree thread only in the registered worktree after identity checks; in a Local thread the project checkout. No shell or editor. No commit when nothing changed. |
| `git reset --hard`, `git clean -ffdxq` | After an agent whose profile may not write or delete finishes, or confirmed Discard in a Worktree thread | Fixed | Only inside a worktree SAIO made and has checked. |
| `git reset --hard`, `git clean -fdq --exclude=/.saio/` | Confirmed Discard in a Local thread | Fixed | The project checkout. Ignored files, nested repositories and `.saio/` stay. |
| `git merge --no-ff --no-verify --no-verify-signatures --no-gpg-sign` | A join (Integration or a committing source control step), and the trees of agents and test pipelines | A full `refs/heads/...` name | Only inside a worktree SAIO made and has checked. A conflict is aborted, except in a join, which [keeps it open](../agents/runner.md#merge-conflicts). |
| `git ls-files --unmerged -z`, `rev-parse --verify --quiet`, `merge-tree --write-tree --no-messages HEAD <ref>`, `hash-object --no-filters -- <path>` | A join's merge conflicts, and checking a resolution | A full `refs/heads/...` name; paths Git reported, with no link among their folders | Only inside a worktree SAIO made and has checked. `merge-tree` writes objects only. |
| `git diff --name-only -z [--cached] <tree>`, `ls-files --others --exclude-standard -z`, `write-tree`, `diff-tree -r --name-only -z <tree> <tree>`, `grep -l -z --no-textconv -e <marker> <commit>`, `rev-list --first-parent --parents <commit>..HEAD` | Refusing a resolution that changed anything but the conflicted files | Object ids Git gave | Read only, apart from the tree objects `write-tree` stores. |
| `git diff --no-ext-diff --no-textconv --no-renames --no-color <tree> -- <path>` | Showing what an agent changed while its resolution waits for review | The tree Git wrote for the conflict and a checked path | Read only, in the conflict's own worktree. Output is capped, sanitized and redacted plain text. |
| `git update-index --add --remove -z --stdin`, `commit --no-verify --no-gpg-sign -m <text>` | Concluding a resolved conflict | The conflicted paths on standard input, taken literally | Only inside a worktree SAIO made and has checked. Stages those files and no others. The author is `SAIO`. |
| `git merge --no-ff --no-verify --no-verify-signatures --no-gpg-sign`, `git merge --abort` | Operator Merge of a thread into its recorded base branch | Checked thread branch; fixed abort arguments | Project checkout only when on `base_branch`, clean and not mid-merge or rebase. A conflict aborts and leaves the checkout exactly as it was. |
| `git branch -d -- <branch>` | A thread's worktree was made and its start failed | A branch name that passed the name check, then `--` | Never `-D`: a branch with unmerged work stays. Run after the tree is removed. |
| `git remote get-url [--push] -- <remote>` | Source control or a thread Git job | The policy's remote (default `origin`), one safe name component (`remote_invalid` otherwise) | Reads the repository's configuration. |
| `git ls-remote --exit-code --heads --upload-pack=git-upload-pack -- <url> refs/heads/<branch>` | Source control, reconciliation or a thread Git job | The run or thread branch | Read only. Network. |
| `git push --no-verify --no-signed [--force-with-lease=refs/heads/<branch>:<sha>] --receive-pack=git-receive-pack -- <url> <source>:refs/heads/<branch>` | After that action's push approval, at once when the step skips approvals, or at the operator's Push in a thread | The run or thread branch | The source is the branch's ref, or, after a run's push approval, the commit the approval was asked for: a branch that moved since is not pushed and the approval is asked again. Unforced, unless the source control step sets Force push: then with a lease on the commit at the effective push URL. An absent branch uses an empty expected commit and must remain absent. A thread push is never forced. Network. |
| `git config --system\|--global --includes --get-regexp` and `--get-all` | Before a network call | `credential.*helper` and `core.sshCommand` | Reads the operator's own files, never the repository's. |
| `gh pr list --head <branch> --state open --json number` | Source control, reconciliation or a thread PR job | The run or thread branch | Read only. Network. |
| `gh pr create --head <branch> [--base=<base>] --title=<title> --body-file -` | After that action's pull request approval, at once when the step skips approvals, or at the operator's Open pull request in a thread | The title is one `--title=` argument and the body goes on standard input. The base is the run's or thread's recorded base branch, left out when there is none (the repository's default branch) | Network. Separate approval from push. `GH_REPO` selects the repository from the policy remote's effective push URL. |
| `gh pr list --head <branch> --state merged --json headRefOid` | A source control step set to merge | The run branch | Read only. Network. Only a pull request merged at the local commit counts. |
| `gh pr view <branch> --json number,url` | Before a source-control merge | The run branch | Read only. Looks up the PR number and its GitHub host. Network. |
| `gh api --hostname <host> --method PUT repos/{owner}/{repo}/pulls/<number>/merge --raw-field merge_method=<method> --raw-field sha=<sha>` | After that action's merge approval, or at once when the step skips approvals | The PR number and host looked up for the run branch and its local commit, and the step's merge method (`merge`, `squash` or `rebase`) | The synchronous endpoint merges into the PR's base only at the expected commit. It respects branch protection and refuses a required merge queue without scheduling a merge. Network. |
| `gh pr checks --json name,state,bucket,workflow <branch>` | A source control step waiting for pull request CI checks | The run branch (`is_safe_branch`) | Read only. Network. Failing check summaries are sanitized, redacted and bounded to 4 KiB. |
| `git fetch --no-tags --no-recurse-submodules --upload-pack=git-upload-pack --quiet -- <url> refs/heads/<base>`, `git merge --ff-only --no-overwrite-ignore` or `git update-ref` | After a source-control merge when `update_base_branch` is enabled | The recorded safe `base_branch` and the policy remote's fetch URL | Fetches into `FETCH_HEAD` only. Fast-forwards only when local `base_branch` is an ancestor of `FETCH_HEAD`; skips dirty checkouts or colliding gitignored files (when on `base_branch`) and diverged local branches without overwriting local work. Network. |

Thread Git actions require an idle, unarchived thread. In a Worktree thread commit and discard
operate only on the registered worktree after the tree and identity checks. A Local thread has
no branch of its own: its commit and discard act on the project checkout, and Merge, Push and
Open pull request are refused (`git_action_local_unsupported`). Discard requires confirmation.
Local commit and discard are refused with `local_turn_active` while another Local conversation
has an active turn in the project checkout.
Merge writes to the project checkout: it requires the recorded `base_branch`
to be known and validated with `is_safe_branch`, the checkout to be on that branch and clean,
and no merge or rebase in progress. Otherwise it refuses with `base_branch_unknown`,
`merge_base_dirty` or `merge_base_moved`; a conflict is aborted with the checkout unchanged.

An operator clicks Push and Open pull request separately, and the job runs at once, with no
confirmation card. Each click creates a persisted `GitJob` for one action, bound to its
thread, branch and the head SHA at click time, and withdraws a job still pending from an
earlier click. A head that moves before the remote call withdraws the job
(`git_approval_stale`), and a new click is needed. The job checks whether the remote already
has that head or the PR already exists before acting, so retries do not duplicate the effect.
Push is never forced. Push and `gh` run on their own workers, off the supervisor and UI
threads, with the Git settings (hooks, signing, remote) of the project's current policy. These
are operator jobs, separate from the agent-turn effect gate, which lets an agent commit, push
or open a pull request only when its profile sets that action to Autonomous
(`git_commit_denied`, `git_push_denied`, `git_pr_denied` otherwise).

Changes paths and diff text are untrusted. Git output is bounded by `OUTPUT_LIMIT`, then
sanitized with the agent file-diff helpers (`sanitize_multiline`/`strip_unsafe`) and redacted;
the Inspector renders plain text only and marks truncation. Diff commands are in the Git
layer's `CHECKED` list and always use `--no-ext-diff --no-textconv`. External diff and textconv
programs never run, including ones named by repository configuration or attributes.

Every one of them:

- **Is found only on the PATH**, in absolute entries outside the project folder (compared
  with links resolved, without a `\\?\` or `\\?\UNC\` prefix — converting `\\?\UNC\server\share`
  to `\\server\share` so Windows network shares work with `git worktree add` — and, on Windows,
  ignoring case), never in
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
  error is dropped for `git` and read to an 8 KiB limit on a separate pipe for `gh` (so
  `gh pr checks` can recognize when no checks have been reported yet without mixing stderr
  into JSON output), standard output is read to a limit (where an answer depends on all of
  it, output beyond the limit is a failure, never a guess), and
  raw process output is never stored: events carry codes and numbers only, Git job details
  contain short sanitized codes or PR/branch notes, and Changes exposes only bounded,
  sanitized and redacted text.
- **Runs with a timeout** and, on Windows, kills the process tree.
- **Has the code-running settings overridden**, for every command that could reach them:
  - Always: `core.fsmonitor=false`, `protocol.ext.allow=never`,
    `GIT_ALLOW_PROTOCOL=file:https:http:ssh` (no `ext::` and no `git://` with its proxy
    command), `merge.verifySignatures=false` (and `--no-verify-signatures`), `gc.auto=0` and
    `maintenance.auto=false`.
  - **Hooks**, unless the policy's "Run repository Git hooks" is on: `core.hooksPath` points
    at an empty folder SAIO owns (if anything is found in it, or it is a link, Git is not
    started, and starting a run fails with `git_setup_unsafe`), and commit, merge and push
    pass `--no-verify`. With it on, the repository's hooks run with the operator's rights.
  - **Signing**, unless the policy's "Sign commits" is on: `commit.gpgsign`, `tag.gpgsign`
    and `push.gpgsign` are off, `gpg.program`, `gpg.openpgp.program`, `gpg.x509.program`,
    `gpg.ssh.program` and `gpg.ssh.defaultKeyCommand` are blank, and commit, merge and push
    pass `--no-gpg-sign` or `--no-signed`, so a commit that carries a forged `gpgsig` header
    cannot make Git start the repository's program. With it on, the repository's signing
    configuration, and the program it names, applies.
  - Every job of a run uses an immutable handle with the Git settings of the run's policy
    snapshot, including commits after an agent finishes. A conversation's Git action captures
    the project's current policy in its own handle. Handles share locks and worktree ownership;
    a policy change or another action cannot change a job's settings.
  - **Attributes** are read from the empty tree (`GIT_ATTR_SOURCE`, Git 2.40 and later), so
    a `.gitattributes` in the repository cannot attach a filter or a merge driver to a file.
    `$GIT_DIR/info/attributes` is still read, so the repository's own configuration is
    listed (its file, what it includes, and the worktree's `config.worktree`) and every
    `filter.<name>.clean|smudge|process` is blanked, with `filter.<name>.required` turned
    off (an empty filter does nothing), and every `merge.<name>.driver` is replaced by
    `git merge-file`, the same three-way text merge Git does itself. A blank driver would
    not do: Git cannot start it and reports a conflict on every merge. If the repository
    defines more settings than the output limit, Git is not run for that command.
  - **Remotes.** SAIO pushes to and asks the policy's remote (`ToolPolicy::remote`, default
    `origin`), whose name must be one safe name component, capitals allowed, or the start of
    a run and the network calls are refused with `remote_invalid`. It is used by URL, as
    `git remote get-url --push` gives it, for lookups, leases and pushes,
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
    All PR queries, creation and merges set `GH_REPO` and `GH_HOST` from the policy remote's
    effective push URL. HTTPS, HTTP and SSH repository URLs are accepted, with transport
    credentials excluded from these selectors. A missing remote or a URL that cannot identify
    a GitHub repository fails before `gh` starts.
- **Gets only checked names.** Run and task ids, the
  [names derived from node ids](../agents/runner.md#starting-a-run), and generated branch components, are
  lowercase letters, digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..`, no `.lock` ending
  and at most 64 characters, are passed after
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

- **Reconciliation contacts the policy's remote before the push is approved**: a
  read-only `ls-remote` and `gh pr list`. The URL is the repository's own choice
  (`remote.<name>.url`, `pushurl`, and any `url.<base>.insteadOf` or `pushInsteadOf`),
  restricted to the `file`, `https`, `http` and `ssh` protocols and never a transport
  helper. A hostile repository can therefore make SAIO send those two lookups to a host it
  names, and, with `http.proxy`, through a proxy it names, or turn off `http.sslVerify`. They
  carry only the branch name and the operator's own credentials for that host. That is the
  same exposure as running `git fetch` in the repository, and the push still needs the
  operator's approval unless the step skips approvals. `gh pr list` also asks the repository
  host.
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
  [Agent clients and test commands](agent-processes.md#agent-clients-and-test-commands)).
- An agent that runs in a worktree can write to it, its `.git` file included. The checks
  above stop that file, the branch and the Git folder from redirecting a commit, but not
  the agent from running Git itself in the worktree. The client's sandbox, not SAIO's Git
  layer, limits that.
