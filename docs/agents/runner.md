# Workflow runner

## Intent

Run a workflow definition on a task, on the developer's machine, with the native clients
they already use (Claude Code, Codex and Antigravity). Every agent works in its own Git worktree, under
the permissions of its profile. A run ends on a local branch, and the operator decides what
leaves the machine.

The engine runs on its own thread inside the app, with its own database connection
([architecture](../architecture.md#workflow-definitions-and-the-engine)). It is tested with a
fake agent and a fake `Vcs`, and the client adapters with a fake client, never a provider.
Agents are isolated by a Git worktree per instance and by the client's own sandbox and
permission controls, which the runner configures from the profile and the tool policy
([sandbox](../security.md#sandbox)).

The related specifications are [Agent execution](agent-execution.md) (clients, permissions,
tools, logs and test commands), [Dynamic nodes](dynamic-nodes.md),
[Conversations](conversations.md) (run results in chat) and [following a
run](desktop-app.md#following-a-run).

## Starting a run

The operator picks a task and a workflow and starts the run. The run is refused with an
error code, and nothing is created, unless all of these hold. Git is asked first, before
the run's transaction opens, so the order of the codes below is not the order of the
checks:

- The workflow has no validation errors (`flow::validate`).
- A workflow with a Task Picker step has a task (`task_required`). This is checked for every
  start, triggered and queued ones included, before anything is created or queued. Project
  triggers start runs without a task, so enabling a trigger on such a workflow is refused with
  `task_required`, and an enabled trigger whose workflow gains the step starts nothing and reports
  nothing.
- A start from the picker finds its task still open and not in the run queue
  (`task_not_open`), checked in the transaction that marks the task in progress.
- Every agent node refers to an enabled profile whose provider is a native client. Any other
  provider identifier is refused with `provider_not_runnable`.
- Every provider the workflow uses is enabled app-wide (in App Settings, stored in the app
  database, see [Providers](../architecture.md#providers)) and its client was found on the
  PATH by a provider test.
- Every agent's model name is plain text (letters, digits and `. _ - : / @`, at most 128
  characters, not starting with `-`, `/` or `@`), or the run is refused with `node_not_runnable`, because it is passed to the
  client on its command line.
- The client of every agent can enforce what the profile and the tool policy ask for, or the run
  is refused with `permission_not_enforceable`. The table is in
  [Permissions](agent-execution.md#permissions).
- `git` is on the PATH (`git_missing`), and the project folder is the top level of a Git
  repository with at least one commit (`not_a_git_repo`). A project in a sub folder of a
  repository is refused, and so is a repository Git itself calls unsafe (`safe.directory`),
  which SAIO never overrides.
- A `SourceControl` node that opens a pull request, waits for CI or merges needs `gh` on the
  PATH (`gh_missing`), and one that pushes or does any of those needs a valid remote name in the
  tool policy (`remote_invalid`). The node also needs work to publish, see
  [Start refusals](dynamic-nodes.md#start-refusals).
- A node id is any text. Where it names a folder, a branch or a log, a plain name (lowercase
  letters, digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..` or `.lock`
  ending, at most 64 characters) is used as it is. Any other id, and a `<node>-<n>` worktree
  name over 64 characters, is replaced by a slug of the id followed by a hash of it.
- Every dynamic step is wired so it can run, or the run is refused with `node_not_runnable`. The
  rules are under [Start refusals](dynamic-nodes.md#start-refusals), and they only look at the
  workflow's graph and profiles, so the start dialog applies the same ones before it offers the
  workflow.
- The project has room for another run: fewer are active than its `max_concurrent_runs` budget,
  and than the workflow's own `max_concurrency` for this project when it sets one. A start that
  finds no room is queued when its request allows it, else refused with `run_active`. Resume
  applies the same rule.

The run records the base commit (`HEAD` at start), the project's branch at start
(`base_branch`, empty when `HEAD` is detached or the name is not a safe branch name), the run branch name
(`saio/<task>-<run>`) and a **snapshot** of the workflow definition and of every agent
profile it uses. Editing agents or workflows afterwards never changes a run in progress or
its history, so a run is reproducible from its own record. Uncommitted changes in the project folder do not block the run, because agents
work from the base commit, but the run records a `warning` event (`uncommitted_changes`).

Starting a run moves the task to In progress. A run that fails, or waits on a blocked
node, moves it to Blocked, and retrying moves it back to In progress. A successful run
leaves the status for the operator.

## Run lifecycle

`queued`, `running`, `awaiting_approval`, `interrupted`, `succeeded`, `failed`, `cancelled`.

- `awaiting_approval` means no node can progress until the operator decides. Nodes already
  running keep running.
- A run that is stuck on a blocked node, or waits on an approval or an agent question, is
  `awaiting_approval` once its running jobs finish. The operator can act on what is waiting
  or cancel the run.
- `failed` is final. The operator starts a new run. A run fails when the budget stops it,
  when the approval it waits on cannot be read (`approval_unreadable`, so the gate never
  opens), or when nothing can run and nothing waits, which is a bug and is reported as
  `stalled`.
- `cancelled` is operator-initiated and final. Running agents are stopped with their
  process tree.
- `interrupted` is set when the app closed or crashed while the run was active. The operator
  resumes or cancels it. See [Recovery](#recovery).

Each node has its own status: `pending`, `ready`, `running`, `awaiting_approval`,
`awaiting_answer`, `succeeded`, `failed`, `skipped`, `blocked`.

## Nodes

| Kind | Behavior |
| --- | --- |
| Agent | Runs the profile's client in a worktree and validates its report. |
| TaskPicker | Succeeds at once without a job: the run already carries its task. A workflow has at most one, nothing leads into it (no dependency, condition branch, loop or way back), and its `interval_seconds` is from 10 to 86400 (60 unless set). |
| HumanApproval | Waits for the operator, with the optional expiry in hours (`expiry_hours`). |
| TestPipeline | Runs each configured command in the worktree of the upstream work and records a `TestReport`. A command that matches the tool policy's denied commands is not run and blocks the node, see [Denied commands](agent-execution.md#denied-commands). |
| Join | Succeeds when all dependencies have. The editor does not offer it, and saved workflows that have it run: any step with several incoming connections waits for all of them, unless it [starts on the first](#starting-on-the-first). |
| Integration | Builds the run branch from the base commit (or resumes the existing run branch on rework rounds) and merges the worker branches into it. |
| SourceControl | Joins the writers' work into the run branch and, as its action says, pushes it, opens a pull request with `gh`, waits for GitHub CI checks, merges the pull request and fast-forwards the local base branch. Each mutating step asks for its own approval unless the step skips approvals. With instructions, an agent writes the commit message and the pull request. |
| DynamicFanout | Split plan: reads the plan of the planner before it, validates it and records its items on the node, in order. It starts no agent and ends at once, like Join. |
| Condition | Condition (IF): evaluates a rule (`ReviewApproved`, `ChecksPassed`, `DecisionChoice`, `Expression`) or runs an inline read-only router agent (`AgentDecision`), activates the matching branch (or bounded ancestor rework loop), and skips unchosen branches. |
| Loop | Repeats the steps from `target_node` on once per item of a list of at most `max_iterations` (`1..=500`) items, one item at a time, then exposes `results`, `items` and `count`. See [Loops](dynamic-nodes.md#loops). |
| File | Reads, writes, or lists JSON, CSV/TSV, TXT, and MD files inside the project/workspace subject to `denied_paths` and `FileOutputPolicy`. |
| Transform | Runs pure structured data operations (`ParseJson`, `ParseCsv`, `FormatJson`, `FormatCsv`, `Filter`, `MapFields`, `Template`, `Aggregate`). |
| Command | Runs an argv command inside the workspace against `ToolPolicy::denied_commands` and taint-checked arguments. A file name from a File list that starts with `-` is refused as one (`untrusted_input`). |
| HttpRequest | Sends an HTTP request through `ureq` to an authorized `ProjectDestination` with no redirects, a 2 MiB response bound, and redacted headers/body. |
| GitHub | Runs GitHub CLI (`gh`) operations for issues, comments, branches, pull requests, CI checks, and merges. |
| DiscordWebhook | Formats a redacted message (up to 2000 characters) and posts it to a project-scoped `https://discord.com/api/webhooks/` URL resolved from `SecretStore`. |
| OrchestratorDecision | Reads the decision of the orchestrator before it, checks it against its options and records the choice (and a count). It starts no agent and ends at once. |

A node with the `Fixed` policy runs exactly `min_instances` instances (at least one).
`max_instances` is the ceiling the dynamic policies use, and what the flow validation counts
against the concurrency limit. The other policies, `Orchestrator`, `PerPlanItem` and
`Conditional`, are for Agent nodes only, and a node of another kind with one is refused at
start. The fan-out and decision steps and these policies are specified in [Dynamic
nodes](dynamic-nodes.md#dynamic-nodes).

### Starting on the first

A node with `start_when: first` and two or more dependencies is ready as soon as one of them
succeeds. The default, `all`, waits for every one.

- A skipped dependency never wins, nor does a `Condition` that took another branch. When none
  can win, the node waits for all of them and is left out or runs as with `all`.
- Of dependencies that have succeeded, the first in flow order wins. The winner is recorded on
  the node (`winner`) before anything of the node starts. A retry keeps it.
- The losers are the unfinished steps before the node, blocked ones included, from which
  nothing can be reached except through it, with the body of a losing loop. Each is stopped:
  its agents are cancelled, its approvals withdrawn, its pending file changes rejected, and it
  is `skipped` with `other_first`. A step that also feeds another path goes on. A cancelled
  agent's cost is still charged.
- The node and the steps after it see the winning connection only: they get no reports and no
  branches from the others, finished ones included.
- A loop that repeats the node is not one of its competitors: the node races the others once
  per item.
- A rework that resets the node and none of its other dependencies keeps the winner: the node
  waits for it if it runs again, and does not change sides. A rework that resets another
  dependency races the node again.
- What a loser already did outside the run stays done. A push, pull request or merge that
  still reaches the remote is recorded with the detail `after_stop`, as is an action that ends
  successfully after it was stopped. An action that failed, or never reported back, keeps an
  `uncertain` record. Files a `File` step or a finished agent wrote in the project stay.
- When a join on a losing path has started, the next join starts the run branch again from the
  base commit, if no other join has started, the branch was never pushed and the node is not
  repeated by a loop. Otherwise the losing work stays on the run branch and the run warns with
  `loser_on_run_branch`. A join that is cancelled while it runs may still finish its merge.

### Scheduling

- A node is ready when every dependency has succeeded or been skipped, unless it
  [starts on the first](#starting-on-the-first).
- At most the flow's `max_concurrency` agent instances run at once, never more than the
  project budget's "Max concurrent agents" (`Budget::max_concurrency`, default 8, 1 to 64), and
  at least one. A node's own `concurrency_cap` limits its instances. A flow sets no upper bound
  of its own on concurrency or rework loops, only a minimum of 1. Test commands do not count as
  agents.
- A node with several instances ends when its last instance does. If any failed, the node
  failed and a retry runs it whole.
- A node uses the shortest configured timeout from its `timeout_seconds` and the profile's
  `max_runtime_seconds` when it has a profile. An agent continuation subtracts the instance's
  runtime already used. With both values unset, the job runs without an execution deadline.
  The project runtime budget, when set, still applies. A timeout stops the process tree and counts as a
  failure. If a job is still running 5 seconds after its timeout, the engine tells it to stop
  and records a `timeout`. Cancel stops jobs with or without an execution deadline. The engine
  gives up on a job that takes more than 5 seconds to stop. During that grace period the job
  still counts against concurrency.
- The runner counts turns and tool calls from the event stream and enforces each configured
  profile limit. Leaving either limit unset allows unlimited usage of that kind within the
  run's budget.
- **Failure.**
  - `on_failure` applies: `Retry` runs again up to `max_retries` and then blocks, `Block` stops
    the node and the run waits for the operator, and `AwaitDecision` also lets the operator skip
    the node. The work of a skipped writer's instances that finished successfully is still
    joined, and what a failed or limit-stopped one left is not.
    Inside a loop, once the item ends, a success that follows a failed instance of the same item
    is not kept, and a branch that holds an earlier item's work keeps what a limit stop committed
    on it.
  - The operator can always retry a blocked node, which starts it fresh, or cancel the run.
  - An agent stopped at its turn or tool call limit is never retried automatically, and its
    limit can be [extended](agent-execution.md#limits-and-cost) instead.

  - A `TestPipeline` whose tests fail is deterministic. It is never retried automatically and
    always blocks the node. One whose commands could not run (a timeout, a crash) is a runtime
    failure and follows the node's failure action.

- **Rework.**
  - Rework loops are triggered either by a flow-level `rework_edges` entry on a `ReviewReport`
    `changes_requested` verdict, or by an ancestor-targeting branch on a `Condition` node.
  - Following a rework loop resets the target and every node downstream of it to `pending` and
    counts one loop. At `max_loops` the step blocks the run with `rework_exhausted`.
  - When a reviewer returns `changes_requested` with neither a flow-level rework edge nor a
    downstream `Condition` handling it, the review node blocks as `changes_requested`. When a
    node has several rework edges, the first with loops left is used. Every loop starts its
    nodes fresh, retries included.
  - A writer that the run goes back to, by either loop or by **Request changes**, builds on what
    it did in the round being corrected: it starts from its own branch, with the run branch
    merged in when there is one. When a join already put that work on the run branch, it starts
    from the run branch. Its prompt says the earlier work is in the folder. This holds for its
    retries and resumes of that round too. The steps after the target start as on their first
    round, because what they did answered the earlier result, and so does every step of a loop
    that starts over. A `DirectorySnapshot` run has no branches to go on from.
  - What the reviewer asked for is kept on the run (`rework_notes`, the findings as lines of
    `path: message`, the loop number, the reviewing node and the node the run went back to; at
    most 8 notes of 4 KiB, the oldest dropped, which bounds the prompt), and a reset does not
    clear it. Every node from
    the rework target on reads the notes in a delimited section of its prompt, newest first and
    at most 32 KiB, on the rounds that follow. A run without the field loads with none.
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
  nodes with `approval_required`. A source control step asks in every mode, automatic included,
  for each of `push`, `open_pull_request` and `merge_pull_request`, unless the step skips
  approvals (`skip_approval`).

## Approvals

An approval records the action, its scope (the run and the node, and the branch for a push, a
pull request or a merge), the operator's decision and the time. The event trail records that it was
requested with the action as its detail (`start_node`, `gate`, `budget`, `push`,
`open_pull_request`, `merge_pull_request` or `review_conflict`). It covers that one action. A retry, a rework loop or a resume that repeats
the action asks again. A human approval gate, a source control step's push, pull request and
merge approvals, and the approval of a step set to ask before it starts expire after the
step's `expiry_hours` when it is set. An approval that passes its expiry is treated as
rejected. An approval
that is withdrawn (the run ended or was interrupted) is recorded in the event trail.

A push approval is bound to the commit the run branch was at when it was asked for. If the
branch has moved by the time of the push, nothing is sent and the step asks again, once for
each move. The push sends that commit, so what is joined while it runs stays behind. A step
that skips approvals pushes the branch as it is.

A rejection blocks the node. The operator can then retry it, which asks again, or cancel the
run. A rejected or expired `review_conflict` goes back to the [open conflict](#merge-conflicts).

**Request changes** sends feedback to an upstream agent while keeping a human approval gate
unapproved. It is available on pending gates and gates blocked by `approval_rejected`, in run
cards inside conversations. The feedback contains 1 to 4000 characters after trimming.

With one eligible agent the target is selected automatically; with several, the operator chooses
the step that revises its result. Eligible targets are completed upstream agents with reports
that do not use per-plan-item spawning,
whose dependents contain no integration or source-control effect that has started.

The runner records the feedback and previous reports, invalidates the pending approval, and
restarts the selected agent and its dependent steps. Independent branches keep their progress.
The restarted agents keep the answers the operator gave to their questions, except per-plan-item
steps, whose items come from the new plan. Every later start of the revised agent gets the
requests and its latest successful result, with its own 64 KiB of the prompt and a notice if
the result is cut.

A revised writer builds on its earlier work, as after a rework loop.

The revised result waits for another approval before dependent work continues. A rejected
approval keeps its recorded decision when the operator requests changes. Costs accumulate across
revisions, and the run's permissions and budget apply to every start. Manual revisions do not use
the workflow's automatic retry or rework counters. `Run.plan_revisions` keeps the eight most recent
revision records; a run without that field has an empty history. Revising a plan does not edit
the workflow definition.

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
  A missing worktree is rebuilt from the worker branch. The agent continues in a fresh
  prompt that includes the instance's earlier questions and answers.
  Continuations count toward run totals and share the originating start's remaining
  time, turns, tool calls and applicable USD allowance.
- **Reopening and retrying.** Reopen and resume an interrupted run to see its pending
  questions. Retained answers stay in the history through automatic and manual retries
  and are included in fresh prompts. A fresh start after an interruption counts as a new
  start. Rework clears the history. An instance may ask up to its profile's "Maximum
  questions per step" (`limits.max_questions`, default 3) per start and can keep up to 33
  answered questions in its history. A question limit of `0` prevents the instance from asking.
  With the question limit unset, the instance can keep asking and retains the 33 most recent
  answers.

## Budget

The project budget applies to the whole run. Every cost, token and run event is checked
against it:

- The project's cost, agent run, token and runtime limits and a flow's `budget_usd` are unset by
  default, and an unset limit stops
  nothing and raises no warning.
- The cost limit is the lower of the project's `max_cost_per_task` and the flow's own
  `budget_usd`, or the one that is set. A limit that is set must be above zero
  (`budget_invalid`, or a flow validation error), because zero would block every agent. Runtime counts only the time something is running, so waiting for the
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
| `PublishReport.v1` | A source control step's writer | `commit_message`, `title` and `body` of the pull request. The message and title may not be blank. |
| `TestReport.v1` | TestPipeline | `passed`, one result per command (`command`, `exit_code`, `passed` and a bounded `output` excerpt) and `not_run`, the commands after the first failure. SAIO writes it, no client does. |

A report has a `version` field that holds the report's own name, and no unknown fields.
Every field is required, because the structured output modes of both clients demand it, so
"nothing" is an empty string or list. A report that does not parse, has the wrong
version, has a field the type does not, or is longer than 64 KiB fails the node with
`invalid_report`. A code fence around the JSON is accepted. The schema given to the client
is built next to the type, so there is one definition, and a test checks that they agree.

The profile's `output_schema` names the report the agent returns:

- `PlanReport.v1`, `WorkerReport.v1`, `ReviewReport.v1`, `DecisionReport.v1` and `PublishReport.v1` are validated,
  and the schema is handed to the client (Claude Code and Antigravity `--json-schema`, Codex `--output-schema`).
- Any other name, including an empty one and `TestReport.v1`, is **free-form**. Nothing is refused at start,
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

## Git

- Each agent instance gets a worktree in `.saio/worktrees/<run>/<node>-<n>` on its own
  branch, `saio/<run>/<node>-<n>`, created from the base commit, or from the run branch for
  later stages (a join comes before them) and for rework rounds of writer agents once a join
  has created the run branch. A writer sent back for a correction starts from its own branch,
  see **Rework** above. A **join** is an Integration node, or a SourceControl node that
  commits. Every agent, writer or reader, sees the work of the writers that succeeded before
  it: the branches no join before it has put on the run branch are merged into its worktree. A
  conflict there fails it with `merge_conflict`. A retry,
  a rework loop or a resume
  makes the worktree again and resets that branch to its start point, so an earlier
  attempt's commits are no longer on it, unless the start point is the branch itself. The job carries the worktree as its working
  directory. A job told to stop before its thread started makes no worktree.
- Before it commits, discards or merges in a worktree, the runner checks that the worktree
  is still the one it made: the same Git folder, the same `.git` file and the same branch.
  Otherwise the node fails with `worktree_failed` and nothing is committed. An agent that
  rewrites its `.git` file, or checks out another branch, cannot move the project's
  branch that way. Git is also told which Git folder to use, whatever the file says.
- A **writer** is a profile that may write or delete files (`filesystem.write` or
  `delete`), whatever its role. After a writer finishes, the runner commits its changes with
  the profile's name as author and `<profile-id>@saio.invalid` as email, with hooks and
  signing as the run's policy says (off by default), and nothing is committed when nothing
  changed. The agent itself never needs commit rights. A profile with `git.commit` set does
  not change this. The changes of every other profile are discarded when it finishes. A
  node's `write_override` field is accepted and ignored.
- A **join** creates the run branch `saio/<task>-<run>` from the base commit, or resumes it,
  in its own worktree, and merges the branches of the writers that succeeded upstream of it and
  are not on it yet, in flow order and instance order, with `--no-ff`. A run does one join at a
  time, and none while another has an open conflict. The merge is Git's own three-way text merge whatever merge drivers the
  repository names ([Security](../security/git.md#git-and-gh)), so a clean merge is clean
  whatever the repository's attributes say. A conflict leaves the merge open, see
  [Merge conflicts](#merge-conflicts). The project's own
  branch and files are never touched, because nothing is merged there. A later join continues
  the same branch: the earlier one's worktree is removed, and only a worktree of ours can be,
  never the project's own.
- A **TestPipeline** runs in a detached worktree of its own: the run branch when a join comes
  before it, otherwise the base commit, and in both cases with the writers' branches that are
  not on it merged in. It never commits.
- **Drift.** If the project's `HEAD` is not the base commit when integration or push is
  reached, the run records a `drift` event (`integration` or `push`) and shows it. It does
  not rebase, and the work still starts from the base commit.
- **SourceControl** joins first, unless its action is `wait_ci_and_merge` or `wait_ci`, then
  works on the remote. It needs no Integration node before it.
  - The **action** (`sc_action`) says what the step does:

    | Action | Does | Needs |
    | --- | --- | --- |
    | `commit` | Joins only. The remote is never contacted. | Git |
    | `push` | Joins and pushes. | A remote |
    | `publish_pr` | Joins, pushes and opens or updates the pull request. | A remote and `gh` |
    | `full` (default) | As `publish_pr`, then waits for CI when `wait_for_ci` and merges when `merge_pr`. | A remote and `gh` |
    | `wait_ci_and_merge` | Waits for CI when `wait_for_ci`, then merges the pull request an earlier step opened. | A remote and `gh` |
    | `wait_ci` | Waits for the CI checks of the pull request an earlier step opened. | A remote and `gh` |

    Waiting without merging ends the step once the checks pass. `wait_ci_and_merge` and
    `wait_ci` need an earlier source control step that opens the pull request.
  - **Instructions** (`prompt_template`, with `{{step.field}}` references) have the agent named by
    `profile_id` write the commit message and the pull request title and body. With no profile
    the step publishes with SAIO's own texts and the editor warns; a `profile_id` that does not
    exist blocks saving and starting. SAIO still runs every Git and `gh` command and asks for the same
    approvals. After the join the agent runs once, read-only, in its own worktree of the run
    branch, with no tools of the project and no questions. Its prompt holds the task, the
    instructions, and as delimited data the earlier reports and the changed files and patch of
    the run branch (at most 64 KiB). It counts as an agent run for the budget, the concurrency
    limits and Cancel, and a flow set to ask before every agent asks before it.
    - The answer is a `PublishReport.v1`. SAIO redacts it, keeps the message and title on one
      line of at most 200 characters, and cuts the body at 8 KiB. `SAIO run <id>` follows the body.
    - The message replaces SAIO's on the merge commit the step's own join made, keeping its
      tree and parents, while that commit is the tip of the run branch, no other branch has it
      no push of the run was started since or is waiting in another step, and no join has an open
      conflict. Otherwise the text
      serves the pull request only,
      and a `commit` or `push` step with nothing new to commit runs no agent. Commits are never
      squashed.
    - The text is kept on the node: a retry after a failed push uses it again. A rework, or a
      join that brings new work, writes it again.
  - The step's other settings, all off or default unless set: **skip approval** (`skip_approval`),
    so it acts without asking; **merge** (`merge_pr`), so a `full` step also merges its pull request,
    with the **merge method** (`merge_method`: `merge`, the default, `squash` or `rebase`);
    **wait for CI** (`wait_for_ci`), polling `gh pr checks` every `ci_poll_seconds` (default 30,
    max 3600) up to `ci_timeout_minutes` (max 1440; unset, the wait lasts until the checks finish or the
    run is cancelled, and a flow document without the key waits 30); when a newly opened pull request
    reports no checks yet, polling waits up to 60 seconds (capped by `ci_timeout_minutes`) for the
    first check to appear before failing with `ci_check_failed`; **update base branch**
    (`update_base_branch`), fast-forwarding the local `base_branch` from the remote after a
    merge when it is clean and not diverged; **force push** (`force_push`); and the expiry of
    its approvals (`expiry_hours`).
  - It first looks at the remote, before any approval: `git ls-remote` for exactly
    `refs/heads/<run branch>` (it counts only at the same commit as the local branch) and, if it
    is there, `gh pr list --head <branch>` for an open pull request. These are read-only, and
    they contact the tool policy's remote (default `origin`), see
    [Security](../security/git.md#git-and-gh).
  - What exists is skipped and recorded as `reconciled`. On a rework push, if an open pull
    request already exists for the branch, `open_pull_request` is skipped and recorded as
    `reconciled`. What is missing is asked for: a **push** approval, then the push, then an
    **open_pull_request** approval, then `gh pr create`, then (when configured) CI check polling
    via `gh pr checks`, then a **merge_pull_request** approval and a synchronous merge request
    through `gh api`, followed by optional fast-forward synchronization of the local `base_branch`.
    When CI checks fail, a downstream `Condition(ChecksPassed)` routes the `"failed"` branch with
    the redacted failure summary in `rework_notes`; without a condition or rework edge, the step
    blocks with `ci_failed`. Local base-branch sync skips dirty, diverged or detached checkouts
    with a `warning` event and never fails a merged pull request.
    Each approval covers its own action and is asked in every approval mode. The approval
    records the branch, and the `approval_requested` event records the action. A step that
    skips approvals does each action as soon as the one before it ends.
  - The pull request targets the run's `base_branch` (`gh pr create --base`), or the
    repository's default branch when the run recorded none. The merge uses the step's merge
    method into the pull request's base. It does not wait for checks that are not
    required. When GitHub does not merge it (a required check, branch protection, a merge
    queue), the node fails with `pr_merge_failed`, and a retry repeats only the merge. The
    request binds the expected head commit and never schedules auto-merge or joins a queue.
  - A step that merges first asks `gh` whether a pull request was already merged at the local
    commit, so a repeat does nothing even when GitHub deleted the branch.
  - A push is not forced unless the step sets **force push**: then it is
    `--force-with-lease=refs/heads/<branch>:<commit>`, with the commit at the effective push URL
    a moment before. An absent branch uses an empty expected commit and must remain absent.
    The push, the pull request
    and the merge look again just before they act, so a repeat after an interruption does none
    twice. Every job of the run uses the Git settings (hooks, signing, remote) of the run's
    policy snapshot.
  - If the run is cancelled while a push or a pull request is under way and it still reaches the
    remote, the event is recorded (`branch_pushed`, `pull_request_opened` or
    `pull_request_merged`, with the detail `after_stop`) and the run stays cancelled.
- When a run ends or is interrupted, cleanup keeps worktrees required by pending
  questions. The engine retries for a few seconds when a stopped process
  still holds a file and stops retrying as soon as the run is live again. A link is
  removed as a link and never followed, and a run folder or worktrees folder that is a
  link is left alone. All branches stay.

`git` is a runtime requirement and `gh` is required only for SourceControl. Both are found on
the PATH, never in the project folder or the current directory, and are started as direct
executables with an environment allowlist and a PATH rebuilt without the project, with the
settings a repository could use to run code overridden.
[Security](../security/git.md#git-and-gh) lists the processes, exactly what is read and
overridden, and what remains exposed.

All of this work runs on worker threads, never inside the engine's transaction. `prepare` is the
exception: it asks Git before it opens its transaction, on the caller's thread, for up to a
minute per question. The app never calls it on the UI thread:
[`Runner::start`](desktop-app.md#starting-from-the-app) does it on a worker.

Failures carry codes on the node and in the event trail: `worktree_failed`, `commit_failed`,
`merge_conflict`, `conflict_unresolved`, `git_failed`, `remote_failed`, `push_failed`, `pr_failed`, `pr_merge_failed`,
`ci_failed`, `ci_timeout` and `ci_check_failed`. Starting a
run can also be refused with `git_missing`, `git_failed`, `git_timeout` (Git did not answer
in time), `git_setup_unsafe` (SAIO's empty hooks folder, used while the policy does not run
the repository's hooks, has something in it or is a link, or the repository defines more
settings than can be checked) and `remote_invalid`. The events this adds
are `warning`, `drift`, `reconciled`, `branch_pushed`, `pull_request_opened`,
`pull_request_merged`, `ci_waiting`, `ci_passed`, `ci_failed` and `base_branch_synced`,
whose details are codes.

## Merge conflicts

This covers a join. A conflict in the merge of an agent's or a test pipeline's own worktree
fails that step with `merge_conflict` and aborts the merge: a join before the step is what
makes it resolvable.

A join that conflicts keeps the merge open in its worktree, markers and all, and records on
the node the branch, the unmerged files (at most 200, more fail the join), the branches still
to merge and the worktree's folder. The node is `blocked` with `merge_conflict`, the event is
`merge_conflict` with the file count, and no other join of the run starts meanwhile. The
worktree outlives an interruption and a restart, and is removed when the run ends.

The step's `on_conflict` decides who resolves it:

| Value | Behavior |
| --- | --- |
| `ask` (default) | The run waits for the operator. |
| `agent_review` | An agent resolves it, and the operator approves (`review_conflict`) before the commit. |
| `agent_auto` | An agent resolves it, and it is committed at once. |

In a `manual` flow no resolver starts by itself: the conflict stays open until the operator
asks for one.

The operator sends `ResolveConflict` with `Continue`, after editing the files in the folder, or
with `Agent`, whose resolution is reviewed unless the step is `agent_auto`. `Retry` starts the
join over, dropping the edits, and `Skip` and `Cancel` leave the conflict behind.

The step's `conflict_profile_id` counts only while the step joins and `on_conflict` is not
`ask`; the editor drops it otherwise. The agent is the one the operator picks, else that one, else the
profile of the step whose branch conflicted. It has to be one of the run's agents and able to
change files, on a client that can hold it to the permissions a resolver gets (below). A
`conflict_profile_id` that cannot is refused at start (`conflict_no_agent`,
`permission_not_enforceable`), a profile picked at the conflict with `conflict_no_agent`, and a
step's profile that cannot is not the default, so the conflict waits for the operator. It counts as an agent run, under the budget, concurrency,
time and turn limits. With no agent run left the conflict stays open for the operator
(`budget_exceeded`). It runs in the open worktree with a free-form answer, no questions and no
Git permission beyond reading (tools of the project that need more are left out), and its prompt holds the conflicted files and the reports of both sides as
delimited data. A failed or stopped agent leaves the conflict open. Its edits stay in the
folder.

Before the merge is committed, whoever resolved it:

- the worktree is still the one made, and `HEAD` and `MERGE_HEAD` are the recorded commits,
- no file keeps a `<<<<<<<` or `>>>>>>>` line of this merge, also in a commit made by hand,
- nothing outside the conflicted files differs from the merge as Git made it, in the folder or
  in the index, and there is no new untracked file (ignored files are left out).

A file with no markers (changed on one side and deleted on the other, or binary) is taken as
it is in the folder: present is kept, absent is deleted. From an agent it counts only when it
changed, deleted or staged the file. Otherwise the step is blocked with `conflict_unresolved`.
SAIO then stages the conflicted files, commits the merge as `SAIO` and merges what is left,
which can conflict again. From the first concluded merge on, the run branch holds what was
resolved: `Retry` of a later conflict goes on from it, and it stays there if the step is skipped.
The event is `conflict_resolved`, and the step goes on as after a
clean join. A commit made but not recorded, for example because the app closed, is recognised
and not made twice.

## Recovery

- **Closing and reopening.** Closing the window with an active run asks for confirmation
  before stopping the clients. The runner waits up to 3 seconds for their results and up
  to 5 seconds for worktree cleanup. On opening the project, any run left active becomes
  `interrupted`, and **Resume** continues it.
- **Unfinished steps.** An agent step with saved answers, a finished instance or an instance
  stopped at its limit keeps them: finished instances keep their results, and the others
  start again with their answer history and worktree checkpoint. Other unfinished steps
  start over, with the retries they used. Every start is a fresh prompt. Completed work and
  branches are retained.
- **Other state.** Open approvals are withdrawn and raised again when needed. Pending
  questions keep their saved answer history and worktree checkpoints. External effects
  are reconciled before repeating a push, pull request or merge. Active runs stay within
  `max_concurrent_runs`. Project open sweeps abandoned worktrees, keeping checkpointed ones and those
  of a run that resumes meanwhile.

## Consistency

Every change to a run (its state, events and approvals) is one transaction, and agents start
only after it commits. An update that fails in an unexpected way is rolled back and the run
is marked `interrupted`, so a run is never left half applied. The operator can resume it.

## Storage

Record kinds in the project database's JSON document table:

- `run`: the task, base commit, branch, the workflow and profile snapshots, the status, the
  state of each node (attempts, loops, instances, reports, and for the dynamic steps the plan
  items, the decision and the reason it was left out) and the totals. A run without the
  dynamic step fields loads with none of them.
- `run_event`: append-only transitions, decisions, approvals, external effects and warnings,
  each with its actor (operator, agent or system). It is the audit trail.
- `approval`: as above.

Raw logs and worktrees live in `.saio/runs/` and `.saio/worktrees/`, both under the
links rule of [Storage](../architecture.md#storage). A link at either is refused.

## Default workflow

On first install, the app database (`<config_dir>/saio.db`) seeds starter roles, the global
agents Planner (`Planner`, read-only, `PlanReport.v1`), Builder (`Worker`, may write but not
delete, `WorkerReport.v1`, up to 4 instances) and Reviewer (`Reviewer`, read-only,
`ReviewReport.v1`), and the global workflow "Plan, build, review", made in `src/defaults.rs`:

`plan` (Planner) -> `approve_plan` (human approval) -> `split_plan` (Split plan / `DynamicFanout`)
-> `build` (Builder, `per_plan_item`, 1 to 4 instances) -> `integrate` -> `review` (Reviewer) ->
`review_check` (`Condition`, `ReviewApproved`: **Approved** finishes the workflow, **Needs fixes**
loops back to `build` up to 2 times). It has no test or source control step, because test
commands belong to the project and a pull request needs `gh`: the run ends on its local branch.
A plan of more than 4 items blocks `build` with `too_many_items`, and Retry plans again.

`src/defaults.rs` also provides a **Conditional routing** template (`route` as a `Condition` in
`AgentDecision` mode routing between `agent_a` and `agent_b`) and an
**Autonomous PR & CI** template (`plan` -> `split_plan` -> `build` -> `integrate` -> `open_pr`
-> `review` -> `review_check` -> `ci_merge` -> `ci_check`, with bounded rework loops back to
`build` on review changes or CI failures).

A test checks that the defaults pass the workflow validation, the dynamic wiring rules and what
Claude Code can enforce under the default tool policy.

Claude Code must still be enabled under Providers in App Settings (switching it on runs its
test) and the test must have found the client before a run can start. That setting is app-wide,
so a new project needs nothing more.

## Errors

Machine-readable codes, translated as `error.<code>`: `provider_not_runnable`,
`permission_not_enforceable`, `tool_denied`, `tool_runs_written_code`, `tool_git_forbidden`, `tool_command_invalid`, `node_not_runnable`, `not_a_git_repo`, `git_missing`,
`gh_missing`, `run_active`, `provider_disabled`, `provider_not_checked`, `agent_disabled`, `invalid_state`,
`merge_conflict`, `conflict_unresolved`, `conflict_no_agent`, `budget_exceeded`, `approval_decided`, `approval_expired`,
`task_required` and `task_not_open`.

Node failures and blocks carry codes too, such as `timeout`, `cancelled`, `invalid_report`,
`client_failed`, `client_missing`, `client_unsafe`, `limit_exceeded`, `log_failed`,
`command_unsupported`, `command_missing`, `tests_failed`,
`command_denied`, `approval_rejected`, `rework_exhausted`, `changes_requested`, and for the
dynamic steps `empty_plan`, `too_many_items`, `invalid_decision`, `no_plan_items`,
`not_chosen`, `source_skipped` and `other_first` (the reasons a step was left out). They are
stored on the node and in the event trail, never as prose, and the app translates
each one as `runs.code.<code>`, showing a code it does not know as it is.

## Acceptance criteria

- A run uses only the snapshot taken at start, however agents and workflows change.
- A second run starts only after the first has ended. Another project is unaffected.
- A workflow with an API provider, an unenforceable permission or a dynamic step that is not
  wired so it can run is refused at start and creates nothing.
- Read-only profiles cannot change the repository, and a worker without a shell, or on
  Codex, never writes outside its worktree and the extra writable folders of its profile.
  The shells of Claude Code and Antigravity are not confined, which is why a profile gets it only with every
  permission or as a guarded shell the user chose.
- The prompt never appears in a process argument list.
- A malformed or wrongly versioned report fails its node and never advances the run.
- Retries and rework loops stop at their configured bounds, and a failed test blocks the
  run without a retry.
- An approval covers one action. A repeated action, or an expired approval, asks again.
- Hitting a budget limit stops the agents and fails the run, with the cause recorded.
- After a restart, an interrupted run resumes without repeating finished nodes, a push or a
  pull request.
- A merge conflict blocks the join with the merge open, loses neither side and leaves the
  project's branch and files untouched.
- No test needs a provider account or a paid call. A fake agent covers the engine.

## Out of scope

Docker or other container isolation, API providers, several runs at once in a project,
rebase, external task sources, and provider sign-in
checks.
