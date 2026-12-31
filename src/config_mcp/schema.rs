//! Workflow JSON schema reference and automatic canvas layout for `saio_config`.
//!
//! Every enum helper uses an exhaustive `match` with no wildcard arm so adding a new domain
//! variant forces updating this schema at compile time.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use crate::model::{
    ConflictPolicy, Escalation, FailureAction, FileOp, FileOutputPolicy, FlowNode, GitHubOp,
    MergeMethod, NetworkMode, NodeKind, ReasoningEffort, SkillActivation, SourceControlAction,
    SpawnPolicy, TransformOp, TriggerSpec,
};

/// Canvas coordinates `[x, y]` in canvas points matching `WorkflowDefinition::layout`.
pub type CanvasPoint = [f32; 2];

const LAYOUT_ORIGIN_X: f32 = 80.0;
const LAYOUT_ORIGIN_Y: f32 = 80.0;
const LAYOUT_COL_STEP: f32 = 300.0;
const LAYOUT_ROW_STEP: f32 = 160.0;

fn node_kind_info(kind: NodeKind) -> Value {
    let (description, required_fields) = match kind {
        NodeKind::Agent => (
            "Runs an agent profile in an isolated worktree.",
            vec!["profile_id"],
        ),
        NodeKind::HumanApproval => (
            "Pauses the run for operator approval before continuing.",
            vec![],
        ),
        NodeKind::TestPipeline => (
            "Runs local test commands sequentially inside the run workspace.",
            vec!["config.commands"],
        ),
        NodeKind::OrchestratorDecision => (
            "Reads an upstream DecisionReport.v1 to pick among configured options.",
            vec!["config.options"],
        ),
        NodeKind::Condition => (
            "Routes execution along branches by rule, expression, or AI agent decision; branches may target ancestors for bounded rework loops.",
            vec!["config.condition"],
        ),
        NodeKind::Loop => (
            "Iterates over a list expression and repeats target_node and its downstream steps.",
            vec!["config.loop_cfg"],
        ),
        NodeKind::File => (
            "Reads, writes, or lists workspace files safely relative to the project root.",
            vec!["config.file"],
        ),
        NodeKind::Transform => (
            "Parses, formats, filters, maps, templates, or aggregates typed data.",
            vec!["config.transform"],
        ),
        NodeKind::Command => (
            "Runs a single command with explicit program and argument array (no shell).",
            vec!["config.command"],
        ),
        NodeKind::HttpRequest => (
            "Sends an HTTP request to a project-authorized HttpApi destination.",
            vec!["config.http"],
        ),
        NodeKind::GitHub => (
            "Performs a GitHub issue, branch, or PR operation via gh.",
            vec!["config.github"],
        ),
        NodeKind::DiscordWebhook => (
            "Posts a rendered message to a project-authorized DiscordWebhook destination.",
            vec!["config.discord"],
        ),
        NodeKind::Integration => (
            "Joins and merges parallel worktree branches onto the run branch.",
            vec![],
        ),
        NodeKind::SourceControl => (
            "Commits, pushes, opens/updates a PR, waits for CI, and optionally merges.",
            vec!["config.sc_action"],
        ),
        NodeKind::DynamicFanout => (
            "Splits an upstream PlanReport.v1 into per-item fan-out work items.",
            vec![],
        ),
        NodeKind::TaskPicker => (
            "Starts runs automatically by picking open tasks on a schedule interval.",
            vec!["config.interval_seconds"],
        ),
        NodeKind::Join => (
            "Legacy join step kept for compatibility; prefer integration for new workflows.",
            vec![],
        ),
    };
    json!({
        "kind": kind.key(),
        "description": description,
        "required_fields": required_fields,
    })
}

