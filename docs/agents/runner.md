# Workflow runner

## Intent

Run a workflow definition on a task, on the developer's machine, with the native clients
they already use (Claude Code and Codex). Every agent works in its own Git worktree, under
the permissions of its profile. A run ends on a local branch, and the operator decides what
leaves the machine.

This specification was written ahead of the code and is delivered in phases. A phase that
is not merged yet is not behavior of the app. The engine, the Git layer and the client
adapters of phases 2 to 4 live in `src/run/` and are covered by tests (with a fake client,
never a provider), the Runs screen of phase 5 starts and follows runs on the real backend,
and the dynamic nodes and spawn policies of phase 6 run on the same engine. All six phases
are delivered.

| Phase | Delivers | State |
| --- | --- | --- |
| 1 | This specification and [ADR-0009](../adr/0009-workflow-runner.md). | Delivered |
| 2 | Run storage and the engine, tested with a fake agent. | Delivered |
| 3 | Worktrees, commits, integration, drift, the source control step and remote reconciliation, on real Git. | Delivered |
| 4 | The Claude Code and Codex adapters, the report formats, redacted logs and the real backend. | Delivered |
| 5 | The Runs screen. Runs become usable end to end. | Delivered |
| 6 | Dynamic nodes and spawn policies: the fan-out, the decision, and the `per_plan_item`, `orchestrator` and `conditional` policies. | Delivered |

## Starting a run

The operator picks a task and a workflow and starts the run. The run is refused with an
error code, and nothing is created, unless all of these hold. Git is asked first, before
the run's transaction opens, so the order of the codes below is not the order of the
checks:

- The workflow has no validation errors (`flow::validate`).
- Every agent node refers to an enabled profile whose provider is a native client. An
  `anthropic` or `openai` API provider is refused with `provider_not_runnable`.
- Every provider the workflow uses is enabled app-wide (in App Settings, stored in the app
  database, [ADR-0017](../adr/0017-app-wide-providers.md)) and its client was found on the
  PATH by a provider test. A project's own database no longer holds this.
- Every agent's model name is plain text (letters, digits and `. _ - :`, at most 64
  characters, not starting with `-`), or the run is refused with `node_not_runnable`, because it is passed to the
  client on its command line.
