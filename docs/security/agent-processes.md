# Agent clients and test commands

The runner starts the native clients and the test commands of a workflow. The code is in
`src/run/backend.rs`, `agent.rs`, `process.rs` and `redact.rs`. The runner starts them only for a
run that the operator, a trigger or the task automation started. A run's conversation reads the logs back through
`src/run/logs.rs`, which accepts only a plain run name, derives a plain one from the step id, refuses a link at every part
of the path, reads at most 512 KiB from the end and shows the redacted text as plain text,
without terminal escape sequences, control characters or invisible format characters (zero-width
and bidirectional controls), so a client cannot draw over the screen or reorder what is read.
The Agent view reads the same lines as a conversation (`src/run/transcript.rs`). It cleans each
string after the JSON is decoded, because an escape such as `` only becomes a control
character then, and cuts it to a bound. Agent messages and expanded reasoning render through
[safe Markdown](../security.md#safe-markdown). Tool I/O, diffs, approvals, agent questions, errors and raw
logs render as plain text, and agent output is never treated as a path, clickable link or
command.
These are the processes:

| Process | When | Arguments | Constraints |
| --- | --- | --- | --- |
| `claude` | An agent node whose profile uses Claude Code or a local server (llama.cpp, LM Studio) (a tool's command runs inside it, as `Bash`, and is never an argument) | Fixed flags, a checked model name, a number and a path relative to the worktree (`../../../runs/<run>/<file>`), and the inline schema where the program is started directly. See [Permissions](../agents/agent-execution.md#permissions). | The agent's worktree. The prompt on standard input. |
| `codex` | An agent node whose profile uses Codex | Fixed flags and `-c key=value` settings from a fixed set, a checked model name, `-`, and the same relative path. | The same. |
| `agy` | An agent node whose profile uses Antigravity | Fixed flags, a checked model name, and the absolute paths of its configuration folder and schema file under `.saio/runs/<run>/`. | The same. |
| A test command | A `TestPipeline` node | The words of the operator's command, with quotes grouping and nothing expanded. | The test worktree. No shell, a bare program name from the PATH, no input. |
| `taskkill /T /F /PID <pid>` (Windows), `/bin/kill -9 -- -<pid>` (Linux and macOS) | A timeout or a stop | The pid of a process SAIO started. | Stops that process and what it started: on Windows by parent, on Unix the process group the client was made the leader of. |

Every client and test command:

- **Is found only on the PATH**, in absolute entries outside the project folder, like `git`
  (see [Git and gh](git.md#git-and-gh)), and is started as a direct executable. On Windows a real
  `.exe` wins over an npm `.cmd` shim. A shim is started through `cmd.exe`, so it only
  receives arguments made of letters, digits and `. _ : / = , + @ - [ ] '` (the brackets and
  quote spell the TOML list of Codex's extra writable folders), and its own path may only
  hold letters, digits, spaces and `. _ - :  /`, or nothing starts (`client_unsafe`). No task text, schema text, project path
  or user-written value is ever such an argument: the prompt is on standard input, the rules
  and the schema are in files SAIO writes, and the model name is checked.
- **Starts with an environment allowlist**, listed under
  [Client environment](#client-environment): the system and temporary folders,
  the home and `XDG_*` variables a client needs to find its own sign-in, and for a client
  alone `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS` and its own `CLAUDE_CONFIG_DIR`,
  `CODEX_HOME` or Antigravity sign-in variables (a test command gets none of those), the locale, the proxy and certificate variables, and a
  `PATH` rebuilt without relative or project entries. **No `GIT_*` variable, no `GH_TOKEN` or
  `GITHUB_TOKEN`, no `NODE_OPTIONS`, and no provider key passes**, unless the user names it as
  an extra environment variable for clients in the tool policy. A client whose profile may
  push or open a pull request also gets `SSH_AUTH_SOCK`, `GH_HOST` and `GH_CONFIG_DIR`. SAIO
  never stores or injects provider credentials of its own: a client signs in with its own login,
  and a local server's client gets a fixed placeholder key
  ([Local servers](#local-servers)).
- **Runs with a stop signal and any configured timeout.** A timeout or a stop ends the
  process and what it started. Standard error is read with standard output, and both are read
  to their end by a thread, in chunks. No line over 1 MiB is held, a log stops at 32 MiB, and
  what a client prints after it ended is ignored.
- **Is limited by the client's own controls** as configured from the profile and the tool
  policy, which SAIO refuses to start without (`permission_not_enforceable`), and by the
  profile's configured turn and tool-call limits, counted from the event stream. Claude Code
  and Antigravity are also checked against their own start-up event.
- **Writes its output redacted.** The log of an agent is `.saio/runs/<run>/<node>-<n>-<round>.jsonl`.
  It is redacted before it is written (see [Logs and redaction](#logs-and-redaction)), made with the
  folders above it checked for links and the file created new, and events and errors carry
  codes only. The same files hold the settings and schema SAIO wrote for the client.

What remains exposed, and is not neutralized:

- **Custom tools are commands the operator wrote.** A tool is one exact shell command
  ([custom tools](../agents/agent-execution.md#custom-tools)), stored with the tool policy and checked against its
  denied commands. Claude Code allows it with one exact rule per tool, so a read-only agent can
  run it and no other command, but the command itself is not confined by the client's file or
  network rules (an Antigravity rule names a command and not its folder, so its workflow steps
  refuse an agent that has tools and no shell) and may read, write
  or reach the network as the command does (a test run
  executes repository code). An agent that can write and has no shell is refused a tool, because
  it could write code and run it through the tool. Codex cannot allow a list of commands, so an
  agent with a tool gets a full shell inside its sandbox, and the sandbox is all that bounds it.
- **A client has the operator's sign-in and the network.** Its own provider calls are the
  point. The sandbox of Codex bounds writes and, in a `workspace-write` sandbox, network
  commands. The shell tool of Claude Code and Antigravity is not confined by file or network
  rules, so it is
  only given to a profile that may do everything, with the network open and no denied
  paths (the exception is the exact commands of custom tools, see the item above), or to a
  profile with a guarded shell, where the denied paths, the denied and destructive commands and
  the Git rules are text rules the shell can get around. Denied commands are text rules in every
  client, and a determined agent can disguise a command.
- **The repository is untrusted input to the client.** It reads `CLAUDE.md`, `AGENTS.md` and
  the files it is pointed at, and may follow instructions in them, within the permissions
  above. For Claude Code no settings source is read but SAIO's own file (`--setting-sources=`,
  verified: neither the user's allow rules, folders and hooks nor the project's apply), and
  MCP servers (apart from the project memory one, when it is on), skills and slash commands are
  off, unless the profile has "Load my client
  configuration": then the user's settings (`--setting-sources=user`), MCP servers, hooks,
  rules and commands load and can allow more than the profile. Its start-up event is checked: the
  permission mode (which comes only from SAIO's file, so it shows the file was read and valid),
  the tools and the MCP servers must be what was planned, or the client is stopped
  (`client_mismatch`). What is not seen: a rule inside a valid file that the client drops
  without a word, and `CLAUDE.md` files, which are instructions it follows. For Codex the user's
  configuration and rules are not loaded (unless the profile loads them), and sixteen features
  that act outside the profile (apps, browsers, computer use, plugins, hooks, other agents,
  image generation, a daemon, ...) are off unless the policy keeps them on, but it gives no
  start-up report, so none of this is checked at run time. A
  project's own configuration applies only if Codex trusts the project, which SAIO never asks
  it to. Codex also cannot be told to have no shell: `shell_tool` is turned off without
  `shell_execute`, but `unified_exec` stays on when asked to go (checked on Codex 0.172), so
  `shell_execute` does not limit its commands, only the sandbox does. Antigravity reads the
  repository's [customization folders](#antigravity-repository-configuration) too.
- **Test commands run code with the operator's rights and in no sandbox.** They run the
  repository's own tests, which include what an agent just wrote. They get the allowlisted
  environment, start directly, and use a stop signal and any configured timeout. Run workflows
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
- **Plan items and decisions are untrusted text.** A fan-out takes at most the budget's "Max
  plan items" (default 16, 1 to 256; more block the step, they are never cut), each cut to 200
  characters (title), 8,192 (description) and
  16 paths of 300, redacted with the report that held them. A decision's choice must equal one
  of the options the operator wrote, its `reason` is at most 512 characters, and its count is a
  number up to 32 that is then kept between the node's own `min_instances` and
  `max_instances`, so an agent cannot start more instances than the workflow allows, and the
  concurrency and budget limits still apply. An item reaches only the prompt of its own
  instance (the planner's report and other per-item nodes' reports are left out of it), and
  the run's conversation as plain text. It never becomes a path, a branch name (those come from the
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
- **Git.** A shell that is not confined (Claude Code's or Antigravity's) can run Git on the project itself, and
  the `git.read` and `git.commit` rules for it are text rules it can get around. What an agent
  commits in its own worktree stays on its branch, because SAIO checks the Git folder, the
  `.git` file and the branch before it commits, discards or merges there. The Codex sandbox has
  no rule about Git, and an extra writable folder that holds the project's `.git` folder lets a
  Codex agent write the project's repository.

## Antigravity repository configuration

`agy` reads the folders `.agents`, `.agent`, `_agents` and `_agent` from its working directory
up to the repository root, even on a configuration folder of SAIO's, and runs the hooks it
finds there, outside every rule of the profile. `src/run/agent/antigravity.rs` holds that off:

- A folder that holds `plugins/` or a `.json` file other than `rules.json` and `skills.json`,
  or that cannot be read, stops the start with `agy_repo_config`, for a run step and for a
  conversation. A conversation is checked again before each turn.
- A run has a `write_file` deny rule for each of the four folders, and a conversation rejects a
  write or delete of such a file without asking.

Rules, skills, `AGENTS.md` and other markdown load as instructions. An approved or allowed shell
command can still create such a file, which the next check sees.

## Client environment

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
  `CLAUDE_CONFIG_DIR` and `CLAUDE_CODE_GIT_BASH_PATH`, `CODEX_HOME`, or `AGY_ADC_AUTH`,
  `GOOGLE_CLOUD_QUOTA_PROJECT` and `GOOGLE_CLOUD_LOCATION` (an enterprise sign-in of
  Antigravity). A test command gets
  none of those.
- Proxy and certificate variables (`HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` and
  the lower case forms, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`).

A client whose profile may push or open a pull request (`git.push`, `git.pull_request`) also
gets `SSH_AUTH_SOCK`, `GH_HOST` and `GH_CONFIG_DIR`.

A client also inherits the variable names the tool policy lists under "Extra environment
variables for clients" (`ToolPolicy::inherit_env`), read from SAIO's own environment. A name
that is not a plain variable name (letters, digits and `_`, not starting with a digit, at most
128 characters), one already passed, and `PATH`, `NoDefaultCurrentDirectoryInExePath` and
`NO_COLOR` are skipped. A test command does not get them. The values of the variables passed
on whose names look secret are taken out of the logs ([Logs and redaction](#logs-and-redaction)).

Otherwise no `GIT_*` variable, no `GH_TOKEN` or `GITHUB_TOKEN`, no `NODE_OPTIONS`
or loader variable, and no provider key (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, ...) passes.
The model is the native subscription model: the client signs in with its own login, which
keeps the sign-in in its own configuration. SAIO never stores provider credentials, and a key
in SAIO's environment reaches a client only when the user lists its name as an extra
environment variable.
The agent process still shares the operator's account, and the client's own sign-in is
available to it by design.

### Local servers

A profile on a local server provider (`llama-cpp`, `lm-studio`) runs `claude` with the
provider's address, which is `http://` on `localhost`, `127.0.0.1` or `[::1]` with an optional
port and nothing after it (`endpoint_invalid` otherwise, checked when it is saved and again when
the client starts). A run uses the address it snapshotted when it started; a conversation reads
it when its session opens. The client loses the proxy variables (`HTTP_PROXY`, `HTTPS_PROXY`,
`ALL_PROXY`, either case), every `ANTHROPIC_*` and `CLAUDE_CODE_USE_*` variable it would otherwise
get (a `CLAUDE_CODE_USE_*` switch sends it to a cloud provider instead of the base URL), and
`CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, and gets:

- `ANTHROPIC_BASE_URL`, the address;
- `ANTHROPIC_AUTH_TOKEN`, the fixed placeholder `saio-local`, which the servers do not check and
  which keeps Claude Code from asking for its own sign-in;
- `ANTHROPIC_DEFAULT_OPUS_MODEL`, `ANTHROPIC_DEFAULT_SONNET_MODEL` and
  `ANTHROPIC_DEFAULT_HAIKU_MODEL`, the profile's model, so the client's internal requests name a
  model the server has;
- `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1`.

A profile with "Load my client configuration" is refused on a local server provider
(`permission_not_enforceable`), because the operator's own settings could set another address.
A local server provider has no subscription usage query.

A check result is stored only when the provider still has the address it checked, so a check
that finishes after the address changed is dropped. A conversation's session reopens when the
address changes.

## Subscription usage query

The query for a client's subscription limits starts outside a project, when the user asks for it
or after conversations stop working. It runs from `usage-query/`, an empty folder in SAIO's
configuration folder, with the client's environment above, without any project's extra variables.
`PATH` entries inside that folder or an open project are skipped. No model turn runs.

- Claude Code starts with `--restricted --setting-sources= --strict-mcp-config
  --disable-slash-commands --no-session-persistence --tools=`, so no settings, hooks, MCP server
  or tool of the operator or a project loads.
- Codex starts as `app-server` with the features SAIO turns off disabled and reads the
  operator's configuration. No thread is started.
- Antigravity runs `agy usage --json`, which takes no isolation options.

## Model catalog discovery

To list each enabled native client's available models and per-model reasoning effort levels,
SAIO starts the client outside any project from `model-query/`, an empty folder in SAIO's
configuration folder, with the client environment allowlist above and a 45-second timeout.
`PATH` entries inside that folder or an open project are skipped, and no model turn runs.

- Claude Code starts with `--restricted --setting-sources= --strict-mcp-config
  --disable-slash-commands --no-session-persistence --tools=` and sends only `initialize`.
- Codex starts as `app-server` with the features SAIO turns off disabled and sends `initialize`,
  `initialized` and `model/list`. No thread is started.
- Antigravity starts as `agy acp --gemini-dir=agy` on an isolated subfolder with strict tool
  permissions and hooks denying all tools, sending only `initialize` and `session/new`.

All returned model ids and labels are untrusted client output: ids must pass `safe_model`,
display names are stripped and length-capped via `sanitize_line`, at most 64 models are kept
per provider, and the child process tree is killed when the query finishes or times out.

The answer is untrusted text: numbers are bounded, names are sanitized, and nothing else of it
is kept or logged.

## Logs and redaction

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