fn trigger_spec_info(spec: &TriggerSpec) -> Value {
    let (description, fields) = match spec {
        TriggerSpec::Schedule { .. } => (
            "Fires on a fixed interval in seconds (10..=86400).",
            json!({"interval_seconds": "u64 (10..=86400)"}),
        ),
        TriggerSpec::FileWatch { .. } => (
            "Fires when matching files change under a relative project directory.",
            json!({
                "directory": "relative path (empty = project root)",
                "pattern": "optional glob e.g. *.csv",
                "debounce_ms": "u64 (0..=60000)"
            }),
        ),
        TriggerSpec::TaskEvent { .. } => (
            "Fires on task lifecycle events.",
            json!({"event": "created | status_changed | any"}),
        ),
        TriggerSpec::GitEvent { .. } => (
            "Fires when local Git HEAD or branch changes.",
            json!({"event": "head_changed | branch_changed | any"}),
        ),
        TriggerSpec::FlowCompleted { .. } => (
            "Fires when another workflow finishes.",
            json!({
                "source_flow_id": "workflow id (must differ from flow_id)",
                "on_status": "succeeded | failed | any"
            }),
        ),
    };
    json!({
        "type": spec.kind_key(),
        "description": description,
        "fields": fields,
    })
}

fn file_op_info(op: FileOp) -> Value {
    let desc = match op {
        FileOp::Read => "Read a relative file from the workspace.",
        FileOp::Write => "Write rendered content_template to a relative file.",
        FileOp::List => "List files in a relative directory (empty = workspace root).",
    };
    json!({"op": op.key(), "description": desc})
}

fn transform_op_info(op: TransformOp) -> Value {
    let desc = match op {
        TransformOp::ParseJson => "Parse JSON string from input_expr into structured data.",
        TransformOp::ParseCsv => "Parse CSV/TSV text from input_expr into rows.",
        TransformOp::FormatJson => "Format input_expr value as JSON text.",
        TransformOp::FormatCsv => "Format rows from input_expr as CSV/TSV text.",
        TransformOp::Filter => "Filter list items where field equals value.",
        TransformOp::MapFields => "Project fields using comma-separated dst=src pairs in value.",
        TransformOp::Template => "Render template string using {{step.field}} placeholders.",
        TransformOp::Aggregate => "Aggregate list items from input_expr (optionally by field).",
    };
    json!({"op": op.key(), "description": desc})
}

fn github_op_info(op: GitHubOp) -> Value {
    let desc = match op {
        GitHubOp::GetIssue => "Fetch an issue by number.",
        GitHubOp::CreateIssue => "Create a new GitHub issue from title_template and body_template.",
        GitHubOp::UpdateIssue => "Update an issue's title, body, labels, or state.",
        GitHubOp::AddComment => "Add a comment to an issue or PR by number.",
        GitHubOp::CreateBranch => "Create a safe Git branch.",
        GitHubOp::OpenPr => "Open a pull request from the current branch.",
        GitHubOp::GetPrChecks => "Inspect CI check status for a pull request.",
        GitHubOp::MergePr => "Merge a pull request by number.",
    };
    json!({"op": op.key(), "description": desc})
}

fn failure_action_info(action: FailureAction) -> Value {
    let desc = match action {
        FailureAction::Retry => "Automatically retry up to max_retries before failing.",
        FailureAction::Block => "Block the step and fail/pause the run immediately.",
        FailureAction::AwaitDecision => "Pause and ask the operator how to proceed.",
    };
    json!({"action": action.key(), "description": desc})
}

fn source_control_action_info(action: SourceControlAction) -> Value {
    let (key, desc) = match action {
        SourceControlAction::Full => ("full", "Commit, push, open PR, and optionally wait/merge."),
        SourceControlAction::PublishPr => ("publish_pr", "Push run branch and open or update PR."),
        SourceControlAction::WaitCiAndMerge => (
            "wait_ci_and_merge",
            "Wait for CI checks, merge the PR, and optionally sync local base branch.",
        ),
        SourceControlAction::Commit => ("commit", "Commit work onto the run branch locally only."),
        SourceControlAction::Push => (
            "push",
            "Commit and push the run branch without opening a PR.",
        ),
        SourceControlAction::WaitCi => ("wait_ci", "Wait for CI checks on an already-opened PR."),
    };
    json!({"sc_action": key, "description": desc})
}

fn merge_method_info(method: MergeMethod) -> Value {
    let desc = match method {
        MergeMethod::Merge => "Standard merge commit.",
        MergeMethod::Squash => "Squash commits into one commit on the base branch.",
        MergeMethod::Rebase => "Rebase commits onto the base branch.",
    };
    json!({"merge_method": method.key(), "description": desc})
}