- The client of every agent can enforce what the profile and the tool policy ask for, or the
  run is refused with `permission_not_enforceable`. The table is in
  [Permissions](#permissions).
- `git` is on the PATH (`git_missing`), and the project folder is the top level of a Git
  repository with at least one commit (`not_a_git_repo`). A project in a sub folder of a
  repository is refused, and so is a repository Git itself calls unsafe (`safe.directory`),
  which SAIO never overrides.
- A workflow with a `SourceControl` node needs `gh` on the PATH (`gh_missing`), and an
  Integration node before that node (`flow_invalid`), because the run branch is made there.
- The id of every Agent, TestPipeline and Integration node is a plain name (lowercase
  letters, digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..`), and so is
  the folder name derived from it, `<node>-<n>` for the highest instance number the node
  can have. Each is at most 64 characters, so a node id of 63 or 64 characters is refused
  with `node_not_runnable` (62 is the longest for one instance). It becomes part of a branch
  and a folder.
- Every dynamic step is wired so it can run, or the run is refused with `node_not_runnable`.
  The rules are under [Dynamic nodes](#dynamic-nodes), and they only look at the workflow's
  graph and profiles, so the Runs screen applies the same ones before it offers the workflow.
- No other run of this project is active. This slice runs one workflow at a time per
  project. Concurrency happens inside the run.

The run records the base commit (`HEAD` at start), the run branch name
(`saio/<task>-<run>`) and a **snapshot** of the workflow definition and of every agent
profile it uses. Editing agents or workflows later never changes a run in progress or its
history. Uncommitted changes in the project folder do not block the run, because agents
work from the base commit, but the run records a `warning` event (`uncommitted_changes`).

Starting a run moves the task to In progress. A run that fails, or waits on a blocked
node, moves it to Blocked, and retrying moves it back to In progress. A successful run
leaves the status for the operator.

## Run lifecycle

`queued`, `running`, `awaiting_approval`, `interrupted`, `succeeded`, `failed`, `cancelled`.

- `awaiting_approval` means no node can progress until the operator decides. Nodes already
  running keep running.
- A run that is stuck on a blocked node, waits on an approval or an agent question, or has
  a session to resume is `awaiting_approval` once its running jobs finish. The operator can
  act on what is waiting or cancel the run.
- `failed` is final. The operator starts a new run. A run fails when the budget stops it,
  or when nothing can run and nothing waits, which is a bug and is reported as `stalled`.
- `cancelled` is operator-initiated and final. Running agents are stopped with their
  process tree.
- `interrupted` is set when the app closed or crashed while the run was active. The operator
  resumes or cancels it. See [Recovery](#recovery).

Each node has its own status: `pending`, `ready`, `running`, `awaiting_approval`,
`awaiting_answer`, `awaiting_resume`, `succeeded`, `failed`, `skipped`, `blocked`.

## Nodes

| Kind | Behavior |
| --- | --- |
| Agent | Runs the profile's client in a worktree and validates its report. |
| HumanApproval | Waits for the operator, with the optional expiry in hours. |
| TestPipeline | Runs each configured command in the worktree of the upstream work and records a `TestReport`. A command that matches the tool policy's denied commands is not run and blocks the node, see [Denied commands](#denied-commands). |
| Join | Succeeds when all dependencies have. |
| Integration | Builds the run branch from the base commit and merges the worker branches into it. |
| SourceControl | Pushes the run branch and opens a pull request with `gh`, each after its own approval. |
| DynamicFanout | Reads the plan of the planner before it, validates it and records its items on the node, in order. It starts no agent and ends at once, like Join. |
| OrchestratorDecision | Reads the decision of the orchestrator before it, checks it against its options and records the choice (and a count). It starts no agent and ends at once. |

A node with the `Fixed` policy runs exactly `min_instances` instances (at least one).
`max_instances` is the ceiling the dynamic policies use, and what the flow validation counts
against the concurrency limit. The other policies, `Orchestrator`, `PerPlanItem` and
`Conditional`, are for Agent nodes only, and a node of another kind with one is refused at start.

### Dynamic nodes

The run's node set is fixed. Nothing is added to a run while it runs: a fan-out or a decision
records its result on its own state, and the Agent nodes after it start more or fewer
instances (`<node>-<n>`, as ever), or none. So the table of steps, the choice of a step and
the names of the logs (`<node>-<instance>-<round>`) hold as they are. Instances count against
`max_agent_runs`, the budget and `max_concurrency`, and a node's `concurrency_cap` still limits
how many of them run at once, so a node with more instances than its cap runs them in waves.

- **Nearest upstream.** Every rule below reads "the nearest upstream node" of some kind: the
  node of that kind that is the fewest dependency steps away (through `depends_on`, directly or
  not), and in flow order among nodes equally near. The node itself is never one.
- **`DynamicFanout`.** The step reads the first report to arrive of the agent nearest upstream
  whose profile has `output_schema` exactly `PlanReport.v1` (a planner that ran several
  instances is read at the first report to arrive). The report is validated again here. It has
  no profile of its own, so it is not asked for an approval in `manual` mode, only when its
  `approval_required` is set. Failures block the step at once, whatever its failure action,
  with no automatic retry: `invalid_report` (no report, or one that is not a valid plan),
  `empty_plan` (a plan with no item: a plan that says nothing to do is a planner that failed,
  not a result) and `too_many_items` (more than 16 items, which are never cut down). On success
  the step records the items on its state. Each item's title is cut to 200 characters on one
  line, its description to 8,192 characters and its paths to 16 paths of 300 characters.
- **`PerPlanItem`.** The node runs one instance for each item of the fan-out nearest upstream,
  and instance `n` is told item `n` and no other: its prompt has a delimited plan item section
  (the item's place and the number of items, its title, description and paths). The reports of
  the planner behind the fan-out, which hold every item, and of any other `per_plan_item` node
  before it, which are not tied to this instance's item, are left out of the prompt. Other
  steps' reports are still in it. `min_instances` is not a requirement for this policy: a
  plan with fewer items runs fewer instances. A plan with more items than `max_instances`
  blocks the node with `too_many_items` before any agent starts, because `max_instances` is
  what the flow validation counted against the concurrency limit, and the node is not cut down
  or run over it. A fan-out with no items (skipped by the operator when its failure action is
  `await_decision`) blocks the node with `no_plan_items`.
- **`OrchestratorDecision`.** The step reads the first report to arrive of the agent nearest
  upstream whose profile has `output_schema` exactly `DecisionReport.v1` (any role: the usual
  one is `orchestrator`) and compares its `choice` with the step's `config.options`, exactly.
  No report, or one that is not valid, is `invalid_report`. A choice that is not an option is
  `invalid_decision`. Both block the step at once. On success the step records the choice and
  the count (a count of 0 in the report is no count), and the run goes on. The agent that
  answers is told its options in a delimited section of its prompt, and gives one `choice`: so
  two decisions that read the same agent must have the same options.
- **`Orchestrator` policy.** The node runs as many instances as the count of the decision
  nearest upstream, kept between `min_instances` and `max_instances`. Without a decision or
  without a count it runs `min_instances`.
- **`Conditional` policy.** The node runs `min_instances` instances when the choice of the
  decision nearest upstream is the node's own id. Otherwise it is `skipped` with the reason
  `not_chosen`, which satisfies the nodes after it like any skipped node. A decision may also
  offer the option `none`, which no node is called, to choose nothing on purpose: then every
  conditional node is `not_chosen` and the screen says so on each. A decision the operator
  skipped chose nothing, so the conditional nodes after it are left out.
- **A step that was not taken.** A fan-out or a decision whose source (the planner or the
  orchestrator it reads) was skipped is itself skipped, with the reason `source_skipped`, and
  so are the `per_plan_item`, `orchestrator` and `conditional` nodes that read one that was,
  all through the rule that a skipped node satisfies the nodes after it. So a planner that is a
  conditional node, and was not chosen, ends its branch cleanly instead of blocking the fan-out
  on a report that never came. This is settled before a node asks for an approval, so a node
  that is left out never asks, and it does not use up an agent run. A fan-out that the
  operator skipped by hand leaves no reason, and the per-item node after it blocks with
  `no_plan_items`.
- **Retrying a plan or a decision.** The operator's Retry on a blocked fan-out (`invalid_report`,
  `empty_plan`, `too_many_items`), a blocked decision (`invalid_report`, `invalid_decision`) or
  a per-item node blocked for `too_many_items` or `no_plan_items` also starts over the step that
  made what could not be used (the planner or orchestrator, and for the per-item node the
  fan-out as well), when it finished or was skipped, so a new plan or decision is made. It is
  one transaction. The planner asks for its approval again if it needs one, and its retries,
  the budget and the limits apply as to any start. Any other block resets only the node.
- **Refused at start (`node_not_runnable`).** The Runs screen applies the same rules before it
  offers a workflow, and says which step breaks which rule and what to change. A spawn policy
  other than `fixed` on a node that is not an Agent (`policy_not_agent`). A fan-out with no
  agent upstream whose profile has the output schema exactly `PlanReport.v1`
  (`fanout_source`: a profile with another schema, such as `ManagerAnalysis.v1`, does not
  count). A `per_plan_item` node with no fan-out upstream (`per_item_fanout`). An
  `orchestrator` or `conditional` node with no decision upstream (`orchestrated_decision`,
  `conditional_decision`), or a `conditional` node whose id is not among the options of its
  decision, which could never run (`conditional_option`). A decision with no agent upstream
  whose profile has exactly `DecisionReport.v1` (`decision_source`); with options that are
  empty, more than 32, longer than 64 characters, padded with spaces, holding a control
  character or repeated (`decision_options`); that no `orchestrator` or `conditional` node reads,
  which makes it meaningless (`decision_unread`); with a conditional reader and an option that
  is neither a conditional reader's id nor `none`, which could leave every one of them out by
  accident (`decision_option_unread`); or that reads the same agent as another decision with
  other options (`decision_shared`). A fan-out that nothing reads is allowed, because it only
  records items. What can never work for a reason only the run shows (a planner that is not
  chosen) is not refused: it is skipped as above. The workflow validation (`flow::validate`)
  is not changed: these are checks of `prepare`.
- **With the rest of the engine.** Approvals work as for any node: in `manual` mode every
  Agent node asks once before its instances start, whatever their number, and
  `approval_required` applies to any node. An automatic retry runs the whole node again and
  works out its instances again. A rework resets the nodes after its target, which clears their
  items, decisions and skip reasons, and they are worked out again from what comes upstream (a
  reviewer's findings still reach them, a decision that is on the rework path is made again).
  An interruption keeps the items and decisions of the nodes that finished. Incomplete
  dynamic nodes follow [the recovery rules](#recovery). Integration merges the branches
  of a node's instances in instance order, and a node
  that was left out has none. A failed attempt's cost counts as everywhere else.
- **Untrusted text.** Plan items, choices and reports are text an agent wrote. They are
  bounded as above (a decision's `reason` at 512 characters, its `count` at 32), redacted with
  the report that held them, and shown on the Runs screen as plain text. In a prompt a plan
  item sits between a BEGIN and an END line that carry a code made for that prompt (128 random
  bits from the operating system's randomness through the standard library, never reused),
  which the agent that wrote the item could not know. The item's text is cleaned first: any run
  of three or more hyphens, or of characters that look like one, shrinks to two (so no line of
  it can read as a marker, which has five), line breaks are made `\n`, control characters
  spaces, and the code itself, if it somehow appears, is removed. What is guaranteed is that the
  text cannot close its section or open another one. What is not guaranteed is what a model
  does with the words inside it: they are data, and it is told so, not a barrier. None of it
  becomes a path, a branch name, an argument or a command.

### Scheduling

- A node is ready when every dependency has succeeded or been skipped.
- At most `max_concurrency` agent instances run at once, never more than the project cap
  (`flow::PROJECT_CONCURRENCY_CAP`), and a node's own `concurrency_cap` limits its
  instances. Test commands do not count as agents.
- A node with several instances ends when its last instance does. If any failed, the node
  failed and a retry runs it whole.
- A node's timeout is the lower of its `timeout_seconds` and the profile's
  `max_runtime_seconds`. A timeout stops the process tree and counts as a failure. The
  backend enforces it, and the engine watches too: a job still running 5 seconds after its
  timeout is told to stop and counted as a `timeout`, and a job that was told to stop and
  does not end within 5 seconds is given up on. A job being stopped still counts against the
  concurrency limit, because its process still exists.
- **Failure.** `on_failure` applies: `Retry` runs again up to `max_retries` and then blocks,
  `Block` stops the node and the run waits for the operator, and `AwaitDecision` also
  lets the operator skip the node. The operator can always retry a blocked node, which
  starts it fresh, or cancel the run. An agent stopped at its turn or tool call limit is
  never retried automatically, and its limit can be [extended](#agent-execution) instead.
  A `TestPipeline` whose tests fail is deterministic. It is never
  retried automatically and always blocks the node. One whose commands could not run (a
  timeout, a crash) is a runtime failure and follows the node's failure action.
  A native client turn with a recovery profile can wait for the operator after a client failure.
  See [Recovery](#recovery).
- **Rework.** When a `ReviewReport` says `changes_requested`, the run follows the rework
  edge from that node. It resets the target and every node downstream of it to `pending`
  and counts one loop. At the edge's `max_loops` the review blocks the run instead. With
  no rework edge, a request for changes blocks the node as `changes_requested`. When a
  node has several rework edges, the first with loops left is used. Every loop starts its
  nodes fresh, retries included. What the reviewer asked for is kept on the run (`rework_notes`,
  the findings as lines of `path: message`, the loop number, the reviewing node and the node the
  run went back to; at most 8 notes of 4 KiB, the oldest dropped), and a reset does not clear
  it. Every node from the rework target on reads the notes in a delimited section of its
  prompt, newest first and at most 32 KiB, on the rounds that follow. A run stored before the
  field existed loads with none.
- **Deterministic failures.** A failure the same start would only repeat is not retried, and
  blocks the node at once, whatever its failure action: `invalid_report`,
  `permission_not_enforceable`, `client_missing`, `client_unsafe`, `client_mismatch`,
  `command_unsupported` and `command_denied`. The codes of the dynamic steps (`empty_plan`,
  `too_many_items`, `invalid_decision` and `no_plan_items`, and `invalid_report` on a fan-out
  or a decision) block their step at once in the same way.
- **What a failed attempt spent.** A failure carries the cost and tokens the client reported or
  was seen to use, and the run's totals (and so its budget) get them on every path: a retry, a
  block, a stop, a late result of a run that has since ended. A watchdog timeout, made up by the
  engine, knows nothing and adds nothing, and neither does a result that came after the engine
  gave up on its job.
- **Approval mode.** In `manual` mode the operator approves before every Agent and TestPipeline node starts. In
  `recommended` and `automatic` mode only configured gates ask: `HumanApproval` nodes and
  nodes with `approval_required`. In every mode, automatic included, pushing and opening a
  pull request each need their own approval (`push` and `open_pull_request`).

## Approvals

An approval records the action, its scope (the run and the node, and the branch for a push
or a pull request), the operator's decision and the time. The event trail records that it
was requested with the action as its detail (`start_node`, `gate`, `budget`, `push` or
`open_pull_request`). It covers that one action. A retry, a rework loop or a resume that repeats the
action asks again. An approval that passes its expiry is treated as rejected. An approval that is withdrawn
(the run ended or was interrupted) is recorded in the event trail. A rejection
blocks the node. The operator can then retry it, which asks again, or cancel the run.

## Questions

An agent whose profile has `can_ask` (off by default) may end a turn with a question for
the operator. Each agent instance can ask independently, including fan-out and per-item
instances.

- **The envelope.** The response sets exactly one of `question` or `report`. The runner
  accepts one bounded JSON object with optional surrounding prose or a Markdown fence.
  This also covers the Windows Claude Code `.cmd` path, where SAIO gives the schema in
  the prompt. Ambiguous responses and unknown fields are invalid. The report follows
  its usual schema. Questions are redacted, bounded to 1000 characters and shown as
  plain text with the instance number.
- **Waiting.** A question ends that instance's turn. Writer changes are committed and
  the worktree is kept. The node shows `awaiting_answer` while any instance has a pending
  question. Siblings continue normally. When the run has no work in flight it waits for
  the operator, and waiting uses no runtime.
- **Answering.** Answer with 1 to 4000 characters or choose **Let the agent decide**.
  Declining asks the agent to choose and report its assumptions. The runner saves the
  redacted answer and an event before starting that instance again. Question events
  identify the instance by number and carry no question or answer text.
- **Continuing.** Only the addressed instance continues, without repeating its start
  approval. The runner revalidates and reuses its worktree, including ignored files.
  A missing worktree is rebuilt from the worker branch. The real adapters continue
  in a fresh prompt that includes the instance's earlier questions and answers.
  Continuations count toward run totals and share the originating start's remaining
  time, turns, tool calls and applicable USD allowance.
- **Reopening and retrying.** Reopen and resume an interrupted run to see its pending
  questions. Accepted answers stay in the history through automatic and manual retries
  and are included in fresh prompts. A fresh start after an interruption counts as a new
  start. Rework clears the history. An instance may ask up to
  three questions per start, with at most 33 answered questions in its history.
- **Provider sessions.** Answering a question uses a fresh prompt built from the saved
  history. [Recovery](#recovery) covers resuming an interrupted client turn.

## Budget

The project budget applies to the whole run. Every cost, token and run event is checked
against it:

- The cost limit is the lower of the project's `max_cost_per_task` and the flow's own
  `budget_usd`. Runtime counts only the time something is running, so waiting for the
  operator is free.
- At `warning_threshold_percent` of any limit the run applies `on_threshold`: `warn` records
  an event, `pause_for_approval` holds new nodes until the operator allows more, and `stop`
  ends the run as `failed`.
- At a hard limit (cost, `max_total_tokens`, `max_runtime_minutes`) running agents are
  stopped and the run is `failed`. `max_agent_runs` is checked when an agent would start,
  so agents already running finish. The run fails once nothing is running and an agent
  still waits for a run to spend.
- A run with nothing left to start is never failed for what it spent. A budget hold raised
  for nodes that then did not need to start is withdrawn when the run succeeds.
- A client that reports cost and tokens is trusted for them. One that does not is counted
  by runs and runtime only, and the screen says so.

## Reports

Agents return machine-readable reports, validated before they drive workflow state. The
types and their schemas are in `src/run/report.rs`.

| Report | From | Carries |
| --- | --- | --- |
| `PlanReport.v1` | Planner | `summary` and ordered `items`, each with `title`, `description` and the `paths` it touches. |
| `WorkerReport.v1` | Worker | `summary`, `changed_paths` and `notes`. |
| `ReviewReport.v1` | Reviewer | A `verdict` (`approved` or `changes_requested`) and `findings`, each with a `path` (empty for the change as a whole) and a `message`. |
| `DecisionReport.v1` | Orchestrator | A `choice` (one of the options of the decision step after it), a `count` (a whole number from 0 to 32, the instances to run, where 0 is no count) and a `reason` of at most 512 characters. |
| `TestReport.v1` | TestPipeline | `passed`, one result per command (`command`, `exit_code`, `passed` and a bounded `output` excerpt) and `not_run`, the commands after the first failure. SAIO writes it, no client does. |

A report has a `version` field that holds the report's own name, and no unknown fields.
Every field is required, because the structured output modes of both clients demand it, so
"nothing" is an empty string or list. A report that does not parse, has the wrong
version, has a field the type does not, or is longer than 64 KiB fails the node with
`invalid_report`. A code fence around the JSON is accepted. The schema given to the client
is built next to the type, so there is one definition, and a test checks that they agree.

The profile's `output_schema` names the report the agent returns:

- `PlanReport.v1`, `WorkerReport.v1`, `ReviewReport.v1` and `DecisionReport.v1` are validated,
  and the schema is handed to the client (Claude Code `--json-schema`, Codex `--output-schema`).
- Any other name, including an empty one, is **free-form**. Nothing is refused at start,
  because profiles with names such as `ManagerAnalysis.v1` already exist. The client is
  asked for a short summary and its final message is kept as text. No verdict can be read
  from it, so a rework edge from such a node never fires.
- A reviewer (role `reviewer` or `review_synthesizer`) must name `ReviewReport.v1`. Its
  verdict gates the run, so a workflow with one that does not is refused at start with
  `node_not_runnable` (and the backend fails such a node with `invalid_report` before the
  client starts, should one get through).

A `ReviewReport` sets the node's verdict. Each validated report is stored on the node's
state (`reports`: one per instance that finished, or the test report), as compact JSON,
redacted, and the prompt of every later step carries the reports of the steps it comes
after. A node that starts again starts without them.

## Agent execution

The runtime, not the client, owns the limits. A profile's permissions and the project tool
policy are translated into the client's own controls, and anything the client cannot
express is refused at start with `permission_not_enforceable`, instead of being dropped.

- **Prompt.** Task title, description and acceptance criteria, the profile's instructions,
  the plan item of a `per_plan_item` instance, the options of an agent that a decision step
  reads, the commands of the [custom tools](#custom-tools) the profile is assigned (name,
  command and a description cut to 300 characters, as the operator's text), the reports of the
  steps before it, what reviewers asked for at earlier reworks and the report to return. The plan item is between BEGIN and END lines with a code made for that
  prompt, and text in the item cannot close it (see [Dynamic nodes](#dynamic-nodes)). An agent that may ask is
  also told how to ask (see [Questions](#questions)). It is sent on standard input,
  never as an argument, so no task text reaches a shell command line. It is at most 256 KiB.
- **Working directory.** The agent's worktree. Read-only roles get a worktree too and their
  changes are discarded.
- **Claude Code.** Headless print mode with streamed JSON output (`-p --output-format
  stream-json --verbose`), the exact tools of the profile (`--tools`), `acceptEdits` for a
  profile that may write and `dontAsk` for the rest, `--permission-prompts none` so nothing
  waits for an answer that no one can give (an agent that may [ask](#questions) does so in its
  report), and the remaining run budget as
  `--max-budget-usd`. The rules (allow and deny) and the permission mode go in a settings file
  SAIO writes, so no rule text is on the command line. No settings source is read besides it:
  `--setting-sources=` with an empty value excludes the user's settings (allow rules, extra
  folders, hooks) and the repository's, and `--strict-mcp-config` and
  `--disable-slash-commands` drop MCP servers, skills and commands (all checked with the
  installed client, which reports the effect in its start-up event). `CLAUDE.md` files are
  still read, as instructions.
  - **Checked at start-up.** The mode is not on the command line, only in SAIO's file, so the
    `permissionMode` in the client's first event shows that the file was read and valid
    (print mode ignores a settings file that fails validation). That event must also list no
    tool outside the plan (the structured output tool aside) and no MCP server, or the client
    is stopped with `client_mismatch`, and one that never sends it fails the same way. A rule
    that is wrong while the file is valid is dropped by the client without a word, which this
    cannot see: SAIO writes only rules it built from checked text.
- **Codex.** `exec --json` with `--sandbox read-only` or `workspace-write`,
  `approval_policy=never`, the network and web search from the network mode, and neither the
  user's configuration (so its MCP servers) nor the repository's rules loaded
  (`--ignore-user-config`, `--ignore-rules`). The sign-in is still found through
  `CODEX_HOME`. Sixteen features that could act outside the profile are turned off with
  `--disable` (`apps`, `browser_use`, `browser_use_external`, `browser_use_full_cdp_access`,
  `computer_use`, `in_app_browser`, `in_app_local_automation`, `plugins`, `plugin_sharing`,
  `remote_plugin`, `hooks`, `multi_agent`, `image_generation`, `skill_mcp_dependency_install`,
  `tool_suggest`, `daemon_auto_start`), checked on 0.172 with `codex features list`. A client
  that does not know one of them fails to start. Codex gives no start-up report to check
  against, so none of this is verified at run time. It cannot be told to have no shell:
  `shell_tool` is turned off without `shell_execute`, but `unified_exec` stays on when asked
  to go, so commands can run inside the sandbox whatever the profile says, which the sandbox
  and not the profile bounds. A project's own Codex configuration applies only if Codex
  trusts the project, which SAIO never asks it to.
- **Limits.** `timeout_seconds` is enforced by the backend, and a stop or a timeout ends the
  client and everything it started. `max_turns` and `max_tool_calls` are counted from the
  event stream, and a client that goes over is stopped with `limit_exceeded`. Claude Code
  writes one `assistant` line per content block, all with the id of their message, so a
  turn is a distinct message id and a tool call a distinct tool use id. A Codex item completes
  once, and a turn is a completed `agent_message` item and a call a completed command, file
  change, tool or search item, each counted once by its id.
- **Extending a limit.** A limit stop keeps the instance's work (a writer's is committed to
  its worker branch, any other stays in its worktree) and blocks the node at once, whatever
  its failure action. On the blocked node the operator can **Extend limit** by 1 to 10,000
  (50 unless changed). Only the stopped instances start again, on that work, each with that
  many more turns and tool calls: what it used beyond its limit is not held against it, and
  the extension is not counted against `max_agent_runs`. It is a fresh client, given the
  task again and told to continue from the changes in its worktree. The rest of its time and
  USD allowance carries over. If another instance of the node failed for a different reason,
  the node takes that failure and only a retry is offered. A run blocked by an earlier
  version of SAIO kept no work and offers only a retry.
- **Cost.** A client that reports its cost and tokens is trusted for them. Claude Code gives
  `total_cost_usd` and `usage` (input, output and cache creation tokens are counted, cache
  reads are not). Codex gives tokens only (input and output). A failure carries them too:
  the same figures when the client got as far as its result (a report that did not fit, a
  non-zero exit), and otherwise, for Claude Code, the tokens its messages used so far and no
  cost, because the cost only comes with the result. A client stopped by a timeout, a
  stop or a limit before then has spent more than SAIO can see, and `--max-budget-usd` is
  what caps it.
- **Failure codes.** `timeout`, `cancelled`, `limit_exceeded`, `client_failed` (a non-zero
  exit, an error result, a failed turn, or no result), `budget_exceeded` (the client's own
  cost cap), `invalid_report`, `client_missing` (not on the PATH), `client_unsafe` (an
  argument or the shim's path could not be passed safely), `client_mismatch` (its start-up
  event did not show what SAIO asked for), `log_failed` (the log folder is a link or cannot
  be made), `worktree_failed` and `permission_not_enforceable` (checked again when the agent
  starts).

### Permissions

What each client can enforce, and so what a run is refused for. Anything marked refused ends
in `permission_not_enforceable` at the start of a run.

| Asks for | Claude Code | Codex |
| --- | --- | --- |
| Read (`filesystem.read`) | `Read`, `Grep` and `Glob`. Off: none of them. | Cannot be withheld. Off: refused. |
| Write (`filesystem.write`) | `Edit` and `Write`, with `acceptEdits`. | `workspace-write` sandbox, without `/tmp` and `$TMPDIR`. Off: `read-only`. |
| Delete (`filesystem.delete`) | No tool deletes a file, so off holds without a shell. | The patch tool deletes. Write without delete is refused. |
| Shell (`shell_execute`) | The `Bash` tool, only when the profile may also read, write and delete, the network is open and the policy denies no path (a shell is not confined by the file or network rules). Else refused. No `Bash` without it, except the exact commands of assigned tools (see the Tools row). | Cannot be taken away: `shell_tool` is turned off without it, but `unified_exec` stays on (checked on 0.172), so commands run inside the sandbox whatever the profile says. The sandbox, not the profile, bounds them. |
| Denied commands | Deny rules `Bash(<command>)` and `Bash(<command> *)`, and `git push`. An entry with a parenthesis is refused. They are text rules, and a shell can get around them. | No rules. Refused when the profile has the shell. |
| Tools (`permissions.tools`) | `Bash` joins the tool list and the start-up check, with one exact allow rule `Bash(<command>)` per assigned and enabled tool and no `*` form, and the deny rules for denied commands and `git push` stay. `dontAsk` refuses everything else. A profile that already has the shell is unchanged. A profile that can write is refused (`tool_runs_written_code`), and so is a tool that runs `git push`, or `git` at all when the profile may not read Git, or `git commit` when it may not commit (`tool_git_forbidden`). | Cannot allow a list of commands. A tool counts as `shell_execute`, so the shell is left on and the shell refusals apply (any denied path, and denied commands). No restriction beyond the sandbox is enforced. |
| Denied paths | `Read(<path>)` and `Edit(<path>)` deny rules, for the tools the profile has. `/x` is written `//x`. An entry with `(`, `)`, `\` or `:` is refused. With the shell, refused. | No rules, and reads reach the whole disk. Refused when any is set. |
| Allowed paths | Only the whole worktree (`**`, `**/*`, `./**` or none). Anything else is refused. | The same. |
| Network | Web tools only when the profile and the policy are both `unrestricted`. `allowlist` and `restricted` cannot be enforced and are refused. Either `disabled`: off. | `web_search` and the sandbox's network access follow the same rule. A `read-only` sandbox never has network commands. |
| Secrets | `selected` and `runtime_injected` are refused. SAIO has no secret store. | The same. |
| Git push | Refused. The source control step pushes, after an approval. | The same. |
| Git read (`git.read`) | Without the shell there is no way to run Git, so there is nothing to hold. With it, off adds the text rules `Bash(git)` and `Bash(git *)`, which a shell can get around. | Refused when off: its commands run whatever `shell_execute` says, and the sandbox has no rule about Git. |
| Git commit (`git.commit`) | As for read: with the shell, off adds `Bash(git commit)` and `Bash(git commit *)`. On changes nothing, because the runner commits a writer's work itself. | Nothing to enforce: the sandbox keeps a read-only profile from committing, and a commit in the agent's own worktree stays on its own branch. |
| Questions (`can_ask`) | A continuation receives the saved answers in its prompt. | A continuation receives the saved answers in its prompt. See [Questions](#questions). |
| MCP servers | None: `--strict-mcp-config` with no config, checked in the client's start-up event. | The user's configuration is not loaded. A project's own applies only if Codex trusts the project, which SAIO never asks. Not verified at run time. |
| Other features | Skills, slash commands, hooks and plugins of the repository and the user are not loaded. | Sixteen features that act outside the profile are turned off (see Codex above). |

A profile with no tool at all (Claude Code without read, write, shell, web or a custom tool) is refused. The
default tool policy denies paths and commands, so a Codex agent is refused until the operator
empties both lists, and a Claude Code agent with the shell is refused until the policy
denies no path and the network is open. That is deliberate: the alternative is a control that
does not hold. Model fallbacks are not used.

A commit in the agent's own worktree cannot leave it: the worktree is on its own branch, and
before SAIO commits, discards or merges there it checks that the Git folder, the `.git` file
and the branch are the ones it made, or the node fails with `worktree_failed`. The agent can
still commit as often as it likes on that branch. What it cannot be held from, with an
unconfined Claude Code shell, is running Git on the project itself, which is why that shell
needs every permission.

### Custom tools

A tool is one exact shell command the operator wrote (name, description, command, enabled),
kept in the tool policy and assigned to agent profiles by id. The store accepts a command of 1
to 200 characters made only of ASCII letters and digits, spaces and `_ . / : = , + @ % -`
(so no shell syntax, glob, quote, control or invisible character), with runs of spaces made
one, that does not match the policy's denied commands (`tool_command_denied`, also when a
denied entry is added that hits a tool), and refuses to remove a tool an agent lists
(`tool_in_use`) or to save an agent with a tool the project does not have (`tool_unknown`). A
disabled tool is not granted and is not in the prompt.

When a run is started, every assigned, enabled tool is checked against the policy the run will
carry, with the profile: a match with a denied command is refused with `tool_denied`, a writer
on Claude Code without the shell with `tool_runs_written_code` (it could write code and run it
through `cargo test`, around the denied paths and the network rule), a Git command the profile
may not run with `tool_git_forbidden`, and a stored command that is no longer plain (a
document edited by hand) with `tool_command_invalid`. These four are shown as they are, and
every other refusal as `permission_not_enforceable`. The backend runs the same checks again
when the agent is launched, and there any refusal ends the node as
`permission_not_enforceable`, because that is the one code a node failure carries for this.
See [ADR-0010](../adr/0010-custom-tools.md).

What a tool does not limit: Claude Code's `Bash` is not confined by its file or network rules,
so a tool command may read and write what the command itself does, and reach the network if it
wants, even for a read-only agent; Codex gets a full shell inside its sandbox. The operator is
trusting the commands they add.

### Environment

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

### Starting the client

The client is found only on the PATH (absolute entries outside the project, never the
project folder or the current directory) and started as a direct executable, with the
agent's worktree as its working directory. A start that fails because the program is busy
for a moment (an update writing it, a scanner holding it) is tried again for up to two
seconds, and any other failure to start is `client_failed`.

On Windows an npm-installed client is a `.cmd` shim, and starting a `.cmd` goes through
`cmd.exe`, whose quoting cannot be trusted with arbitrary text. So a real `.exe` anywhere on
the PATH is preferred, and only if there is none is the shim used. Then every argument must
be plain (letters, digits and `. _ : / = , + @ -`), and the shim's own path too (letters,
digits, spaces and `. _ - :  /`), or nothing is started and the node fails with
`client_unsafe`. The arguments are always fixed flags, a
checked model name, a number and the names of files SAIO writes under `.saio/runs/<run>/`,
which the client is given as a path relative to its worktree (`../../../runs/<run>/<file>`),
so no project path, task text or schema text is ever an argument of a shim. The schema Claude
Code takes inline (`--json-schema`) is therefore left out for a shim: the prompt still carries
it, and the report is validated all the same. The shim is not resolved to the script behind
it, because that cannot be verified.

### Logs

Output (standard output and standard error together) is written line by line to
`.saio/runs/<run>/<node>-<instance>-<round>.jsonl` as it streams, next to the settings and
schema files of that start. Each line is redacted first. A JSON object line over 16 KiB keeps
its structure: each string in it is redacted again once decoded (so an escaped secret cannot
hide) and cut to 4 KiB with `…` at its end, and to 1 KiB and then 256 bytes if the encoded line
is still over 16 KiB. Keys are not cut, and the key order and the escaping may differ from what
the client wrote. A line that is not a JSON object, was cut, or still does not fit is cut at
16 KiB and wrapped as `{"saio":"text",...}`, so the log stays JSON lines. A line over 1 MiB is
cut before it is read and is not read as an event, a log stops
at 32 MiB with a `{"saio":"log_full"}` line while the stream is still read to its end, and
invalid UTF-8 is replaced. After the client has ended, its output is read until the pipe closes, or until nothing has
come for a second (a process it left behind, or one that started at that moment on Windows,
can hold the pipe open), and for 10 seconds at most. The run folder is made without following a link, a file is made
only if it is new (an older one of the same name is replaced, a link never followed), and an
event's detail stays a code, never output.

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
  and what it started (`timeout`, `cancelled`).
- Each command's result keeps the last 4 KiB of its output (standard error included),
  redacted, and its text redacted and cut at 200 characters, in the `TestReport.v1` stored on
  the node (at most 64 KiB, outputs dropped if it would be more).
- The commands run the repository's own test suite, so they run its code with the
  operator's rights and without a sandbox. See [Security](../security.md#agent-clients-and-test-commands).

## Git

- Each agent instance gets a worktree in `.saio/worktrees/<run>/<node>-<n>` on its own
  branch, `saio/<run>/<node>-<n>`, created from the base commit, or from the run branch for
  later stages (an Integration node comes before them). A retry, a rework loop or a resume
  makes the worktree again and resets that branch to its start point, so an earlier
  attempt's commits are no longer on it. The job carries the worktree as its working
  directory. A job told to stop before its thread started makes no worktree.
- Before it commits, discards or merges in a worktree, the runner checks that the worktree
  is still the one it made: the same Git folder, the same `.git` file and the same branch.
  Otherwise the node fails with `worktree_failed` and nothing is committed. An agent that
  rewrites its `.git` file, or checks out another branch, cannot move the project's
  branch that way. Git is also told which Git folder to use, whatever the file says.
- A **writer** is a profile that may write files (`filesystem.write` or `delete`), unless
  its role is read-only (planner, explorer, reviewer) and the node does not confirm the
  override. After a writer finishes, the runner commits its changes with the profile's name
  as author and `<profile-id>@saio.invalid` as email, without hooks or signing, and nothing
  is committed when nothing changed. The agent itself never needs commit rights. A profile
  with `git.commit` set does not change this. The changes of every other role are
  discarded when it finishes.
- **Integration** creates the run branch `saio/<task>-<run>` from the base commit, in its
  own worktree, and merges the branches of the writers upstream of it, in flow order and
  instance order, with `--no-ff`. The merge is Git's three-way text merge, with the
  repository's own merge drivers replaced by `git merge-file`, so a clean merge is clean
  whatever the repository's attributes say. A merge conflict fails the node with
  `merge_conflict` and aborts the merge. Nothing is resolved automatically. The project's
  own branch and files are never touched, because nothing is merged there. A second
  Integration node rebuilds the same branch: the first one's worktree is removed, and only
  a worktree of ours can be, never the project's own.
- A **TestPipeline** runs in a detached worktree of its own: the run branch when an
  Integration node comes before it, otherwise the base commit, and in both cases with the
  branches of the writers upstream of it merged in. It never commits.
- **Drift.** If the project's `HEAD` is not the base commit when integration or push is
  reached, the run records a `drift` event (`integration` or `push`) and shows it. It does
  not rebase, and the work still starts from the base commit.
- **SourceControl** needs an Integration node before it, because that is what makes the
  run branch, and a workflow without one is refused at start with `flow_invalid`. It
  first looks at the remote, before any approval: `git ls-remote` for exactly
  `refs/heads/<run branch>` (it counts only at the same commit as the local branch) and,
  if it is there, `gh pr list --head <branch>` for an open pull request. These are
  read-only, and they contact the remote the repository names as `origin`, see
  [Security](../security.md#git-and-gh). What exists is skipped and recorded as
  `reconciled`. What is missing is asked for: a **push** approval, then the push, then an
  **open_pull_request** approval, then `gh pr create`. Each approval covers its own action
  and both are asked in every approval mode. The approval records the branch, and the
  `approval_requested` event records the action. A push is never forced, and only the
  remote `origin` is used. The push and the pull request look again just before they act,
  so a repeat after an interruption does neither twice. If the run is cancelled while a
  push or a pull request is under way and it still reaches the remote, the event is
  recorded (`branch_pushed` or `pull_request_opened`, with the detail `after_stop`) and
  the run stays cancelled.
- When a run ends or is interrupted, cleanup keeps worktrees required by pending questions
  and recoverable sessions. The engine retries for a few seconds when a stopped process
  still holds a file and stops retrying as soon as the run is live again. A link is
  removed as a link and never followed, and a run folder or worktrees folder that is a
  link is left alone. All branches stay.

`git` is a runtime requirement and `gh` is required only for SourceControl. Both are found
on the PATH, never in the project folder or the current directory, and are started as
direct executables with an environment allowlist and a PATH rebuilt without the project,
with the settings a repository could use to run code overridden.
[Security](../security.md#git-and-gh) lists the processes, exactly what is read and
overridden, and what remains exposed. All of this work runs on worker threads, never
inside the engine's transaction. `prepare` is the exception: it asks Git before it opens
its transaction, on the caller's thread, for up to a minute per question. The app never
calls it on the UI thread: [`Runner::start`](#starting-from-the-app) does it on a worker.

Failures carry codes on the node and in the event trail: `worktree_failed`, `commit_failed`,
`merge_conflict`, `git_failed`, `remote_failed`, `push_failed` and `pr_failed`. Starting a
run can also be refused with `git_missing`, `git_failed`, `git_timeout` (Git did not answer
in time) and `git_setup_unsafe` (SAIO's empty hooks folder has something in it or is a
link, or the repository defines more settings than can be checked). The events this adds
are `warning`, `drift`, `reconciled`, `branch_pushed` and `pull_request_opened`, whose
details are codes.

## Recovery

- **Setup.** In App Settings → Providers, prepare and opt in to a dedicated recovery
  profile. Sign in through the selected native client using the profile path shown.
  The profile is local to the user and shared by their SAIO projects. A project that holds the
  profile folder, or sits inside it, gets no recovery profile; that is checked when a run
  starts, not in App Settings. The runner uses
  native persistence only for client, version, OS and architecture combinations verified
  against [the recovery probe](../development.md#verify-session-recovery-by-hand).
  The allowlist starts empty pending those measurements.
- **Client failure.** A recoverable native turn pauses its agent instance. In Runs,
  **Resume agent** starts the client with the recorded session ID, the same worktree,
  the run's snapshotted controls and the remaining instance limits. Finished siblings
  keep their results, and running siblings can finish. Another interruption waits for
  another manual resume. A missing or unverifiable session or worktree produces an
  unavailable state. **Restart step** is the explicit fresh attempt once the step is idle.
- **Closing and reopening.** Closing the window with an active run asks for confirmation
  before stopping the clients. The runner waits up to 3 seconds for their results and up
  to 5 seconds for worktree cleanup. On opening the project, any run left active becomes
  `interrupted`. **Resume** can continue saved sessions with trusted checkpoints and
  recorded usage. A native turn cut short before saving sufficient recovery state is
  unavailable. The original worktree can keep uncommitted and ignored files and must
  pass the Git checks before reuse. Completed work and branches are retained.
- **Other recovery.** Open approvals are withdrawn and raised again when needed. Legacy
  executions and clients in ephemeral mode use existing fresh-start recovery. Pending
  questions keep their saved answer history and worktree checkpoints. External effects
  are reconciled before repeating a push or pull request. Only one run can be active
  per project. Project open sweeps abandoned resources while protecting saved recovery
  state and worktrees associated with a run that resumes meanwhile.

## Denied commands

A `TestPipeline` command is checked against the tool policy's denied commands before it
runs. The command is split at `;`, `&`, `|` and line breaks. In each part, leading
`NAME=value` words and wrappers such as `env` are skipped, the program is reduced to its
plain name, and quotes and extra spaces are ignored. The plain name is the file name in lower
case, without trailing dots and spaces (Windows ignores them) and without `.exe`, `.cmd`,
`.bat` or `.com` (it runs those without being asked), on every platform, so the policy fails
closed wherever it is read. The entries are read the same way, so `SUDO *`, `sudo.exe *` and
`Sudo.Cmd *` are one entry, and `npm.cmd publish` is denied by `npm publish`. A part is denied
when it equals an entry, continues it after a space, or starts with an entry that ends in `*`.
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

## Consistency

Every change to a run (its state, events and approvals) is one transaction, and agents start
only after it commits. An update that fails in an unexpected way is rolled back and the run
is marked `interrupted`, so a run is never left half applied. The operator can resume it.

## Storage

New record kinds in the existing database, so no schema migration:

- `run`: the task, base commit, branch, the workflow and profile snapshots, the status, the
  state of each node (attempts, loops, instances, reports, and for the dynamic steps the plan
  items, the decision and the reason it was left out) and the totals. A run stored before the
  dynamic steps loads with none of them.
- `run_event`: append-only transitions, decisions, approvals, external effects and warnings,
  each with its actor (operator, agent or system). It is the audit trail.
- `approval`: as above.

Raw logs and worktrees live in `.saio/runs/` and `.saio/worktrees/`, both under the
existing links rule. A link at either is refused.

## Default workflow

A new project that does not copy agents starts with the agents Planner (`planner`, read-only,
`PlanReport.v1`), Builder (`worker`, may write but not delete, `WorkerReport.v1`, up to 4
instances) and Reviewer (`reviewer`, read-only, `ReviewReport.v1`), and two workflows made in
`src/defaults.rs`: "Plan, build, review", which runs on the engine, and
"Guided: plan, approve, build, review", for [guided conversations](#guided-conversations).
"Plan, build, review" is:

`plan` (Planner) -> `approve_plan` (human approval) -> `fanout` -> `build` (Builder,
`per_plan_item`, 1 to 4 instances) -> `integrate` -> `review` (Reviewer), with a rework edge
`review` -> `build` of at most 2 loops. It has no test or source control step, because test
commands belong to the project and a pull request needs `gh`: the run ends on its local
branch. A plan of more than 4 items blocks the fan-out with `too_many_items`, and Retry plans
again. A test checks that the defaults pass the workflow validation, the dynamic wiring rules
and what Claude Code can enforce under the default tool policy. Claude Code must still be
enabled under Providers in App Settings (switching it on runs its test) and the test must have
found the client before a run can start. That setting is app-wide, so a new project needs
nothing more.

The guided workflow is a single chain of Agent and human approval nodes (`plan` (Planner),
`approve_plan`, `build` (Builder), `review` (Reviewer)) with no fan-out, no rework edge and an
Agent as its first node. It is meant for guided conversations. Each agent node carries a
`brief`, a short instruction the conversation sends as the stage text, and the approval node has
none. A `brief` is part of the node's configuration; the workflow editor keeps it when saving
but does not edit it.

## Screens

### Starting from the app

The app owns one `Runner` per open project, built on `RealBackend` for the project folder.
The backend is handed in when the app is made, so tests build the app on a fake and no test
starts a client. Dropping the runner (closing the app, or choosing Stop the run and quit)
shuts the engine down. Agents stop, the run becomes `interrupted`, and checkpointed worktrees
are kept for [recovery](#recovery). The runner sends its notices through a
small forwarding thread, so the app can install a wake-up (`Runner::on_notice`) that repaints the
window whenever one is sent. The result of Resume, Retry or Approve therefore shows at once, even
when no run is live and no frame was coming.

`Runner::start(task, workflow)` returns at once. A worker thread opens its own `Store`
connection, calls `prepare` with the real `Vcs` (which may wait on Git for up to a minute)
and, on success, sends `Command::Begin` and a `Notice::Changed`. A refusal arrives as a
`Notice::Failed` carrying its code. While a start prepares, `Runner::starting()` is true,
the screens show it and a second start is refused with `run_active`. A run that `prepare`
made is `queued` and already counts as active, so the project stays busy between the worker
and the engine. A start that panics reports `invalid_state` and clears its flag, and one that
finishes after the runner began to drop marks its run `interrupted` instead of beginning it. The
engine also checks inside its own transaction, when it resumes a run, that no other run is
active, because a start on another connection may have committed a queued run since the command
was sent.

### The Runs screen

Opened from the `⋯` menu (**Project options**, **Runs**) on the project's row in the sidebar,
from the rail, or from the command palette. The page header carries the Start run button, the
history is a resizable list on the left, and the selected run fills the rest.

- **Start a run.** The Start run button opens a dialog. Pick a task (any that is not done) and a workflow, and start. Only
  workflows that can start are listed: no validation errors, and every dynamic step wired so
  it can run. The count of the others is shown, with the reason for the first five (the
  step, the rule and what to change), and a refused click gives the same reason. When a start cannot happen the form says why (no
  runner, a run already active or starting, nothing to pick). The lists are read again every
  time the tab is entered, because tasks, workflows, agents and providers change under the
  other tabs, and the choice is checked again at the click: a task or workflow that is gone,
  a done task or a workflow that no longer validates is refused with its own message and
  nothing is started. A refusal from `prepare` or the engine is a toast and stays on the
  screen until dismissed.
- **History.** The project's runs, newest first: task title, status, workflow, cost and start
  time. A project without runs shows an empty state. Only the newest 50 runs are read, with
  "Show older runs" to read 50 more, and the list draws only the rows in view. A run older
  than the window can still be shown by its id. A run record that cannot be read is left out
  and counted in one standing notice, never a toast per frame; a read that fails outright is
  said once and tried again every few seconds. The project's active run is found with an SQL
  filter on the status, so listing does not depend on how many runs there are.
- **A run.** Its header, two lines (the status, the task and the workflow with Cancel and Resume
  on the right, then one line with the start and end, the run branch and the base commit; the
  cause of a failure is a notice under them, then one notice for each blocked or failed step
  with its cause, "Step tests: The tests failed.", at most three and a line for the rest: a run
  that waits on a blocked step has no cause of its own), the pending approvals and the questions
  agents asked (the question as plain text and a box for the answer, sent as `Command::Answer`),
  then three views
  that scroll on their own: Overview (the totals, the steps and the dynamic steps), Agent (the
  conversation of a step), Log and Events (the event trail, newest event first). Choosing a
  step opens its Agent view.
  - *Actions.* Cancel (it asks first) while the run is active or interrupted, and Resume on
    an interrupted run (disabled while another run is active). Resume agent continues an
    individual interrupted session. Restart step starts a fresh attempt when a session
    cannot be recovered and the step is idle. On a blocked step of a run
    that is running or waiting: Retry, Extend limit (with its number) only where agents were
    stopped at their limit, and Skip only where the step's failure action is
    `await_decision`, as the engine accepts. Retry on a blocked fan-out, decision or per-item
    node also starts over the planner or orchestrator behind it (see
    [Dynamic nodes](#dynamic-nodes)). Approve and Reject for a pending approval of a
    run that is running or waiting. The engine checks every command again, so a stale click
    comes back as an error, never as a wrong state.
  - *Approvals.* What is asked (start a step, an approval gate, continue past the budget,
    push, open a pull request), the step, the branch and the expiry, and what is being
    approved, before Approve and Reject. A gate or a step that waits shows what the steps it
    depends on produced, looking through a step that produced nothing to the steps behind it
    (as a step's prompt does): their plan items (title, description and paths, up to 16), or
    their reports (up to 8 for a step, one for each instance): a plan report read the same way
    (its summary and items), any other as pretty-printed JSON folded under "Raw report" (its
    first 120 lines). What is left out is counted ("Items not shown", "Reports not shown",
    "The report is cut here"). A step that waits on others which produced nothing says so, and a
    step with nothing before it says nothing. A pull request shows
    the task title, and a push, a pull request and the budget show the cost so far against
    the cost limit. A step that waits also names its kind and agent. All of it is text an agent
    wrote, so it is plain labels cleaned like the log, never Markdown, a link or a command; a
    description is cut at 2000 characters with a note, and the text scrolls inside the card
    (at most 320 points high) so the buttons stay in view.
  - *Totals.* Cost, tokens, agent runs and runtime against the run's limits (the cost limit is
    the lower of the project's and the flow's). The cost of a single step is not stored, so
    only the run's total is shown. A note says when an agent uses a client that does not
    report its cost, which is then limited by runs and runtime only.
  - *Steps.* A table with the step, its kind, status, retries used (and allowed, when the
    failure action is retry), finished and total instances, the failure code and the actions.
    Choosing a step shows its log. Without a choice the log is that of the step that is
    running, else one that needs attention.
  - *Dynamic steps.* Below the steps, for each step that has one: the items a fan-out
    recorded (the first 8, with how many more there are), the choice and count of a decision,
    and the reason a step was left out (`not_chosen` or `source_skipped`). They are text an agent wrote, so they
    are shown as plain text, cut short, with the same cleaning as the log. The instances of a
    step are the finished and total count in its row, and each has its own log.
  - *Agent.* The same file read as a chat (`src/run/transcript.rs`), the way the clients draw
    it: what the agent said as text, its thinking folded under "Thinking", and one row for each
    tool call with a state (running, done or failed, as a word and a color), its name, what it
    works on, and its input and output behind a fold. It follows the end while the step runs,
    and a fold that was opened stays open when the screen refreshes. It reads Claude Code's
    `stream-json` events and Codex's `exec --json` items (a Codex item that starts and then
    completes is one row). A line that is not an event is shown as text. A cut line that starts
    like an event (`{"type":"`) shows as one note instead of half-written JSON, and a tool it
    answers is marked done, or failed when the part that is left says so (its output is lost);
    any other cut line stays text. The output of an MCP tool call shows as its text. Events
    this version does not know are left out. Text is cleaned after the JSON is decoded and cut (8000 characters for what is said, 4000 for an input or an output),
    and is never interpreted. A failed `result` event (Claude Code) or `turn.failed` (Codex)
    shows the message of the client, such as an exhausted balance, in a notice under "Failed".
    The chat only shows what the log kept: a log that reached its size
    limit says so, and the chat shows the last 512 KiB and 1000 lines. Text arrives one message
    at a time, not word by word.
  - *Log.* The end of the redacted `.saio/runs/<run>/<step>-<instance>-<round>.jsonl`: at
    most 512 KiB and 1000 lines of it, each cut at 2000 characters and shown as plain text.
    Terminal escape sequences (CSI and OSC) are dropped, control characters and the line and
    paragraph separators become spaces, and invisible format characters (zero-width, the
    bidirectional controls, the byte order mark) are dropped so they cannot hide or reorder text. A line still being written is left out, invalid UTF-8 is
    replaced, and a link is never followed (the run folder, its parents and the file are
    checked, and the names must be plain). With several instances or starts, a chooser picks
    one, the latest by default. When the step has failed or is blocked, its cause comes first
    as a notice, translated, so a step that left no log (the client was not found, or could not
    enforce a permission) is not just "empty". A test step keeps no log: SAIO runs its commands
    itself, so the tab shows the `TestReport.v1` of the step instead, each command with its exit
    code, passed or failed, and the end of its output (redacted by the runner, shown as plain
    text, folded and open for a failed command), then how many commands did not run. The Agent
    tab shows the same notice and results above the chat.
  - *Event trail.* Time, actor, event, step and detail. Kinds, actors, approval actions and
    codes are translated, and a code this version does not know is shown as it is.
- **Freshness.** The screen reads the store when the runner announces a change, when the tab
  is entered, and about once a second while a run is live, never every frame. The shell takes
  the runner's notices in eframe's `logic` hook, which also runs while the window is minimized
  or hidden: it refreshes the screens, toasts a failure translated as `error.<code>`, and keeps
  frames coming (every 500 ms while a run is live, every 100 ms while a start prepares). A
  pending "Cancel this run?" and a chosen log belong to the run on screen and are cleared when
  another run takes its place, and a start that was refused no longer waits to open a run.
- **Keyboard and meaning.** Rows, buttons and the step names take focus and act on Enter or
  Space. Every state is a word as well as a color.

The task editor has a Run button. It starts a run of the chosen workflow (a chooser when
several can start) on that task and opens the Runs screen. It is disabled, with the reason
next to it, when no workflow can start, a run is active or starting, the task is done, or
there is no runner. The task board refreshes when a run changes, because the engine moves
the task to In progress or Blocked.

**Closing the window.** With a run active, or a start preparing, the close request is held
back (also a second one while the question is open, and one that arrives while the window is
minimized, because the guard lives in `logic`) and a dialog asks: Stay, or Stop the run and quit.
Escape stays. If the store cannot say whether a run is active, the guard asks anyway. Stopping
shuts the runner down on its own thread while the dialog shows "Stopping the run", so the
window never freezes on Git, and the window closes when that is done. The run is `interrupted`,
ready to resume the next time the project opens. If the run ends while the question is open,
the window closes. With no run active it closes at once.

Every string exists in the three catalogs (the `runs` area), and a test checks the source
for every failure code the run module can emit, so a new code cannot ship without a label.

## Guided conversations

A conversation (thread) can follow a workflow instead of a run on the engine
([ADR-0018](../adr/0018-chat-first-guided-workflows.md)). Only a workflow whose nodes are all
Agent or HumanApproval nodes in one linear chain qualifies: the first node is an Agent, not a
gate, and there is no rework edge. Anything else is refused with `flow_not_guided`, and a
conversation with an active guide (Running, Waiting or Paused) refuses another with
`guide_active`. `guide_state` refuses an action the guide's state does not allow.

- The guide is stored on the conversation as `Thread.guide`: the flow, a snapshot of its stages
  (node id, title, gate flag and prompt), the current index, a status (Running, Waiting, Paused,
  Done or Cancelled), the turn that runs the current stage and its transcript card. The
  `ThreadSupervisor` runs it (`src/run/thread.rs`; the rules are in `src/run/guide.rs`). It does
  not use the runner's engine, so there is no run, task, report schema, per-stage worktree or
  per-stage branch. The conversation's own location (Worktree or Local), profile, permission
  mode and budget apply to every stage.
- The stage text is the node's `brief`, or the node profile's role and instructions when the
  brief is empty, under a "Stage i/n: Title" header, sanitized, redacted and capped at 4,000
  characters. It follows the operator's optional first message and is not stored. It is text
  only: the node's profile grants no permission. A gate's text is never sent.
- Stages and gates are shown inline as stage cards ("Stage i/n", title, status). After a clean
  turn the next stage is sent. A gate waits for the operator's Approve, and the operator can keep
  chatting while it waits. An Approve that fails to send leaves the guide waiting.
- Stop, an interrupt, a budget limit or a failure pauses a running guide, and so does reopening
  the project (a Running guide becomes Paused). The operator chooses Continue or Cancel. A guide
  waiting at a gate keeps waiting. Cancel is refused with `guide_state` while a turn is active,
  and returns the conversation to a normal chat.
- If queued messages exist after a clean stage, the guide advances to the next stage and pauses,
  so the queued messages run first. After the last stage the guide is Done, whatever is queued.
- A conversation with a Done or Cancelled guide can start a new one. Starting may carry no text,
  and then the stage text is the whole message.

## Run results in chat

When a conversation hosts a multi-agent run (a run card), the next chat turn gets a bounded,
redacted block of results, so the chat agent can discuss them (`src/run/run_context.rs`, built
by `build_run_context` in `src/run/thread.rs`). It covers finished runs that ended since the
conversation's last turn began, or all finished runs when the native session is newly opened,
newest first. For each of at most 3 runs it holds the flow and status, the failure cause, the plan
summary and up to 10 items, the worker summaries and up to 20 changed paths, the review verdict
and up to 10 findings, and any other report as one short line. A run holds at most 3,000
characters and the whole body at most 6,000, not counting the preface; a run that no longer
fits is left out with a note. Each run still going adds one status line. The block is wrapped
as untrusted data with a code made for that turn
([security model](../security.md#guided-conversations-and-run-results)), goes before the
operator's message and is never stored. The run engine, its reports and its storage do not
change.

## Errors

Machine-readable codes, translated as `error.<code>`: `provider_not_runnable`,
`permission_not_enforceable`, `tool_denied`, `tool_runs_written_code`, `tool_git_forbidden`, `tool_command_invalid`, `node_not_runnable`, `not_a_git_repo`, `git_missing`,
`gh_missing`, `run_active`, `provider_disabled`, `provider_not_checked`, `agent_disabled`, `invalid_state`,
`merge_conflict`, `approval_decided` and `approval_expired`. Guided conversations add
`flow_not_guided`, `guide_active` and `guide_state`.

Node failures and blocks carry codes too, such as `timeout`, `cancelled`, `invalid_report`,
`client_failed`, `client_missing`, `client_unsafe`, `limit_exceeded`, `log_failed`,
`command_unsupported`, `command_missing`, `tests_failed`,
`command_denied`, `approval_rejected`, `rework_exhausted`, `changes_requested`, and for the
dynamic steps `empty_plan`, `too_many_items`, `invalid_decision`, `no_plan_items`,
`not_chosen` and `source_skipped` (the reasons a step was left out). They are
stored on the node and in the event trail, never as prose, and the Runs screen translates
each one as `runs.code.<code>`, showing a code it does not know as it is.

## Acceptance criteria

- A run uses only the snapshot taken at start, however agents and workflows change.
- A second run starts only after the first has ended. Another project is unaffected.
- A workflow with an API provider, an unenforceable permission or a dynamic step that is not
  wired so it can run is refused at start and creates nothing.
- Read-only profiles cannot change the repository, and a worker without a shell, or on
  Codex, never writes outside its worktree. Claude Code's shell is not confined, which is
  why a profile gets it only with every permission.
- The prompt never appears in a process argument list.
- A malformed or wrongly versioned report fails its node and never advances the run.
- Retries and rework loops stop at their configured bounds, and a failed test blocks the
  run without a retry.
- An approval covers one action. A repeated action, or an expired approval, asks again.
- Hitting a budget limit stops the agents and fails the run, with the cause recorded.
- After a restart, an interrupted run resumes without repeating finished nodes, a push or a
  pull request.
- A merge conflict fails integration and leaves the project's branch and files untouched.
- A plan item cannot close its section in a prompt or open another, whatever it holds.
- A fan-out gives each instance of a `per_plan_item` node its own item and no other, and
  never more instances than the node's maximum. A decision outside its options, or a plan
  that is missing, empty, invalid or too long, blocks the step with its code and starts
  nothing. A node the decision did not choose is skipped with its reason, and a rework or a
  resume works the items and decisions out again without adding a node to the run.
- No test needs a provider account or a paid call. A fake agent covers the engine.

## Not in this slice

Docker or other container isolation, API providers, several runs at once in a project,
rebase or automatic conflict resolution, merging a pull request, external task sources, and
provider sign-in or quota checks.
