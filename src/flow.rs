//! Workflow definition validation. Pure: it never touches storage and never
//! returns prose. The UI translates `FlowIssue::code` under `flow.issue.<code>`.

use std::collections::{HashMap, HashSet};

use crate::model::{
    AgentProfile, ConditionMode, ConditionRule, FileOp, FlowInput, NodeKind, SpawnPolicy,
    ToolPolicy, TransformOp,
};
use crate::run::agent;
use crate::run::dynamic::{self, loops};
use crate::run::expr::{Comparison, Test};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueCode {
    /// Forward edges form a cycle. Loops must be rework edges.
    Cycle,
    /// Every node has a dependent, so the flow has no final step.
    NoTerminal,
    /// A rework edge is out of bounds or does not point at an ancestor.
    ReworkUnbounded,
    /// Instances that can start in one stage exceed the flow limit.
    ConcurrencyExceeded,
    /// The flow has more than one connected component.
    Disconnected,
    /// A `per_plan_item` agent has no upstream `DynamicFanout` step.
    PerItemWithoutFanout,
    /// An agent node has no profile, an unknown profile, or a disabled one (warning).
    MissingProfile,
    /// Spawn counts are inconsistent or above the profile's limit.
    InvalidSpawn,
    /// Flow settings are out of range.
    InvalidSettings,
    /// A condition step has invalid branches, targets, or criteria.
    InvalidCondition,
    /// A node configuration field is missing, unsafe, or invalid.
    InvalidNodeConfig,
    /// A loop has no step linked to "for each item", so it repeats nothing (warning), or it
    /// names one that does not follow it.
    LoopNoTarget,
    /// A loop is among the steps another loop repeats.
    LoopNested,
    /// A step follows both sides of a loop: the repeated one and the one after it.
    LoopShared,
    /// A repeated step sends the flow back to its own loop, which goes on by itself.
    LoopBack,
    /// A step lacks what it reads, so a run would refuse to start. `rule` names the refusal.
    WillNotStart,
    /// An agent profile on a step asks for permissions its client cannot enforce in a workflow
    /// run under the active project's tool policy.
    PermissionNotEnforceable,
    EmptyFlow,
}

impl IssueCode {
    #[cfg(test)]
    pub const ALL: [IssueCode; 18] = [
        Self::Cycle,
        Self::NoTerminal,
        Self::ReworkUnbounded,
        Self::ConcurrencyExceeded,
        Self::Disconnected,
        Self::PerItemWithoutFanout,
        Self::MissingProfile,
        Self::InvalidSpawn,
        Self::InvalidSettings,
        Self::InvalidCondition,
        Self::InvalidNodeConfig,
        Self::LoopNoTarget,
        Self::LoopNested,
        Self::LoopShared,
        Self::LoopBack,
        Self::WillNotStart,
        Self::PermissionNotEnforceable,
        Self::EmptyFlow,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Cycle => "cycle",
            Self::NoTerminal => "no_terminal",
            Self::ReworkUnbounded => "rework_unbounded",
            Self::ConcurrencyExceeded => "concurrency_exceeded",
            Self::Disconnected => "disconnected",
            Self::PerItemWithoutFanout => "per_item_without_fanout",
            Self::MissingProfile => "missing_profile",
            Self::InvalidSpawn => "invalid_spawn",
            Self::InvalidSettings => "invalid_settings",
            Self::InvalidCondition => "invalid_condition",
            Self::InvalidNodeConfig => "invalid_node_config",
            Self::LoopNoTarget => "loop_no_target",
            Self::LoopNested => "loop_nested",
            Self::LoopShared => "loop_shared",
            Self::LoopBack => "loop_back",
            Self::WillNotStart => "will_not_start",
            Self::PermissionNotEnforceable => "permission_not_enforceable",
            Self::EmptyFlow => "empty_flow",
        }
    }
}