fn conflict_policy_info(policy: ConflictPolicy) -> Value {
    let (key, desc) = match policy {
        ConflictPolicy::Ask => (
            "ask",
            "Pause and wait for the operator to resolve conflicts.",
        ),
        ConflictPolicy::AgentReview => (
            "agent_review",
            "An agent resolves conflicts and the operator approves before committing.",
        ),
        ConflictPolicy::AgentAuto => (
            "agent_auto",
            "An agent resolves conflicts and commits automatically.",
        ),
    };
    json!({"on_conflict": key, "description": desc})
}

fn file_output_policy_info(policy: FileOutputPolicy) -> Value {
    let desc = match policy {
        FileOutputPolicy::RunOnly => "Keep produced files inside run artifact storage only.",
        FileOutputPolicy::AutoWrite => {
            "Write produced files into the project folder automatically."
        }
        FileOutputPolicy::AwaitDiffReview => {
            "Hold produced files for operator diff review before writing."
        }
    };
    json!({"file_output": policy.key(), "description": desc})
}

fn network_mode_info(mode: NetworkMode) -> Value {
    let desc = match mode {
        NetworkMode::Disabled => "No outbound network access.",
        NetworkMode::Allowlist => "Outbound access limited to allowed hosts.",
        NetworkMode::Restricted => "Restricted network access.",
        NetworkMode::Unrestricted => "Unrestricted outbound network access.",
    };
    json!({"network_mode": mode.key(), "description": desc})
}

fn escalation_info(esc: Escalation) -> Value {
    let desc = match esc {
        Escalation::AutoDeny => "Automatically deny actions outside policy.",
        Escalation::AutoAllow => "Automatically allow actions outside policy.",
        Escalation::HumanApproval => "Ask the operator for approval.",
    };
    json!({"escalation": esc.key(), "description": desc})
}

fn skill_activation_info(act: &SkillActivation) -> Value {
    let (desc, extra) = match act {
        SkillActivation::Global => ("Active for every agent unless excluded.", json!({})),
        SkillActivation::ByRole { .. } => (
            "Active for agents whose role matches one of `roles`.",
            json!({"roles": ["planner", "worker"]}),
        ),
        SkillActivation::Assigned => ("Active only when explicitly assigned.", json!({})),
    };
    json!({"mode": act.key(), "description": desc, "example_fields": extra})
}

fn spawn_policy_info(policy: SpawnPolicy) -> Value {
    let desc = match policy {
        SpawnPolicy::Fixed => "Run a fixed number of instances (usually 1).",
        SpawnPolicy::Orchestrator => "Instance count chosen by an upstream OrchestratorDecision.",
        SpawnPolicy::PerPlanItem => "One instance per item from an upstream DynamicFanout.",
        SpawnPolicy::Conditional => "Runs only if selected by an upstream OrchestratorDecision.",
    };
    json!({"policy": policy.key(), "description": desc})
}

fn reasoning_effort_info(effort: ReasoningEffort) -> Value {
    let desc = match effort {
        ReasoningEffort::Default => "Use the client's default reasoning effort (omits override).",
        ReasoningEffort::Low => "Fast, minimal reasoning effort.",
        ReasoningEffort::Medium => "Balanced reasoning effort.",
        ReasoningEffort::High => "Deep reasoning effort.",
        ReasoningEffort::XHigh => "Extra high reasoning effort (Codex / Antigravity).",
        ReasoningEffort::Max => "Maximum reasoning effort (Claude Code).",
    };
    json!({"effort": effort.key(), "description": desc})
}

