# Dynamic nodes

Split plan (`DynamicFanout`), condition (`Condition`), loop (`Loop`), decision
(`OrchestratorDecision`) steps and the spawn policies of the [workflow runner](runner.md),
implemented in `src/run/dynamic.rs`, `src/run/dynamic/` and `src/run/engine/loops.rs`.

The run's node set is fixed. Nothing is added to a run while it runs: a fan-out or a decision
records its result on its own state, and the Agent nodes after it start more or fewer
instances (`<node>-<n>`, as ever), or none. So the table of steps, the choice of a step and
the names of the logs (`<node>-<instance>-<round>`) hold as they are. Instances count against
`max_agent_runs`, the budget and the [concurrency limit](runner.md#scheduling), and a node's `concurrency_cap` still limits
how many of them run at once, so a node with more instances than its cap runs them in waves.

- **Nearest upstream.** Every rule below reads "the nearest upstream node" of some kind: the
  node of that kind that is the fewest dependency steps away (through `depends_on`, directly or
  not), and in flow order among nodes equally near. The node itself is never one.

## Split plan (`DynamicFanout`) and per-item agents

- **`DynamicFanout` (Split plan).** The step reads the first report to arrive of the agent nearest upstream
  whose profile has `output_schema` exactly `PlanReport.v1` (a planner that ran several
  instances is read at the first report to arrive).
  - The report is validated again here.
  - It has no profile of its own, so it is not asked for an approval in `manual` mode, only when
    its `approval_required` is set.
  - Failures block the step at once, whatever its failure action, with no automatic retry:
    `invalid_report` (no report, or one that is not a valid plan), `empty_plan` (a plan with no
    item: a plan that says nothing to do is a planner that failed, not a result) and
    `too_many_items` (more items than the project budget's "Max plan items",
    `Budget::max_plan_items`, default 16, 1 to 256; they are never cut down).
  - On success the step records the items on its state. Each item's title is cut to 200
    characters on one line, its description to 8,192 characters and its paths to 16 paths of 300
    characters.
- **`PerPlanItem`.** The node runs one instance for each item of the fan-out nearest upstream,
  and instance `n` is told item `n` and no other: its prompt has a delimited plan item section
  (the item's place and the number of items, its title, description and paths).
  - The reports of the planner behind the fan-out, which hold every item, and of any other
    `per_plan_item` node before it, which are not tied to this instance's item, are left out of
    the prompt. Other steps' reports are still in it.
  - `min_instances` is not a requirement for this policy: a plan with fewer items runs fewer
    instances.
  - A plan with more items than `max_instances` blocks the node with `too_many_items` before any
    agent starts, because `max_instances` is what the flow validation counted against the
    concurrency limit, and the node is not cut down or run over it.
  - A fan-out with no items (skipped by the operator when its failure action is
    `await_decision`) blocks the node with `no_plan_items`.

## Condition (IF) routing

- **`Condition`.** Evaluates a structured rule or an AI routing decision to select one branch from
  `config.condition.branches`, recording the matched branch key on `node.decision`.
  - **`ConditionMode::Rule`** runs without starting an agent process:
    - `ReviewApproved` reads the nearest upstream `ReviewReport.v1` agent (`approved` or
      `changes_requested`).
    - `ChecksPassed` reads the nearest upstream `TestPipeline` or CI-checking `SourceControl` step
      (`wait_for_ci` / `WaitCiAndMerge`), matching `passed` or `failed`.
    - `DecisionChoice` reads the nearest upstream `DecisionReport.v1` agent and matches its
      `choice` against the branches' `when` keys.
  - **`ConditionMode::AgentDecision`** either reads the nearest upstream `DecisionReport.v1` agent
    (when `profile_id` is unset) or runs an inline read-only router agent derived from `profile_id`
    with `DecisionReport.v1` output schema, the branch keys and labels, and `config.condition.criteria`.
  - **Branch execution and skipping.** When the matched branch targets a forward step, every other
    direct dependent of the `Condition` node that is not the chosen target is marked `skipped` with
    reason `not_chosen`. Downstream nodes whose incoming dependencies are all skipped are skipped
    with `source_skipped`, while a `Join` (or any diamond merge step) runs once all its incoming
    dependencies have either succeeded or been skipped, as long as at least one branch ran.
  - **Bounded rework loops.** When the matched branch targets an ancestor of the `Condition` node,
    the engine triggers a bounded rework loop up to `branch.max_loops` (resetting the target and
    everything downstream of it, carrying any upstream review findings in `rework_notes`). Once
    `max_loops` is exhausted, the step blocks with `rework_exhausted`.
  - **Finish path.** A branch with an empty `target` completes the `Condition` step and skips all
    other forward dependents, ending that path cleanly.

## Loops

- **`Loop`.** Evaluates `config.loop_cfg.items_expr` to a list and repeats steps once per item, one
  item at a time. The repeated steps are `target_node` and everything downstream of it. The
  loop's other direct dependents, and what follows them, run once, after the last item.
  - The loop stays `running` meanwhile. When every repeated step has succeeded or been skipped,
    the next item starts them fresh: attempts, reports, rework loops and rework notes of the item
    before do not reach it. The current item is stored with the run, so an interrupted run
    resumes at the item it was on. Going back from a repeated step to one before the loop runs
    the whole loop again and keeps counting towards its rework limit.
  - Repeated steps read `{{loop.item}}`, its fields (`{{loop.item.title}}`) and `{{loop.index}}`,
    which starts at 1. A repeated agent gets the item in a delimited section of its prompt, in
    place of the report the list came from. An item has the taint of its list.
  - From the second item on, a repeated agent that writes continues from its own branch. Into it
    are merged the writers before it that no join has put on the run branch and, when a join (an
    Integration step or a committing source control step) comes before it, or after it inside the
    loop, the run branch. A repeated agent or test step also gets the branches of the loop's
    writers after it, which hold their earlier items.
  - A join takes a repeated writer's work from any item of the current round of the loop, even
    when the writer is left out on the last one. Branches of an earlier round are never taken.
  - At the end the loop records `results`, the last report of each item (4 KiB each, 128 KiB in
    all, always untrusted), `items` and `count`.
  - An empty list skips the repeated steps with the reason `empty_list` and goes on. A value that
    is not a list blocks the loop with `loop_not_a_list`, and more items than `max_iterations`
    with `loop_too_many_items`.
  - A loop without `target_node` only records its list, and the editor warns about it
    (`loop_no_target`). `flow::validate` refuses a loop inside another (`loop_nested`), a step
    that follows both sides of a loop (`loop_shared`) and a link from a repeated step back to its
    loop (`loop_back`).

## Decisions and the agents they drive

- **`OrchestratorDecision`.** The step reads the first report to arrive of the agent nearest
  upstream whose profile has `output_schema` exactly `DecisionReport.v1` (any role: the usual
  one is `orchestrator`) and compares its `choice` with the step's `config.options`, exactly.

  - No report, or one that is not valid, is `invalid_report`. A choice that is not an option is
    `invalid_decision`. Both block the step at once.
  - On success the step records the choice and the count (a count of 0 in the report is no
    count), and the run goes on.
  - The agent that answers is told its options in a delimited section of its prompt, and gives
    one `choice`: so two decisions that read the same agent must have the same options.
- **`Orchestrator` policy.** The node runs as many instances as the count of the decision
  nearest upstream, kept between `min_instances` and `max_instances`. Without a decision or
  without a count it runs `min_instances`.
- **`Conditional` policy.** The node runs `min_instances` instances when the choice of the
  decision nearest upstream is the node's own id. Otherwise it is `skipped` with the reason
  `not_chosen`, which satisfies the nodes after it like any skipped node.
  - A decision may also offer the option `none`, which no node is called, to choose nothing on
    purpose: then every conditional node is `not_chosen` and the screen says so on each.
  - A decision the operator skipped chose nothing, so the conditional nodes after it are left
    out.

## Skipped steps and retries

- **A step that was not taken.** A fan-out or a decision whose source (the planner or the
  orchestrator it reads) was skipped is itself skipped, with the reason `source_skipped`, and so
  are the `per_plan_item`, `orchestrator` and `conditional` nodes that read one that was, all
  through the rule that a skipped node satisfies the nodes after it.
  - So a planner that is a conditional node, and was not chosen, ends its branch cleanly instead
    of blocking the fan-out on a report that never came.
  - This is settled before a node asks for an approval, so a node that is left out never asks,
    and it does not use up an agent run.
  - A fan-out that the operator skipped by hand leaves no reason, and the per-item node after it
    blocks with `no_plan_items`.
- **Retrying a plan or a decision.** The operator's Retry on a blocked fan-out
  (`invalid_report`, `empty_plan`, `too_many_items`), a blocked decision (`invalid_report`,
  `invalid_decision`) or a per-item node blocked for `too_many_items` or `no_plan_items` also
  starts over the step that made what could not be used (the planner or orchestrator, and for
  the per-item node the fan-out as well), when it finished or was skipped, so a new plan or
  decision is made. A Loop blocked for `loop_too_many_items` or `loop_not_a_list` starts over
  the steps its list reads, and the planner behind a fan-out among them.
  - Every step on the way from what starts over to the blocked node starts over too, so an
    approval in between is asked again, and an IF in between also decides again about what it
    left out.
  - It is one transaction. The planner asks for its approval again if it needs one, and its
    retries, the budget and the limits apply as to any start. Any other block resets only the
    node.

## Start refusals

A run that breaks one of these rules is refused with `node_not_runnable`. The start dialog
applies the same rules before it offers a workflow, and says which step breaks which rule and
what to change.
- A spawn policy other than `fixed` on a node that is not an Agent (`policy_not_agent`).
- A fan-out with no agent upstream whose profile has the output schema exactly `PlanReport.v1`
  (`fanout_source`: a profile with another schema, such as `ManagerAnalysis.v1`, does not
  count).
- A `per_plan_item` node with no fan-out upstream (`per_item_fanout`).
- An `orchestrator` or `conditional` node with no decision upstream (`orchestrated_decision`,
  `conditional_decision`), or a `conditional` node whose id is not among the options of its
  decision, which could never run (`conditional_option`).
- A decision with no agent upstream whose profile has exactly `DecisionReport.v1`
  (`decision_source`);
  - with options that are empty, more than 32, longer than 64 characters, padded with spaces,
    holding a control character or repeated (`decision_options`);
  - that no `orchestrator` or `conditional` node reads, which makes it meaningless
    (`decision_unread`);
  - with a conditional reader and an option that is neither a conditional reader's id nor
    `none`, which could leave every one of them out by accident (`decision_option_unread`);
  - or that reads the same agent as another decision with other options (`decision_shared`).
- A `Condition` step with no matching upstream source (a reviewer for `ReviewApproved`, a test
  pipeline or CI-checking source control step for `ChecksPassed`, or a decision agent for
  `DecisionChoice` / profileless
  `AgentDecision`) is refused with `condition_source`. Invalid branch counts, duplicate or malformed
  `when` keys, missing targets or out-of-range rework loop bounds are refused by `flow::validate`
  (`invalid_condition`, `rework_unbounded`) and `dynamic::check` (`decision_options`).
- A source control step with no agent before it whose profile may change files
  (`publish_needs_writer`), or a `wait_ci_and_merge` step with no publishing source control
  step before it (`merge_needs_publish`).
- A fan-out that nothing reads is allowed, because it only records items. What can never work
  for a reason only the run shows (a planner that is not chosen) is not refused: it is skipped
  as above. `prepare` refuses a run for these, and `flow::validate` shows them in the editor as
  the warning `will_not_start` once the workflow has no errors.

## With the rest of the engine

- Approvals work as for any node: in `manual` mode every Agent node asks once before its
  instances start, whatever their number, and `approval_required` applies to any node.
- An automatic retry runs the whole node again and works out its instances again.
- A rework resets the nodes after its target, which clears their items, decisions and skip
  reasons, and they are worked out again from what comes upstream (a reviewer's findings still
  reach them, a decision that is on the rework path is made again).

- An interruption keeps the items and decisions of the nodes that finished. Incomplete dynamic
  nodes follow [the recovery rules](runner.md#recovery).
- Integration merges the branches of a node's instances in instance order, and a node that was
  left out has none.
- A failed attempt's cost counts as everywhere else.

## Untrusted agent text

- Plan items, choices and reports are text an agent wrote. They are bounded as above (a
  decision's `reason` at 512 characters, its `count` at 32), redacted with the report that held
  them, and shown in the run's conversation as plain text.
- In a prompt a plan item sits between a BEGIN and an END line that carry a code made for that
  prompt (128 random bits from the operating system's randomness through the standard library,
  never reused), which the agent that wrote the item could not know.
- The item's text is cleaned first: any run of three or more hyphens, or of characters that look
  like one, shrinks to two (so no line of it can read as a marker, which has five), line breaks
  are made `\n`, control characters spaces, and the code itself, if it somehow appears, is
  removed.
- What is guaranteed is that the text cannot close its section or open another one. What is not
  guaranteed is what a model does with the words inside it: they are data, and it is told so,
  not a barrier.
- None of it becomes a path, a branch name, an argument or a command.

## Acceptance criteria

- A plan item cannot close its section in a prompt or open another, whatever it holds.
- A fan-out gives each instance of a `per_plan_item` node its own item and no other, and
  never more instances than the node's maximum. A decision outside its options, or a plan
  that is missing, empty, invalid or too long, blocks the step with its code and starts
  nothing. A node the decision did not choose is skipped with its reason, and a rework or a
  resume works the items and decisions out again without adding a node to the run.
