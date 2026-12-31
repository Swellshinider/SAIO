# Agent execution

How the [workflow runner](runner.md) starts agents and test commands. The security constraints
on those processes are in [Agent clients and test
commands](../security/agent-processes.md#agent-clients-and-test-commands).

The runtime, not the client, owns the limits. A profile's permissions and the project tool
policy are translated into the client's own controls, and anything the client cannot
express is refused at start with `permission_not_enforceable`, instead of being dropped.

## Prompt

The prompt holds the task title, description and acceptance criteria, the profile's
instructions, its snapshotted [library instructions](../architecture.md#agent-instructions) and
skills, the plan item of a `per_plan_item` instance, the options of an agent that a decision
step reads, the commands of the [custom tools](#custom-tools) the profile is assigned (name,
command and a description cut to 300 characters, as the operator's text), the reports of the
steps before it, what reviewers asked for at earlier reworks and the report to return. The plan
item is between BEGIN and END lines with a code made for that prompt, and text in the item
cannot close it (see [Untrusted agent text](dynamic-nodes.md#untrusted-agent-text)). An agent
that may ask is also told how to ask (see [Questions](runner.md#questions)).

It is sent on standard input, never as an argument, so no task text reaches a shell command
line. It is at most 256 KiB.

**Working directory.** The agent's worktree. Every agent gets one, and the changes of a
profile that may neither write nor delete files are discarded, whatever its role.

**Guarded shell.** A profile with "Shell with best-effort rules" (`guarded_shell`) is told in
its prompt not to run anything destructive (deleting files or folders, `git clean`,
`git reset --hard`, `git checkout --`, formatting a disk, force pushes) and to describe such an
action in its report for the operator instead.

## Claude Code

Headless print mode with streamed JSON output (`-p --output-format stream-json --verbose`), the
exact tools of the profile (`--tools`), `acceptEdits` for a profile that may write and `dontAsk`
for the rest, `--permission-prompts none` so nothing waits for an answer that no one can give
(an agent that may [ask](runner.md#questions) does so in its report), `--effort <level>` when
the profile selects a non-default reasoning effort on a non-local provider, and the remaining
run budget as `--max-budget-usd`. The rules (allow and deny) and the permission mode go in a
settings file SAIO writes, so no rule text is on the command line.

No settings source is read besides it: `--setting-sources=` with an empty value excludes the
user's settings (allow rules, extra folders, hooks) and the repository's, and
`--strict-mcp-config` and `--disable-slash-commands` drop MCP servers, skills and commands (the
client's start-up event reports the effect). `CLAUDE.md` files are still read, as instructions.
A profile with "Load my client configuration" (`load_user_config`) runs with
`--setting-sources=user` and without `--strict-mcp-config` and `--disable-slash-commands`, so
the user's settings, MCP servers, hooks, rules and commands load and can allow more than the
profile. SAIO's `--settings` file is still read.

With [project memory](../architecture.md#project-memory) on, `--mcp-config <file>` names a
config SAIO writes next to the settings file (`<step>.mcp.json`). It declares the one server
`saio_memory`, and the `allow` rules gain its five tools, `mcp__saio_memory__memory_*`, so they
run without a prompt. `--tools` lists built-in tools only and is unchanged. The prompt gains a
short note that the tool exists, and no entry.

**Checked at start-up.** The mode is not on the command line, only in SAIO's file, so the
`permissionMode` in the client's first event shows that the file was read and valid (print mode
ignores a settings file that fails validation). That event must also list no tool outside the
plan (the structured output tool aside) and no MCP server (with the user's configuration
loaded, MCP servers and `mcp__*` tools are accepted; with project memory on, the server
`saio_memory` and its five tools are), or the client is stopped with
`client_mismatch`, and one that never sends it fails the same way. A rule that is wrong while
the file is valid is dropped by the client without a word, which this cannot see: SAIO writes
only rules it built from checked text.

## Codex

`exec --json` with `--sandbox read-only` or `workspace-write`, `approval_policy=never`, the
network and web search from the network mode, `-c model_reasoning_effort=<level>` when the
profile selects a non-default reasoning effort, and neither the user's configuration (so its MCP
servers) nor the repository's rules loaded (`--ignore-user-config`, `--ignore-rules`), unless
the profile loads the user's client configuration, which drops both flags. The sign-in is
still found through `CODEX_HOME`.

With [project memory](../architecture.md#project-memory) on, three `-c` overrides define
`mcp_servers.saio_memory` (`command`, `args` and `default_tools_approval_mode=approve`, so its
tools run without an elicitation). Values are TOML literal strings. A `.cmd` shim takes only
plain arguments; when the executable or project path cannot be passed safely, the run is
refused with `client_unsafe`.

A `workspace-write` sandbox also writes the profile's "Extra writable folders"
(`writable_roots`), passed as `-c sandbox_workspace_write.writable_roots=['<folder>',...]`. Each
must be a plain path (letters, digits and `. _ : / = , + @ -`, with no space, backslash, quote
or bracket), or the start is refused with `client_unsafe`. Adding the project's `.git` folder
lets a Codex agent commit from its worktree, which is not verified with a real client.

Sixteen features that could act outside the profile (`CODEX_OFF`: `apps`, `browser_use`,
`browser_use_external`, `browser_use_full_cdp_access`, `computer_use`, `in_app_browser`,
`in_app_local_automation`, `plugins`, `plugin_sharing`, `remote_plugin`, `hooks`,
`multi_agent`, `image_generation`, `skill_mcp_dependency_install`, `tool_suggest`,
`daemon_auto_start`) are turned off with `--disable`, except those the tool policy lists under
"Codex features to keep on" (`ToolPolicy::codex_features`). These are feature names of Codex
0.172 (`codex features list`), and a client that does not know one of them fails to start.

Codex gives no start-up report to check against, so none of this is verified at run time. It
cannot be told to have no shell
([why](../security/agent-processes.md#agent-clients-and-test-commands)), so commands can run
inside the sandbox whatever the profile says, which the sandbox and not the profile bounds. A
project's own Codex configuration applies only if Codex trusts the project, which SAIO never
asks it to.

## Antigravity

`agy` 1.5, started with `--gemini_dir=<folder> --input-format stream-json
--output-format stream-json`, `--model` unless the model is `default` (resolving grouped
effort-suffixed models such as `gemini-4-neon` with the profile's reasoning effort to their
native variant ID such as `gemini-4-neon-high`), and `--json-schema` with
the report's schema file. The prompt is one JSON line on standard input.

The folder, `.saio/runs/<run>/<node>-<instance>.agy/`, takes the place of `~/.gemini`, so the
user's settings, hooks, rules and MCP servers are not loaded. The sign-in is in the system
keyring and is still found. A profile with "Load my client configuration" is refused. The
folder holds:

- `antigravity-cli/settings.json`: `toolPermission: request-review` and the allow and deny
  rules of the table below. The workspace is read and written without a rule, commands and URLs
  need an allow rule, and a permission prompt is denied, because no one can answer it. A denied
  action fails the step (`client_failed`).
- `config/hooks.json`: a `PreToolUse` hook that denies the tools the profile does not allow,
  `search_web` included, which no permission rule stops.
- `config/mcp_config.json`: the `saio_memory` server, with project memory on.

`agy` also reads the customization folders of the repository. A repository where they could
start a program is refused with `agy_repo_config`, and deny rules keep the run from writing into
them ([Antigravity repository
configuration](../security/agent-processes.md#antigravity-repository-configuration)).

**Checked at start-up.** The `init` event must report the permission mode `request-review` and
no tool SAIO does not know, or the client is stopped with `client_mismatch`.

## Limits and cost

- **Limits.** Each is optional and unset by default. `timeout_seconds` is enforced by the backend, and a stop or a timeout ends the
  client and everything it started. `max_turns` and `max_tool_calls` are counted from the
  event stream, and a client that goes over is stopped with `limit_exceeded`. Claude Code
  writes one `assistant` line per content block, all with the id of their message, so a
  turn is a distinct message id and a tool call a distinct tool use id. A Codex item completes
  once, and a turn is a completed `agent_message` item and a call a completed command, file
  change, tool or search item, each counted once by its id. For Antigravity a turn is a finished
  `agent_response` step and a call a finished or failed `tool` step, counted by step index.
- **Extending a limit.** A limit stop keeps the instance's work (a writer's is committed to its
  worker branch, any other stays in its worktree) and blocks the node at once, whatever its
  failure action.
  - On the blocked node the operator can **Extend limit** by 1 to 10,000 (50 unless changed).
    Only the stopped instances start again, on that work, each with that many more turns and
    tool calls: what it used beyond its limit is not held against it, and the extension is not
    counted against `max_agent_runs`.
  - It is a fresh client, given the task again and told to continue from the changes in its
    worktree. The rest of its time and USD allowance carries over.
  - If another instance of the node failed for a different reason, the node takes that failure
    and only a retry is offered. A limit stop that kept no work offers only a retry.
- **Cost.** A client that reports its cost and tokens is trusted for them.
  - Claude Code gives `total_cost_usd` and `usage` (input, output and cache creation tokens are
    counted, cache reads are not). Codex gives tokens only (input and output), and so does Antigravity,
    as the sum of the steps of that start.
  - A failure carries them too: the same figures when the client got as far as its result (a
    report that did not fit, a non-zero exit), and otherwise, for Claude Code, the tokens its
    messages used so far and no cost, because the cost only comes with the result.
  - A client stopped by a timeout, a stop or a limit before then has spent more than SAIO can
    see, and `--max-budget-usd` is what caps it.
- **Failure codes.** `timeout`, `cancelled`, `limit_exceeded`, `client_failed` (a non-zero
  exit, an error result, a failed turn, or no result), `budget_exceeded` (the client's own
  cost cap), `invalid_report`, `client_missing` (not on the PATH), `client_unsafe` (an
  argument or the shim's path could not be passed safely), `client_mismatch` (its start-up
  event did not show what SAIO asked for), `log_failed` (the log folder is a link or cannot
  be made), `worktree_failed`, `agy_repo_config` (Antigravity) and `permission_not_enforceable` (checked again when the agent
  starts).

## Permissions

What each client can enforce, and so what a run is refused for. Anything marked refused ends
in `permission_not_enforceable` at the start of a run. SAIO refuses a permission a client
cannot hold rather than weaken it silently; a guarded shell is the one place the user chooses
text rules instead.

| Asks for | Claude Code | Codex | Antigravity |
| --- | --- | --- | --- |
| Read (`filesystem.read`) | `Read`, `Grep` and `Glob`. Off: none of them. | Cannot be withheld. Off: refused. | Off: a `read_file(*)` deny rule, and the hook denies the read tools. |
| Write (`filesystem.write`) | `Edit` and `Write`, with `acceptEdits`. | `workspace-write` sandbox, without `/tmp` and `$TMPDIR`, plus the profile's extra writable folders. Off: `read-only`. | The workspace is written without asking. Off: a `write_file(*)` deny rule, and the hook denies the write tools. |
| Delete (`filesystem.delete`) | No tool deletes a file, so off holds without a shell. | The patch tool deletes. Write without delete is refused. | No tool deletes a file, so off holds without a shell. |
| Shell (`shell_execute`) | The `Bash` tool, only when the profile may also read, write and delete, the network is open and the policy denies no path (a shell is not confined by the file or network rules). Else refused, unless the profile has a guarded shell (see the Guarded shell row). No `Bash` without it, except the exact commands of assigned tools (see the Tools row). | Cannot be taken away ([why](../security/agent-processes.md#agent-clients-and-test-commands)), so commands run inside the sandbox whatever the profile says. The sandbox, not the profile, bounds them. | A `command(*)` allow rule, on the conditions for Claude Code. Without the shell, a `command(*)` deny rule, or, in a conversation, one allow rule per assigned tool. |
| Guarded shell (`guarded_shell`) | The `Bash` tool even where the Shell row would refuse it, and the Tools row's writer refusal is lifted. The denied commands, the denied paths (as `Read` and `Edit` rules) and the Git rules stay, as text rules a shell can get around, and deny rules for `rm`, `del`, `erase`, `rmdir`, `rd`, `Remove-Item`, `ri`, `git clean`, `git reset --hard`, `git checkout --`, `format` and `shred` (`Bash(<command>)` and `Bash(<command> *)`) are added. The prompt asks the agent to report what it would need instead. | Changes no refusal and adds no rule; the prompt asks the same. | As for Claude Code, with `command(regex:...)` deny rules. |
| Denied commands | Deny rules `Bash(<command>)` and `Bash(<command> *)`, and `git push` when the profile may not push. An entry with a parenthesis is refused. They are text rules, and a shell can get around them. | No rules. Refused when the profile has the shell. | `command(regex:...)` deny rules that match the command wherever it starts in the line, and `git push` when the profile may not push. An entry with a parenthesis is refused. Text rules, which a shell can get around. |
| Tools (`Tool.agent_ids`) | `Bash` joins the tool list and the start-up check, with one exact allow rule `Bash(<command>)` per assigned and enabled tool and no `*` form, and the deny rules for denied commands stay, and for `git push` when the profile may not push. `dontAsk` refuses everything else. A profile that already has the shell is unchanged. A profile that can write is refused (`tool_runs_written_code`), and so is a tool that runs `git push` when the profile may not push, or `git` at all when the profile may not read Git, or `git commit` when it may not commit (`tool_git_forbidden`). | Cannot allow a list of commands. A tool counts as `shell_execute`, so the shell is left on and the shell refusals apply (any denied path, and denied commands). No restriction beyond the sandbox is enforced. | A profile that already has the shell is unchanged. Without it, a workflow step is refused, because a rule names a command and not its folder. A conversation takes one `command(regex:<command>)` allow rule per assigned and enabled tool, with the refusals and deny rules for Claude Code, and SAIO refuses a command whose folder is outside the workspace. |
| Denied paths | `Read(<path>)` and `Edit(<path>)` deny rules, for the tools the profile has. `/x` is written `//x`. An entry with `(`, `)`, `\` or `:` is refused. With the shell, refused, unless it is a guarded shell. | No rules, and reads reach the whole disk. Refused when any is set. | Refused when any is set: its path rules take no globs. |
| Allowed paths | Only the whole worktree (`**`, `**/*`, `./**` or none). Anything else is refused. | The same. | The same. |
| Network | Web tools only when the profile and the policy are both `unrestricted`. `allowlist` and `restricted` cannot be enforced and are refused. Either `disabled`: off. | `web_search` and the sandbox's network access follow the same rule. A `read-only` sandbox never has network commands. | A `read_url(*)` allow rule, or `read_url(*)` and `execute_url(*)` deny rules with the hook denying `search_web` and `read_url_content`. `allowlist` and `restricted` are refused. |
| Secrets | `selected` and `runtime_injected` are refused. SAIO has no secret store. | The same. | The same. |
| Git push (`git.push`) | Autonomous: `git push` runs like any other command. Manual: the shell and tools get the text rules `Bash(git push)` and `Bash(git push *)`, which a shell can get around. | The sandbox has no rule about push, so a profile that may write with the network on and may not push is refused. | As for Claude Code, with `command(...)` rules. |
| Open pull request (`git.pull_request`) | Manual: the shell gets the text rules `Bash(gh pr create)` and `Bash(gh pr create *)`. | No rule. A client whose profile may push or open a pull request gets the push environment ([Client environment](../security/agent-processes.md#client-environment)). | As for Claude Code, with `command(...)` rules. |
| Git read (`git.read`) | Without the shell there is no way to run Git, so there is nothing to hold. With it, off adds the text rules `Bash(git)` and `Bash(git *)`, which a shell can get around. | Refused when off: its commands run whatever `shell_execute` says, and the sandbox has no rule about Git. | As for Claude Code, with `command(...)` rules. |
| Git commit (`git.commit`) | As for read: with the shell, Manual adds `Bash(git commit)` and `Bash(git commit *)`. Autonomous changes nothing, because the runner commits a writer's work itself. | Nothing to enforce: the sandbox keeps a read-only profile from committing, and a commit in the agent's own worktree stays on its own branch. | As for Claude Code, with `command(...)` rules. |
| Questions (`can_ask`) | A continuation receives the saved answers in its prompt. | A continuation receives the saved answers in its prompt. See [Questions](runner.md#questions). | The same as Codex. |
| MCP servers | None: `--strict-mcp-config` with no config, checked in the client's start-up event. With the user's client configuration loaded, theirs. With project memory on, `saio_memory` and nothing else. | The user's configuration is not loaded unless the profile loads it. A project's own applies only if Codex trusts the project, which SAIO never asks. Not verified at run time. With project memory on, `saio_memory`. | None: SAIO's folder configures no server. With project memory on, `saio_memory`, allowed by the rule `mcp(saio_memory/*)`. |
| Other features | Skills, slash commands, hooks and plugins of the repository and the user are not loaded, unless the profile loads the user's client configuration. | Sixteen features that act outside the profile are turned off unless the policy keeps them on (see Codex above). | The hook denies browser, subagent, schedule, plugin and image tools. The repository's rules and skills are read (see [Antigravity](#antigravity)). |

A profile with no tool at all (Claude Code or Antigravity without read, write, shell, web or a
custom tool) is refused.

The default tool policy denies `/etc/**`, `~/.ssh/**`, `**/.env` and `**/.git/**`, and the
commands `rm -rf /` and `sudo *`, with the network disabled. The user edits or empties these
lists in Limits and tools. With them, a Codex agent is refused until both lists are empty, an
Antigravity agent until the denied paths are empty, and
a Claude Code agent with the shell is refused until the policy denies no path and the network
is open, unless it has a guarded shell. A Claude Code agent without the shell (or with a guarded
shell) enforces `denied_paths` automatically and does not require clearing the list. Allowlist
and restricted network, restricted allowed-path lists (`allowed_paths` other than empty or
whole-worktree `**`, `**/*`, `./**`) and secrets are refused on every client in workflow runs.
Workflow validation, `/config` tools, and run pre-checks run these permission enforceability
checks before execution and name the exact step, agent, and field that blocked the run. Model
fallbacks are not used.

A commit in the agent's own worktree cannot leave it: the worktree is on its own branch, and
before SAIO commits, discards or merges there it checks that the Git folder, the `.git` file
and the branch are the ones it made, or the node fails with `worktree_failed`. The agent can
still commit as often as it likes on that branch. What it cannot be held from, with an
unconfined Claude Code or Antigravity shell, is running Git on the project itself, which is why that shell
needs every permission unless the user takes a guarded shell.

## Custom tools

A tool is one exact shell command the operator wrote, `Tool { id, name, description, command,
enabled, agent_ids }`, kept in the project's tool policy (`ToolPolicy.tools`) and assigned to
global agent profiles by agent id (`Tool.agent_ids`). A run's snapshot of the policy therefore
carries its tools, and copy-from carries them with the tool policy. A tool has no arguments,
working directory, environment or timeout of its own, because no client can enforce them for one
command: Claude Code and Antigravity allow a command per rule, and Codex has no rule for commands
at all.

The store accepts a command of 1 to 200 characters made only of ASCII letters and digits, spaces
and `_ . / : = , + @ % -` (an allowlist, so no shell syntax, glob, quote, control or invisible
character gets through and the string a client matches is the command that runs), with runs of
spaces made one, that does not match the policy's denied commands (`tool_command_denied`, also
when a denied entry is added that hits a tool). The store checks this with the runner's own
matcher (`is_denied` in `src/run/engine/denylist.rs`), so a tool is judged the way a test
command and a shell rule are. Tools can be disabled or deleted in Limits and tools at any time.

A disabled tool is not granted and is not in the prompt.

When a run is started, every assigned, enabled tool is checked against the policy the run will
carry, with the profile: a match with a denied command is refused with `tool_denied`, a writer
on Claude Code or Antigravity without the shell or a guarded shell with `tool_runs_written_code` (it could
write code and run it through `cargo test`, around the denied paths and the network rule), a Git command the profile
may not run, including `gh pr create` when pull requests are Manual, with `tool_git_forbidden`,
and a stored command that is not plain (a
document edited by hand) with `tool_command_invalid`. These four are shown as they are, and
every other refusal as `permission_not_enforceable`. The backend runs the same checks again
when the agent is launched, and there any refusal ends the node as
`permission_not_enforceable`, because that is the one code a node failure carries for this.

No client confines what a tool command itself does, so the operator is trusting the
commands they add: [what remains
exposed](../security/agent-processes.md#agent-clients-and-test-commands).

## Environment

A client or a test command starts with the [environment
allowlist](../security/agent-processes.md#client-environment) and nothing else of SAIO's
environment. A client also gets the variables the tool policy names under "Extra environment
variables for clients" (`ToolPolicy::inherit_env`), read from SAIO's own environment. No
provider key passes unless the user names it there: the client signs in with its own login. A
profile on a local server provider runs Claude Code with the server's address and a placeholder
key instead ([local servers](../security/agent-processes.md#local-servers)).

## Starting the client

The client is found only on the PATH (absolute entries outside the project, never the
project folder or the current directory) and started as a direct executable, with the
agent's worktree as its working directory. A start that fails because the program is busy
for a moment (an update writing it, a scanner holding it) is tried again for up to two
seconds, and any other failure to start is `client_failed`.

On Windows an npm-installed client is a `.cmd` shim, and starting a `.cmd` goes through
`cmd.exe`, whose quoting cannot be trusted with arbitrary text. So a real `.exe` anywhere on the
PATH is preferred, and only if there is none is the shim used. Then every argument and the
shim's own path must be made of plain characters, listed under [Agent clients and test
commands](../security/agent-processes.md#agent-clients-and-test-commands), or nothing is started
and the node fails with `client_unsafe`. The arguments are always fixed flags, a checked model
name, a number and the names of files SAIO writes under `.saio/runs/<run>/`, which the client is
given as a path relative to its worktree (`../../../runs/<run>/<file>`), so no project path,
task text or schema text is ever an argument of a shim. The schema Claude Code takes inline
(`--json-schema`) is therefore left out for a shim: the prompt still carries it, and the report
is validated all the same. The shim is not resolved to the script behind it, because that cannot
be verified.

Antigravity takes only absolute paths, so `--gemini_dir` and `--json-schema` name files under
`.saio/runs/<run>/` in full. A shim whose arguments are not plain is refused all the same.

## Logs

Output (standard output and standard error together) is written line by line to
`.saio/runs/<run>/<node>-<instance>-<round>.jsonl` as it streams, next to the settings and
schema files of that start, and an event's detail stays a code, never output. [Logs and
redaction](../security/agent-processes.md#logs-and-redaction) owns how each line is redacted and
bounded, the log size cap, and what the redactor does and does not catch.

## Test commands

The commands of a `TestPipeline` are written by the operator in the workflow and checked
against the tool policy's denied commands first. They run **without a shell**, one after the
other, in the node's worktree, with the environment allowlist above, until the first one
fails (the rest are counted in `not_run`).

- A command is split into words, with single and double quotes grouping words and nothing
  expanded. A command that needs a shell to mean what it says is refused with
  `command_unsupported`, before any command of the node runs: `|`, `&`, `;`, `<`, `>`, `(`,
  `)`, `$`, a backtick, a line break, an unterminated quote, or `NAME=value` before the
  program.
- The program is a bare name found on the PATH only (`command_missing` otherwise, also for
  a name with a path separator). On Windows a `.exe` wins over a `.cmd` shim such as `npm`,
  and a shim only gets plain arguments (the same characters as above, so no quoted space).
- The node's `timeout_seconds` covers all the commands. A timeout or a stop ends the command
  and what it started (`timeout`, `cancelled`). Without a timeout the commands run until they
  end or are stopped.
- Each command's result keeps the last 4 KiB of its output (standard error included),
  redacted, and its text redacted and cut at 200 characters, in the `TestReport.v1` stored on
  the node (at most 64 KiB, outputs dropped if it would be more).
- The commands run the repository's own test suite, so they run its code with the operator's
  rights and without a sandbox. See
  [Security](../security/agent-processes.md#agent-clients-and-test-commands).

## Denied commands

A `TestPipeline` command is checked against the tool policy's denied commands before it runs.
The command is split at `;`, `&`, `|` and line breaks. In each part, leading `NAME=value` words
and wrappers such as `env` are skipped, the program is reduced to its plain name, and quotes and
extra spaces are ignored.

The plain name is the file name in lower case, without trailing dots and spaces (Windows ignores
them) and without `.exe`, `.cmd`, `.bat` or `.com` (it runs those without being asked), on every
platform, so the policy fails closed wherever it is read. The entries are read the same way, so
`SUDO *`, `sudo.exe *` and `Sudo.Cmd *` are one entry, and `npm.cmd publish` is denied by `npm
publish`. A part is denied when it equals an entry, continues it after a space, or starts with
an entry that ends in `*`.

The backend checks again the program it found on the PATH and its arguments (`command_denied`),
because that is what runs. Command or
process substitution (`$(...)`, backticks) hides what runs, so a policy with denied
commands refuses it.

This is text matching, not a shell parser, and a determined author can still disguise a
command. The client's sandbox is the barrier that holds for an agent, see
[Agent execution](#agent-execution). A test command is in no sandbox at all, see
[Test commands](#test-commands). The event trail records the position of a denied
command, never its text, because a command may carry a secret. Names that only look like
another (a lookalike letter) are not caught.