/// Complete structured JSON schema and examples for building valid SAIO workflows.
pub fn workflow_schema() -> Value {
    let node_kinds: Vec<Value> = NodeKind::ALL.into_iter().map(node_kind_info).collect();
    let trigger_specs: Vec<Value> = [
        TriggerSpec::Schedule {
            interval_seconds: 300,
        },
        TriggerSpec::FileWatch {
            directory: String::new(),
            pattern: String::new(),
            debounce_ms: 500,
        },
        TriggerSpec::TaskEvent {
            event: "created".into(),
        },
        TriggerSpec::GitEvent {
            event: "head_changed".into(),
        },
        TriggerSpec::FlowCompleted {
            source_flow_id: "wf-example".into(),
            on_status: "succeeded".into(),
        },
    ]
    .iter()
    .map(trigger_spec_info)
    .collect();
    let file_ops: Vec<Value> = FileOp::ALL.into_iter().map(file_op_info).collect();
    let transform_ops: Vec<Value> = TransformOp::ALL
        .into_iter()
        .map(transform_op_info)
        .collect();
    let github_ops: Vec<Value> = GitHubOp::ALL.into_iter().map(github_op_info).collect();
    let failure_actions: Vec<Value> = FailureAction::ALL
        .into_iter()
        .map(failure_action_info)
        .collect();
    let sc_actions: Vec<Value> = [
        SourceControlAction::Full,
        SourceControlAction::PublishPr,
        SourceControlAction::WaitCiAndMerge,
        SourceControlAction::Commit,
        SourceControlAction::Push,
        SourceControlAction::WaitCi,
    ]
    .into_iter()
    .map(source_control_action_info)
    .collect();
    let merge_methods: Vec<Value> = MergeMethod::ALL
        .into_iter()
        .map(merge_method_info)
        .collect();
    let conflict_policies: Vec<Value> = [
        ConflictPolicy::Ask,
        ConflictPolicy::AgentReview,
        ConflictPolicy::AgentAuto,
    ]
    .into_iter()
    .map(conflict_policy_info)
    .collect();
    let file_output_policies: Vec<Value> = FileOutputPolicy::ALL
        .into_iter()
        .map(file_output_policy_info)
        .collect();
    let spawn_policies: Vec<Value> = [
        SpawnPolicy::Fixed,
        SpawnPolicy::Orchestrator,
        SpawnPolicy::PerPlanItem,
        SpawnPolicy::Conditional,
    ]
    .into_iter()
    .map(spawn_policy_info)
    .collect();
    let network_modes: Vec<Value> = NetworkMode::ALL
        .into_iter()
        .map(network_mode_info)
        .collect();
    let escalations: Vec<Value> = Escalation::ALL.into_iter().map(escalation_info).collect();
    let skill_activations: Vec<Value> = [
        SkillActivation::Global,
        SkillActivation::ByRole { roles: Vec::new() },
        SkillActivation::Assigned,
    ]
    .iter()
    .map(skill_activation_info)
    .collect();
    let reasoning_efforts: Vec<Value> = ReasoningEffort::ALL
        .into_iter()
        .map(reasoning_effort_info)
        .collect();

    json!({
        "flow_input": {
            "name": "string (required, non-empty)",
            "description": "string",
            "nodes": "array of FlowNode (at least 1, acyclic depends_on)",
            "rework_edges": "array of { from, to, max_loops } (optional; prefer Condition branches for rework loops)",
            "settings": {
                "max_concurrency": "u32 (>= 1, default 6)",
                "budget_usd": "optional f64 (> 0)",
                "max_rework_loops": "u32 (1..=10, default 3)",
                "mode": "manual | recommended | automatic",
                "default_on_failure": "retry | block | await_decision"
            }
        },
        "flow_node": {
            "id": "unique string id",
            "kind": "one of node_kinds[*].kind",
            "profile_id": "required for agent nodes; optional for condition (agent_decision) and source_control (agent that drafts commit/PR text)",
            "depends_on": ["upstream node ids"],
            "spawn": {
                "policy": "fixed | orchestrator | per_plan_item | conditional",
                "min_instances": "u32 (>= 1)",
                "max_instances": "u32 (>= min_instances, <= profile.limits.max_instances)",
                "concurrency_cap": "u32 (>= 1)"
            },
            "timeout_seconds": "optional u32",
            "on_failure": { "action": "retry | block | await_decision", "max_retries": "u32" },
            "approval_required": "bool (default false; pauses for operator approval before starting the step itself — distinct from config.skip_approval, which controls publishing approvals on source_control steps)",
            "start_when": "all | first",
            "config": {
                "expiry_hours": "optional u32 (hours before an approval prompt expires; applies to human_approval, approval_required gates, source_control publishing/text approvals, and conflict reviews)",
                "commands": "array of strings (local test commands run sequentially by test_pipeline steps)",
                "options": "array of strings (decision choice slugs for orchestrator_decision steps)",
                "prompt_template": "string (optional extra instruction template supporting {{step.field}}; appended to agent prompts, or used as commit/PR text instructions on source_control steps when profile_id is set)",
                "condition": {
                    "mode": "rule | agent_decision",
                    "rule": "review_approved | checks_passed | decision_choice | expression",
                    "criteria": "string (<= 2000 chars, for agent_decision)",
                    "expression": "string (for rule == expression)",
                    "branches": [{ "label": "string", "when": "string", "target": "node id or empty string", "max_loops": "optional u32 (required when target is an ancestor)" }]
                },
                "loop_cfg": { "items_expr": "expression", "max_iterations": "1..=500", "target_node": "downstream node id" },
                "file": { "op": "read | write | list", "path": "relative path", "format": "auto | json | csv | tsv | text | markdown", "content_template": "template" },
                "transform": { "op": "parse_json | parse_csv | format_json | format_csv | filter | map_fields | template | aggregate", "input_expr": "expr", "field": "string", "value": "string", "template": "string", "delimiter": "string" },
                "command": { "program": "executable name", "args": ["arg"], "cwd": "relative dir" },
                "http": { "destination_id": "dst-...", "method": "get | post | put | patch | delete", "path": "relative path", "headers": {}, "body_template": "string" },
                "github": { "op": "get_issue | create_issue | update_issue | add_comment | create_branch | open_pr | get_pr_checks | merge_pr", "number": "string", "title_template": "string", "body_template": "string", "branch": "string", "labels": [], "state": "string" },
                "discord": { "destination_id": "dst-...", "message_template": "string (<= 2000 chars)" },
                "sc_action": "full | publish_pr | wait_ci_and_merge | commit | push | wait_ci (default full; source_control stage)",
                "skip_approval": "bool (default false; on source_control steps that publish — publish_pr, push, wait_ci_and_merge, full — false asks for separate operator approvals before each external GitHub action such as Push, Open pull request, and Merge, whereas true runs those publishing actions without prompting; distinct from flow_node.approval_required, which asks before starting the step itself)",
                "merge_pr": "bool (default false; on source_control with sc_action == full, merges the PR into the repository's default branch)",
                "force_push": "bool (default false; on source_control steps that push, pushes with --force-with-lease against the remote tip it saw)",
                "merge_method": "merge | squash | rebase (default merge; how source_control merges its pull request)",
                "wait_for_ci": "bool (default false; on source_control full or wait_ci_and_merge, waits for GitHub PR CI checks to pass before merging; wait_ci always waits)",
                "ci_poll_seconds": "u32 (default 30, max 3600; seconds between gh pr checks polls while waiting for CI)",
                "ci_timeout_minutes": "optional u32 (max 1440; maximum minutes to wait for CI checks before timing out; default 30 when omitted, null = no limit)",
                "update_base_branch": "bool (default false; fast-forwards the local base branch from the remote after merging the pull request)",
                "on_conflict": "ask | agent_review | agent_auto (default ask; what integration or committing source_control steps do when parallel branches conflict)",
                "conflict_profile_id": "optional string (agent profile id with write/delete permissions that resolves conflicts when on_conflict is agent_review or agent_auto; null uses the agent whose branch conflicted)",
                "file_output": "run_only | auto_write | await_diff_review (default run_only; how file-producing steps write to the project folder)",
                "interval_seconds": "u32 (10..=86400, default 60; polling interval for task_picker steps)"
            }
        },
        "enums": {
            "node_kinds": node_kinds,
            "spawn_policies": spawn_policies,
            "failure_actions": failure_actions,
            "source_control_actions": sc_actions,
            "merge_methods": merge_methods,
            "conflict_policies": conflict_policies,
            "file_output_policies": file_output_policies,
            "file_ops": file_ops,
            "transform_ops": transform_ops,
            "github_ops": github_ops,
            "trigger_specs": trigger_specs,
            "network_modes": network_modes,
            "escalations": escalations,
            "skill_activations": skill_activations,
            "reasoning_efforts": reasoning_efforts
        },
        "agent_permission_constraints": {
            "allowed_paths": "Must be empty or whole-worktree (`**`, `**/*`, `./**`) for all clients in workflow runs. Folder allowlists (e.g. `leads/**`) are enforced only in interactive conversations and are refused at workflow run start (`allowed_paths`).",
            "denied_paths": "Claude Code enforces project `denied_paths` via `Read`/`Edit` deny rules when `shell_execute` is false (or when `guarded_shell` is true) — do NOT clear `denied_paths` for Claude Code agents without unconfined shell. Codex and Antigravity cannot enforce `denied_paths` and require the project list to be empty.",
            "shell_execute": "On Claude Code and Antigravity, an unconfined shell (`shell_execute: true, guarded_shell: false`) requires `read`, `write`, `delete`, `network: unrestricted` on both agent and project, and empty `denied_paths`. Set `guarded_shell: true` to use best-effort rules instead.",
            "network": "Only `disabled` or `unrestricted` can be enforced in workflow runs; `allowlist` and `restricted` are refused on all clients.",
            "secrets": "Must be `none` on agent profiles for workflow runs; use project Destinations and OS-encrypted secrets for HTTP/Discord steps instead.",
            "codex": "Requires `filesystem.read: true`, `git.read: true`, `filesystem.delete: true` whenever `filesystem.write: true`, empty `denied_paths`, empty `denied_commands` when shell/tools are enabled, and `git.push: true` if both `write` and `unrestricted` network are enabled.",
            "antigravity": "Requires empty `denied_paths`, `load_user_config: false`, and cannot enforce per-tool commands without shell (`shell_execute: true`).",
            "local_servers": "llama-cpp and lm-studio run on Claude Code and require `load_user_config: false`."
        },
        "example_minimal_flow": {
            "name": "Build and review",
            "description": "Implements the task and reviews the change.",
            "nodes": [
                { "id": "build", "kind": "agent", "profile_id": "<builder-agent-id>", "depends_on": [] },
                { "id": "review", "kind": "agent", "profile_id": "<reviewer-agent-id>", "depends_on": ["build"] }
            ],
            "rework_edges": [],
            "settings": {
                "max_concurrency": 4,
                "budget_usd": null,
                "max_rework_loops": 3,
                "mode": "recommended",
                "default_on_failure": "block"
            }
        }
    })
}