/// One finding. `params` fill `{name}` placeholders in the translated message.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowIssue {
    pub code: IssueCode,
    pub severity: Severity,
    /// The node to focus, or `None` for a flow-level issue.
    pub node_id: Option<String>,
    pub params: Vec<(&'static str, String)>,
}

pub fn has_errors(issues: &[FlowIssue]) -> bool {
    issues.iter().any(|issue| issue.severity == Severity::Error)
}

/// Errors first, then warnings, then node order. Checks policy-independent permission
/// enforceability when no project `ToolPolicy` is supplied; use [`validate_with_policy`] when
/// validating inside an active project.
pub fn validate(flow: &FlowInput, profiles: &[AgentProfile]) -> Vec<FlowIssue> {
    validate_with_policy(flow, profiles, None)
}

/// Errors first, then warnings, then node order, including client permission enforceability
/// against `policy` (or a permissive baseline when `None`).
pub fn validate_with_policy(
    flow: &FlowInput,
    profiles: &[AgentProfile],
    policy: Option<&ToolPolicy>,
) -> Vec<FlowIssue> {
    let mut issues = Vec::new();
    let mut add = |code, severity, node_id: Option<&str>, params: Vec<(&'static str, String)>| {
        issues.push(FlowIssue {
            code,
            severity,
            node_id: node_id.map(str::to_owned),
            params,
        });
    };
    let settings = &flow.settings;
    let nodes = &flow.nodes;

    if nodes.is_empty() {
        add(IssueCode::EmptyFlow, Severity::Error, None, vec![]);
    }
    if settings.max_rework_loops < 1 {
        add(
            IssueCode::InvalidSettings,
            Severity::Error,
            None,
            vec![("field", "max_rework_loops".into())],
        );
    }
    // The project's own limit (`Budget::max_concurrency`) applies when a run starts agents.
    if settings.max_concurrency < 1 {
        add(
            IssueCode::InvalidSettings,
            Severity::Error,
            None,
            vec![("field", "max_concurrency".into())],
        );
    }
    if settings
        .budget_usd
        .is_some_and(|usd| !usd.is_finite() || usd <= 0.0)
    {
        add(
            IssueCode::InvalidSettings,
            Severity::Error,
            None,
            vec![("field", "budget_usd".into())],
        );
    }
    if nodes.is_empty() {
        return sorted(issues, &[]);
    }
    for (node_id, field) in task_picker::problems(flow) {
        add(
            IssueCode::InvalidNodeConfig,
            Severity::Error,
            Some(node_id),
            vec![("field", field.to_owned())],
        );
    }

    let order: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let by_id: HashMap<&str, &crate::model::FlowNode> =
        nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let deps: HashMap<&str, Vec<&str>> = nodes
        .iter()
        .map(|n| {
            let mut seen = HashSet::new();
            let list = n
                .depends_on
                .iter()
                .map(String::as_str)
                .filter(|d| by_id.contains_key(d) && seen.insert(*d))
                .collect();
            (n.id.as_str(), list)
        })
        .collect();
    let profiles_by_id: HashMap<&str, &AgentProfile> =
        profiles.iter().map(|p| (p.id.as_str(), p)).collect();

    // Cycles. ponytail: simple-path DFS can blow up on large flows; use Johnson's algorithm if that happens.
    // Each DFS starts at the earliest node of a cycle so rotations are reported once.
    for start in nodes {
        let start_order = order[start.id.as_str()];
        let mut path = vec![start.id.as_str()];
        fn visit<'a>(
            id: &'a str,
            start: &'a str,
            start_order: usize,
            deps: &HashMap<&'a str, Vec<&'a str>>,
            order: &HashMap<&'a str, usize>,
            path: &mut Vec<&'a str>,
            found: &mut Vec<String>,
        ) {
            for &dep in &deps[id] {
                if order[dep] < start_order {
                    continue;
                }
                if dep == start {
                    let mut cycle = path.clone();
                    cycle.push(start);
                    found.push(cycle.join(" > "));
                } else if !path.contains(&dep) {
                    path.push(dep);
                    visit(dep, start, start_order, deps, order, path, found);
                    path.pop();
                }
            }
        }
        let mut found = Vec::new();
        visit(
            start.id.as_str(),
            start.id.as_str(),
            start_order,
            &deps,
            &order,
            &mut path,
            &mut found,
        );
        for cycle in found {
            add(
                IssueCode::Cycle,
                Severity::Error,
                Some(&start.id),
                vec![("path", cycle)],
            );
        }
    }

    let dependents: HashSet<&str> = deps.values().flatten().copied().collect();
    if nodes.iter().all(|n| dependents.contains(n.id.as_str())) {
        add(IssueCode::NoTerminal, Severity::Error, None, vec![]);
    }

    let ancestors_of = |id: &str| -> HashSet<&str> {
        let mut seen = HashSet::new();
        let mut pending: Vec<&str> = deps[id].clone();
        while let Some(next) = pending.pop() {
            if next == id || !seen.insert(next) {
                continue;
            }
            pending.extend(deps[next].iter().copied());
        }
        seen
    };

    for edge in &flow.rework_edges {
        let goes_back = by_id.contains_key(edge.from.as_str())
            && by_id.contains_key(edge.to.as_str())
            && ancestors_of(&edge.from).contains(edge.to.as_str());
        if edge.max_loops < 1 || edge.max_loops > settings.max_rework_loops || !goes_back {
            add(
                IssueCode::ReworkUnbounded,
                Severity::Error,
                Some(&edge.from),
                vec![
                    ("from", edge.from.clone()),
                    ("to", edge.to.clone()),
                    ("max_loops", edge.max_loops.to_string()),
                    ("limit", settings.max_rework_loops.to_string()),
                ],
            );
        }
    }

    // Loops. The steps on the "after" side start once the repeated ones are done, so they count
    // as later stages.
    let mut stage_deps = deps.clone();
    for node in nodes.iter().filter(|n| n.kind == NodeKind::Loop) {
        let target = node.config.loop_cfg.target_node.as_str();
        let body = loops::body(nodes, node);
        if body.is_empty() {
            let severity = if target.is_empty() {
                Severity::Warning
            } else {
                Severity::Error
            };
            add(IssueCode::LoopNoTarget, severity, Some(&node.id), vec![]);
            continue;
        }
        let mut shared = HashSet::new();
        for after in nodes {
            if after.id == target || !after.depends_on.contains(&node.id) {
                continue;
            }
            shared.extend(
                loops::following(nodes, &after.id)
                    .into_iter()
                    .filter(|id| body.contains(id)),
            );
            if let Some(waits) = stage_deps.get_mut(after.id.as_str()) {
                let repeated = nodes.iter().filter(|n| body.contains(&n.id));
                waits.extend(repeated.map(|n| n.id.as_str()));
            }
        }
        for inside in nodes.iter().filter(|n| body.contains(&n.id)) {
            let mut inside_issue = |code| {
                add(
                    code,
                    Severity::Error,
                    Some(&inside.id),
                    vec![("loop", node.id.clone())],
                );
            };
            if shared.contains(&inside.id) {
                inside_issue(IssueCode::LoopShared);
            }
            if inside.kind == NodeKind::Loop {
                inside_issue(IssueCode::LoopNested);
            }
            let branches = &inside.config.condition.branches;
            if (inside.kind == NodeKind::Condition && branches.iter().any(|b| b.target == node.id))
                || flow
                    .rework_edges
                    .iter()
                    .any(|e| e.from == inside.id && e.to == node.id)
            {
                inside_issue(IssueCode::LoopBack);
            }
        }
    }

    // Stage = longest dependency chain below the node. Agents in one stage can start together.
    fn stage<'a>(
        id: &'a str,
        deps: &HashMap<&'a str, Vec<&'a str>>,
        memo: &mut HashMap<&'a str, u32>,
        visiting: &mut HashSet<&'a str>,
    ) -> u32 {
        if let Some(&known) = memo.get(id) {
            return known;
        }
        if !visiting.insert(id) {
            return 0;
        }
        let deepest = deps[id]
            .iter()
            .map(|&d| stage(d, deps, memo, visiting) + 1)
            .max()
            .unwrap_or(0);
        visiting.remove(id);
        memo.insert(id, deepest);
        deepest
    }
    let mut memo = HashMap::new();
    let mut totals: Vec<(u32, &str, u32)> = Vec::new();
    for node in nodes {
        let instances = if node.kind == NodeKind::Agent {
            node.spawn.max_instances
        } else if crate::run::step_writes_text(node)
            || (node.kind == NodeKind::Condition
                && node.config.condition.mode == ConditionMode::AgentDecision
                && node.profile_id.is_some())
        {
            1
        } else {
            continue;
        };
        let s = stage(&node.id, &stage_deps, &mut memo, &mut HashSet::new());
        match totals.iter_mut().find(|t| t.0 == s) {
            Some(total) => total.2 += instances,
            None => totals.push((s, &node.id, instances)),
        }
    }
    let limit = settings.max_concurrency;
    for (s, node_id, total) in totals {
        if total > limit {
            add(
                IssueCode::ConcurrencyExceeded,
                Severity::Error,
                Some(node_id),
                vec![
                    ("stage", (s + 1).to_string()),
                    ("total", total.to_string()),
                    ("limit", limit.to_string()),
                ],
            );
        }
    }

    // Connected components over the undirected dependency graph.
    let mut neighbours: HashMap<&str, Vec<&str>> =
        nodes.iter().map(|n| (n.id.as_str(), vec![])).collect();
    for (id, list) in &deps {
        for &dep in list {
            neighbours.get_mut(id).unwrap().push(dep);
            neighbours.get_mut(dep).unwrap().push(id);
        }
    }
    let mut visited = HashSet::new();
    let mut roots = Vec::new();
    for node in nodes {
        if !visited.insert(node.id.as_str()) {
            continue;
        }
        roots.push(node.id.as_str());
        let mut pending = vec![node.id.as_str()];
        while let Some(current) = pending.pop() {
            for &next in &neighbours[current] {
                if visited.insert(next) {
                    pending.push(next);
                }
            }
        }
    }
    for root in roots.iter().skip(1) {
        add(
            IssueCode::Disconnected,
            Severity::Warning,
            Some(root),
            vec![("components", roots.len().to_string())],
        );
    }

    for node in nodes {
        // The agent chosen to resolve a join's conflicts has to exist too.
        if let Some(id) = crate::run::conflict_agent(node) {
            let severity = match profiles_by_id.get(id) {
                None => Some(Severity::Error),
                Some(profile) => (!profile.enabled).then_some(Severity::Warning),
            };
            if let Some(severity) = severity {
                let params = vec![("profile", id.to_owned())];
                add(IssueCode::MissingProfile, severity, Some(&node.id), params);
            }
            let cannot_write = profiles_by_id.get(id).is_some_and(|profile| {
                let files = &profile.permissions.filesystem;
                !files.write && !files.delete
            });
            if cannot_write {
                let params = vec![("rule", "conflict_agent_files".to_owned())];
                add(
                    IssueCode::WillNotStart,
                    Severity::Warning,
                    Some(&node.id),
                    params,
                );
            }
        }
        // The agent a source control step's instructions are for.
        if crate::run::step_has_instructions(node) {
            match node.profile_id.as_deref() {
                // A step saved with a text and no writer publishes without one.
                None => add(
                    IssueCode::MissingProfile,
                    Severity::Warning,
                    Some(&node.id),
                    vec![("writer", String::new())],
                ),
                Some(id) => {
                    let severity = match profiles_by_id.get(id) {
                        None => Some(Severity::Error),
                        Some(profile) => (!profile.enabled).then_some(Severity::Warning),
                    };
                    if let Some(severity) = severity {
                        let params = vec![("profile", id.to_owned())];
                        add(IssueCode::MissingProfile, severity, Some(&node.id), params);
                    }
                }
            }
        }
        let profile = node
            .profile_id
            .as_deref()
            .filter(|_| node.kind == NodeKind::Agent)
            .and_then(|id| profiles_by_id.get(id).copied());

        if node.kind == NodeKind::Agent {
            match profile {
                None => add(
                    IssueCode::MissingProfile,
                    Severity::Error,
                    Some(&node.id),
                    vec![("profile", node.profile_id.clone().unwrap_or_default())],
                ),
                Some(profile) => {
                    if !profile.enabled {
                        add(
                            IssueCode::MissingProfile,
                            Severity::Warning,
                            Some(&node.id),
                            vec![("profile", profile.id.clone())],
                        );
                    }
                }
            }
            if node.spawn.policy == SpawnPolicy::PerPlanItem {
                let has_fanout = ancestors_of(&node.id)
                    .into_iter()
                    .any(|ancestor| by_id[ancestor].kind == NodeKind::DynamicFanout);
                if !has_fanout {
                    add(
                        IssueCode::PerItemWithoutFanout,
                        Severity::Warning,
                        Some(&node.id),
                        vec![],
                    );
                }
            }
        }

        if node.kind == NodeKind::Condition {
            let cond = &node.config.condition;
            let ancestors = ancestors_of(&node.id);
            let mut condition_invalid = cond.branches.len() < 2;
            let mut seen_when: HashSet<&str> = HashSet::new();
            for branch in &cond.branches {
                let label = branch.label.trim();
                let when = branch.when.trim();
                let label_ok = !label.is_empty()
                    && label.chars().count() <= 64
                    && !branch.label.chars().any(char::is_control);
                let when_ok = !when.is_empty()
                    && when == branch.when
                    && when.chars().count() <= 64
                    && !when.chars().any(char::is_control)
                    && seen_when.insert(when);
                let rule_ok = match (cond.mode, cond.rule) {
                    (ConditionMode::Rule, ConditionRule::ReviewApproved) => {
                        matches!(when, "approved" | "changes_requested")
                    }
                    (ConditionMode::Rule, ConditionRule::ChecksPassed) => {
                        matches!(when, "passed" | "failed")
                    }
                    _ => true,
                };
                if !label_ok || !when_ok || !rule_ok {
                    condition_invalid = true;
                }
                if !branch.target.is_empty() {
                    if branch.target == node.id {
                        condition_invalid = true;
                    } else if let Some(target_node) = by_id.get(branch.target.as_str()) {
                        if ancestors.contains(branch.target.as_str()) {
                            let max = branch.max_loops.unwrap_or(0);
                            if max < 1 || max > settings.max_rework_loops {
                                add(
                                    IssueCode::ReworkUnbounded,
                                    Severity::Error,
                                    Some(&node.id),
                                    vec![
                                        ("from", node.id.clone()),
                                        ("to", branch.target.clone()),
                                        ("max_loops", max.to_string()),
                                        ("limit", settings.max_rework_loops.to_string()),
                                    ],
                                );
                            }
                        } else if !target_node.depends_on.iter().any(|d| d == &node.id) {
                            condition_invalid = true;
                        }
                    } else {
                        condition_invalid = true;
                    }
                }
            }
            if cond.mode == ConditionMode::AgentDecision {
                if cond.criteria.chars().count() > 2000 {
                    condition_invalid = true;
                }
                if let Some(pid) = node.profile_id.as_deref() {
                    match profiles_by_id.get(pid).copied() {
                        None => add(
                            IssueCode::MissingProfile,
                            Severity::Error,
                            Some(&node.id),
                            vec![("profile", pid.to_owned())],
                        ),
                        Some(profile) if !profile.enabled => add(
                            IssueCode::MissingProfile,
                            Severity::Warning,
                            Some(&node.id),
                            vec![("profile", profile.id.clone())],
                        ),
                        Some(_) => {}
                    }
                }
            }
            if cond.mode == ConditionMode::Rule && cond.rule == ConditionRule::Expression {
                let expr = cond.expression.trim();
                if expr.is_empty() || crate::run::expr::validate_expr(expr).is_err() {
                    add(
                        IssueCode::InvalidCondition,
                        Severity::Error,
                        Some(&node.id),
                        vec![("field", "expression".to_owned())],
                    );
                } else if let Some(asked) = Comparison::parse(expr) {
                    let ordered = matches!(asked.test, Test::Greater | Test::Less);
                    let severity = if ordered && asked.value.trim().parse::<f64>().is_err() {
                        Some(Severity::Error)
                    } else if asked.test.takes_value() && asked.value.trim().is_empty() {
                        // Valid, but almost always a value still to be typed.
                        Some(Severity::Warning)
                    } else {
                        None
                    };
                    if let Some(severity) = severity {
                        let field = if ordered { "number_value" } else { "value" };
                        add(
                            IssueCode::InvalidCondition,
                            severity,
                            Some(&node.id),
                            vec![("field", field.to_owned())],
                        );
                    }
                }
            }
            if condition_invalid {
                add(
                    IssueCode::InvalidCondition,
                    Severity::Error,
                    Some(&node.id),
                    vec![],
                );
            }
        }

        // Validate new node configurations so invalid paths/expressions fail in the editor,
        // never silently waiting until runtime.
        let mut config_error: Option<&str> = None;
        let check_tpl =
            |text: &str| !text.contains("{{") || crate::run::expr::validate_template(text).is_ok();
        match node.kind {
            NodeKind::Agent => {
                if !check_tpl(&node.config.prompt_template) {
                    config_error = Some("prompt_template");
                }
            }
            NodeKind::File => {
                let path = node.config.file.path.trim();
                match node.config.file.op {
                    FileOp::Read | FileOp::Write => {
                        if path.is_empty() {
                            config_error = Some("path");
                        } else if path.contains("{{") {
                            if !check_tpl(path) {
                                config_error = Some("path");
                            }
                        } else if !crate::run::workspace::is_safe_rel_path(path) {
                            config_error = Some("path");
                        }
                    }
                    FileOp::List => {
                        if !path.is_empty() {
                            if path.contains("{{") {
                                if !check_tpl(path) {
                                    config_error = Some("path");
                                }
                            } else if !crate::run::workspace::is_safe_rel_path(path) {
                                config_error = Some("path");
                            }
                        }
                    }
                }
                if config_error.is_none()
                    && node.config.file.op == FileOp::Write
                    && !check_tpl(&node.config.file.content_template)
                {
                    config_error = Some("content_template");
                }
            }
            NodeKind::Transform => {
                let tr = &node.config.transform;
                if tr.op == TransformOp::Template {
                    if !check_tpl(&tr.template) {
                        config_error = Some("template");
                    }
                } else if tr.input_expr.trim().is_empty()
                    || crate::run::expr::validate_expr(&tr.input_expr).is_err()
                {
                    config_error = Some("input_expr");
                }
            }
            NodeKind::Loop => {
                let lp = &node.config.loop_cfg;
                if !(1..=500).contains(&lp.max_iterations) {
                    config_error = Some("max_iterations");
                } else if lp.items_expr.trim().is_empty()
                    || crate::run::expr::validate_expr(&lp.items_expr).is_err()
                {
                    config_error = Some("items_expr");
                }
            }
            NodeKind::Command => {
                let cmd = &node.config.command;
                let program = cmd.program.trim();
                if program.is_empty()
                    || program.chars().any(char::is_control)
                    || !check_tpl(program)
                {
                    config_error = Some("program");
                } else if cmd.args.iter().any(|arg| !check_tpl(arg)) {
                    config_error = Some("args");
                } else if !cmd.cwd.trim().is_empty() {
                    let cwd = cmd.cwd.trim();
                    if cwd.contains("{{") {
                        if !check_tpl(cwd) {
                            config_error = Some("cwd");
                        }
                    } else if !crate::run::workspace::is_safe_rel_path(cwd) {
                        config_error = Some("cwd");
                    }
                }
            }
            NodeKind::HttpRequest => {
                let http = &node.config.http;
                if http.destination_id.trim().is_empty() {
                    config_error = Some("destination");
                } else if !check_tpl(&http.path) || !check_tpl(&http.body_template) {
                    config_error = Some("http");
                } else if http.headers.values().any(|v| !check_tpl(v)) {
                    config_error = Some("headers");
                }
            }
            NodeKind::GitHub => {
                use crate::model::GitHubOp;
                let gh = &node.config.github;
                if !check_tpl(&gh.number)
                    || !check_tpl(&gh.title_template)
                    || !check_tpl(&gh.body_template)
                    || !check_tpl(&gh.branch)
                {
                    config_error = Some("github");
                } else if gh.op == GitHubOp::CreateBranch {
                    let b = gh.branch.trim();
                    if b.is_empty() || (!b.contains("{{") && !crate::run::git::is_safe_branch(b)) {
                        config_error = Some("branch");
                    }
                } else if matches!(
                    gh.op,
                    GitHubOp::GetIssue
                        | GitHubOp::UpdateIssue
                        | GitHubOp::AddComment
                        | GitHubOp::MergePr
                ) && gh.number.trim().is_empty()
                {
                    config_error = Some("number");
                }
            }
            NodeKind::DiscordWebhook => {
                let dc = &node.config.discord;
                if dc.destination_id.trim().is_empty() {
                    config_error = Some("destination");
                } else if dc.message_template.trim().is_empty() || !check_tpl(&dc.message_template)
                {
                    config_error = Some("message_template");
                }
            }
            _ => {}
        }
        if let Some(field) = config_error {
            add(
                IssueCode::InvalidNodeConfig,
                Severity::Error,
                Some(&node.id),
                vec![("field", field.to_owned())],
            );
        }

        let spawn = &node.spawn;
        let profile_limit = profile.map_or(0, |p| p.limits.max_instances);
        if spawn.min_instances < 1
            || spawn.max_instances < spawn.min_instances
            || spawn.concurrency_cap < 1
            || (node.kind == NodeKind::Agent
                && profile.is_some()
                && spawn.max_instances > profile_limit)
        {
            add(
                IssueCode::InvalidSpawn,
                Severity::Error,
                Some(&node.id),
                vec![
                    ("min", spawn.min_instances.to_string()),
                    ("max", spawn.max_instances.to_string()),
                    ("limit", profile_limit.to_string()),
                ],
            );
        }
    }

    let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    // What a run checks before it starts, once nothing else is wrong.
    if !has_errors(&issues) {
        if let Err(refusal) = dynamic::check(nodes, profiles) {
            issues.push(FlowIssue {
                code: IssueCode::WillNotStart,
                severity: Severity::Warning,
                node_id: Some(refusal.node),
                params: vec![("rule", refusal.rule.to_owned())],
            });
        }
        for perm in agent::check_flow_permissions(nodes, profiles, policy) {
            let mut params = vec![
                ("agent", perm.agent_name),
                ("provider", perm.provider),
                ("reason", perm.reason.to_owned()),
            ];
            if perm.conflict_resolver {
                params.push(("conflict", "true".to_owned()));
            }
            issues.push(FlowIssue {
                code: IssueCode::PermissionNotEnforceable,
                severity: Severity::Warning,
                node_id: Some(perm.node_id),
                params,
            });
        }
    }

    sorted(issues, &ids)
}

fn sorted(mut issues: Vec<FlowIssue>, ids: &[&str]) -> Vec<FlowIssue> {
    let position = |issue: &FlowIssue| match &issue.node_id {
        None => -1,
        Some(id) => ids
            .iter()
            .position(|n| n == id)
            .map_or(ids.len() as i64, |p| p as i64),
    };
    issues.sort_by_key(|i| (i.severity == Severity::Warning, position(i)));
    issues
}

#[cfg(test)]
mod publish_tests;
mod task_picker;

#[cfg(test)]
mod tests;