/// Actionable explanation for a machine-readable permission refusal reason from
/// `crate::run::agent::check_profile_permissions` / `check_flow_permissions`.
pub fn permission_reason_explanation(reason: &str, provider: &str) -> String {
    match reason {
        "allowed_paths" => "permissions.filesystem.allowed_paths must be empty or cover the whole worktree (`**`, `**/*`, `./**`) for workflow runs; folder allowlists are only supported in interactive conversations.".to_owned(),
        "denied_paths" => format!("{provider} cannot enforce project tool_policy.denied_paths; clear denied_paths in the project tool policy or switch the agent to claude-code."),
        "shell_paths" => "Unconfined shell (shell_execute=true, guarded_shell=false) cannot run while project tool_policy.denied_paths is non-empty; enable guarded_shell, disable shell_execute, or clear denied_paths.".to_owned(),
        "shell_network" => "Unconfined shell requires network='unrestricted' on both the agent and the project tool policy; enable guarded_shell, disable shell_execute, or set network to unrestricted.".to_owned(),
        "shell_writes" => "Unconfined shell requires filesystem.write=true and filesystem.delete=true; enable guarded_shell or grant write and delete.".to_owned(),
        "shell_reads" => "Unconfined shell requires filesystem.read=true; enable guarded_shell or grant read.".to_owned(),
        "network_hosts" => "Network modes 'allowlist' and 'restricted' cannot be enforced in workflow runs; use 'disabled' or 'unrestricted' on both agent and project tool policy.".to_owned(),
        "secrets" => "Agent permissions.secrets must be 'none' for workflow runs.".to_owned(),
        "delete_denied" => "Codex requires permissions.filesystem.delete=true whenever permissions.filesystem.write=true.".to_owned(),
        "no_read" => "Codex cannot withhold permissions.filesystem.read; set filesystem.read=true.".to_owned(),
        "denied_commands" => "Codex with shell or assigned tools cannot enforce project tool_policy.denied_commands; clear denied_commands or remove shell/tools.".to_owned(),
        "git_read" => "Codex requires permissions.git.read=true.".to_owned(),
        "git_push" => "Codex with write and unrestricted network cannot prevent pushing; set permissions.git.push=true or disable network.".to_owned(),
        "user_config" => format!("permissions.load_user_config=true is not supported on {provider}."),
        "no_tools" => "Agent has no usable tools enabled; enable at least read, write, shell, or unrestricted network.".to_owned(),
        "denied_path" => "A project tool_policy.denied_paths entry contains characters Claude Code cannot parse ('(', ')', '\\\\', ':', or leading '//').".to_owned(),
        "denied_command" => "A project tool_policy.denied_commands entry contains parentheses or control characters.".to_owned(),
        "agy_tool_folder" => "Antigravity workflow steps cannot enforce per-tool commands without shell_execute=true; enable guarded_shell or unassign custom tools.".to_owned(),
        "tool_denied" => "An assigned project custom tool matches project tool_policy.denied_commands.".to_owned(),
        "tool_runs_written_code" => "A writer agent without shell_execute or guarded_shell cannot be assigned custom tools.".to_owned(),
        "tool_command_invalid" => "An assigned custom tool command contains unsupported characters.".to_owned(),
        "tool_git_forbidden" => "An assigned custom tool runs a Git or gh command the agent profile forbids.".to_owned(),
        "provider_not_runnable" => format!("Provider '{provider}' cannot execute workflow steps; choose an enabled native client or local server."),
        "model_invalid" => "model_policy.model contains invalid characters that cannot be passed safely to the client.".to_owned(),
        "review_report_required" => "Reviewer and review_synthesizer roles require output_schema='ReviewReport.v1'.".to_owned(),
        other => format!("Client cannot enforce permission ({other})."),
    }
}

/// Computes stage-column canvas coordinates for `nodes` based on topological dependency depth.
pub fn auto_layout_flow(nodes: &[FlowNode]) -> BTreeMap<String, CanvasPoint> {
    let by_id: HashMap<&str, &FlowNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut memo: HashMap<&str, usize> = HashMap::new();

    fn depth<'a>(
        id: &'a str,
        by_id: &HashMap<&'a str, &'a FlowNode>,
        memo: &mut HashMap<&'a str, usize>,
        visiting: &mut HashSet<&'a str>,
    ) -> usize {
        if let Some(&known) = memo.get(id) {
            return known;
        }
        if !visiting.insert(id) {
            return 0;
        }
        let d = by_id
            .get(id)
            .map(|node| {
                node.depends_on
                    .iter()
                    .filter(|dep| by_id.contains_key(dep.as_str()))
                    .map(|dep| depth(dep, by_id, memo, visiting) + 1)
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        visiting.remove(id);
        memo.insert(id, d);
        d
    }

    let mut columns: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for node in nodes {
        let col = depth(&node.id, &by_id, &mut memo, &mut HashSet::new());
        columns.entry(col).or_default().push(node.id.as_str());
    }

    let max_rows = columns.values().map(Vec::len).max().unwrap_or(1);
    let mut layout = BTreeMap::new();
    for (col, ids) in columns {
        let vertical_offset = ((max_rows.saturating_sub(ids.len())) as f32 * LAYOUT_ROW_STEP) / 2.0;
        for (row, id) in ids.into_iter().enumerate() {
            let x = LAYOUT_ORIGIN_X + col as f32 * LAYOUT_COL_STEP;
            let y = LAYOUT_ORIGIN_Y + vertical_offset + row as f32 * LAYOUT_ROW_STEP;
            layout.insert(id.to_owned(), [x, y]);
        }
    }
    layout
}
