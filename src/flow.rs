//! Workflow definition validation. Pure: it never touches storage and never
//! returns prose. The UI translates `FlowIssue::code` under `flow.issue.<code>`.

use std::collections::{HashMap, HashSet};

use crate::model::{
    AgentProfile, ConditionMode, ConditionRule, FileOp, FlowInput, NodeKind, SpawnPolicy,
    TransformOp,
};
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
    EmptyFlow,
}

impl IssueCode {
    #[cfg(test)]
    pub const ALL: [IssueCode; 17] = [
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

/// Errors first, then warnings, then node order.
pub fn validate(flow: &FlowInput, profiles: &[AgentProfile]) -> Vec<FlowIssue> {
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
    if !has_errors(&issues)
        && let Err(refusal) = dynamic::check(nodes, profiles)
    {
        issues.push(FlowIssue {
            code: IssueCode::WillNotStart,
            severity: Severity::Warning,
            node_id: Some(refusal.node),
            params: vec![("rule", refusal.rule.to_owned())],
        });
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
mod tests {
    use super::*;
    use crate::model::*;

    fn profile(id: &str, role: &str, write: bool) -> AgentProfile {
        let mut permissions = AgentPermissions::read_only();
        permissions.filesystem.write = write;
        AgentProfile {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            role: role.into(),
            version: 1,
            enabled: true,
            model_policy: ModelPolicy {
                provider: "claude-code".into(),
                model: "sonnet".into(),
                effort: crate::model::ReasoningEffort::Default,
                fallbacks: vec![],
            },
            instructions: Instructions {
                preset: role.into(),
                custom: None,
            },
            permissions,
            limits: AgentLimits::default(),
            output_schema: "WorkerReport.v1".into(),
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            instruction_ids: vec![],
            excluded_instruction_ids: vec![],
            updated_at: String::new(),
            versions: vec![],
        }
    }

    fn agent(id: &str, profile: &str, deps: &[&str]) -> FlowNode {
        let mut node = FlowNode::new(id, NodeKind::Agent);
        node.profile_id = Some(profile.into());
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        node
    }

    fn flow(nodes: Vec<FlowNode>, rework_edges: Vec<ReworkEdge>) -> FlowInput {
        FlowInput {
            name: "f".into(),
            description: String::new(),
            nodes,
            rework_edges,
            settings: FlowSettings::default(),
        }
    }

    fn codes(issues: &[FlowIssue]) -> Vec<IssueCode> {
        issues.iter().map(|i| i.code).collect()
    }

    #[test]
    fn empty_flow_is_an_error() {
        assert_eq!(
            codes(&validate(&flow(vec![], vec![]), &[])),
            vec![IssueCode::EmptyFlow]
        );
    }

    #[test]
    fn a_clean_flow_has_no_errors() {
        let profiles = [profile("m", "manager", false)];
        let issues = validate(
            &flow(vec![agent("a", "m", &[]), agent("b", "m", &["a"])], vec![]),
            &profiles,
        );
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn cycles_and_missing_terminal_are_reported() {
        let profiles = [profile("m", "manager", false)];
        let issues = validate(
            &flow(
                vec![agent("a", "m", &["b"]), agent("b", "m", &["a"])],
                vec![],
            ),
            &profiles,
        );
        assert!(codes(&issues).contains(&IssueCode::Cycle));
        assert!(codes(&issues).contains(&IssueCode::NoTerminal));
        assert!(has_errors(&issues));
    }

    #[test]
    fn rework_must_point_at_an_ancestor_within_bounds() {
        let profiles = [profile("m", "manager", false)];
        let nodes = vec![agent("a", "m", &[]), agent("b", "m", &["a"])];
        let good = ReworkEdge {
            from: "b".into(),
            to: "a".into(),
            max_loops: 2,
        };
        assert!(
            !codes(&validate(&flow(nodes.clone(), vec![good]), &profiles))
                .contains(&IssueCode::ReworkUnbounded)
        );
        let forward = ReworkEdge {
            from: "a".into(),
            to: "b".into(),
            max_loops: 2,
        };
        let too_many = ReworkEdge {
            from: "b".into(),
            to: "a".into(),
            max_loops: 4,
        };
        for bad in [forward, too_many] {
            assert!(
                codes(&validate(&flow(nodes.clone(), vec![bad]), &profiles))
                    .contains(&IssueCode::ReworkUnbounded)
            );
        }
    }

    #[test]
    fn any_role_may_have_a_profile_that_writes() {
        let profiles = [profile("p", "planner", true)];
        let issues = validate(&flow(vec![agent("a", "p", &[])], vec![]), &profiles);
        assert!(!has_errors(&issues), "{issues:?}");
    }

    #[test]
    fn worker_works_without_planner_or_approval() {
        let profiles = [profile("w", "worker", true)];
        let standalone = validate(&flow(vec![agent("w", "w", &[])], vec![]), &profiles);
        assert!(standalone.is_empty(), "{standalone:?}");

        let route = condition(
            "route",
            ConditionMode::AgentDecision,
            ConditionRule::DecisionChoice,
            Some("w"),
            &[],
            vec![branch("A", "a", "a", None), branch("B", "b", "b", None)],
        );
        let routed = validate(
            &flow(
                vec![
                    route,
                    agent("a", "w", &["route"]),
                    agent("b", "w", &["route"]),
                ],
                vec![],
            ),
            &profiles,
        );
        assert!(routed.is_empty(), "{routed:?}");
    }

    #[test]
    fn per_plan_item_requires_upstream_fanout() {
        let mut worker_prof = profile("w", "worker", true);
        worker_prof.limits.max_instances = 4;
        let profiles = [worker_prof];

        let mut build = agent("build", "w", &[]);
        build.spawn = Spawn {
            policy: SpawnPolicy::PerPlanItem,
            min_instances: 1,
            max_instances: 4,
            concurrency_cap: 4,
        };
        let without_fanout = validate(&flow(vec![build.clone()], vec![]), &profiles);
        assert!(
            without_fanout
                .iter()
                .any(|i| i.code == IssueCode::PerItemWithoutFanout
                    && i.severity == Severity::Warning),
            "{without_fanout:?}"
        );

        let fanout = FlowNode::new("split", NodeKind::DynamicFanout);
        build.depends_on = vec!["split".into()];
        let with_fanout = validate(&flow(vec![fanout, build.clone()], vec![]), &profiles);
        assert!(
            !codes(&with_fanout).contains(&IssueCode::PerItemWithoutFanout),
            "{with_fanout:?}"
        );

        // PerItemWithoutFanout still warns when the profile is missing.
        build.depends_on.clear();
        build.profile_id = None;
        let missing_prof = validate(&flow(vec![build], vec![]), &profiles);
        assert!(
            missing_prof
                .iter()
                .any(|i| i.code == IssueCode::PerItemWithoutFanout
                    && i.severity == Severity::Warning),
            "{missing_prof:?}"
        );
    }

    #[test]
    fn unknown_profile_and_spawn_limits_are_errors() {
        let profiles = [profile("m", "manager", false)];
        let issues = validate(&flow(vec![agent("a", "ghost", &[])], vec![]), &profiles);
        assert!(codes(&issues).contains(&IssueCode::MissingProfile));

        let mut node = agent("a", "m", &[]);
        node.spawn.max_instances = 3; // profile allows 1
        assert!(
            codes(&validate(&flow(vec![node], vec![]), &profiles))
                .contains(&IssueCode::InvalidSpawn)
        );
    }

    #[test]
    fn stage_concurrency_is_bounded() {
        let mut profiles = [profile("m", "manager", false)];
        profiles[0].limits.max_instances = 8;
        let mut a = agent("a", "m", &[]);
        let mut b = agent("b", "m", &[]);
        a.spawn.max_instances = 5;
        b.spawn.max_instances = 5;
        let issues = validate(&flow(vec![a, b], vec![]), &profiles);
        assert!(codes(&issues).contains(&IssueCode::ConcurrencyExceeded));
    }

    #[test]
    fn invalid_settings_are_errors() {
        let mut f = flow(vec![FlowNode::new("j", NodeKind::Join)], vec![]);
        f.settings.max_rework_loops = 50;
        f.settings.max_concurrency = 40;
        assert!(validate(&f, &[]).is_empty(), "no upper bound of their own");
        f.settings.max_rework_loops = 0;
        f.settings.max_concurrency = 0;
        f.settings.budget_usd = Some(0.0);
        let issues = validate(&f, &[]);
        assert_eq!(
            issues
                .iter()
                .filter(|i| i.code == IssueCode::InvalidSettings)
                .count(),
            3
        );
    }

    fn branch(label: &str, when: &str, target: &str, max_loops: Option<u32>) -> ConditionBranch {
        ConditionBranch {
            label: label.into(),
            when: when.into(),
            target: target.into(),
            max_loops,
        }
    }

    fn condition(
        id: &str,
        mode: ConditionMode,
        rule: ConditionRule,
        profile_id: Option<&str>,
        deps: &[&str],
        branches: Vec<ConditionBranch>,
    ) -> FlowNode {
        let mut node = FlowNode::new(id, NodeKind::Condition);
        node.profile_id = profile_id.map(str::to_owned);
        node.depends_on = deps.iter().map(|d| d.to_string()).collect();
        node.config.condition = ConditionConfig {
            mode,
            rule,
            criteria: String::new(),
            expression: String::new(),
            branches,
        };
        node
    }

    #[test]
    fn a_loop_repeats_a_side_of_its_own() {
        let owner = |id: &str, target: &str, deps: &[&str]| {
            let mut node = FlowNode::new(id, NodeKind::Loop);
            node.depends_on = deps.iter().map(|d| d.to_string()).collect();
            node.config.loop_cfg.items_expr = "{{plan.items}}".into();
            node.config.loop_cfg.target_node = target.into();
            node
        };
        let profiles = [profile("m", "manager", false)];
        let codes = |nodes: Vec<FlowNode>| -> Vec<(IssueCode, Option<String>)> {
            validate(&flow(nodes, vec![]), &profiles)
                .into_iter()
                .map(|i| (i.code, i.node_id))
                .collect()
        };
        let plan = || agent("plan", "m", &[]);
        let each = || agent("each", "m", &["loop"]);
        let at = |code, id: &str| (code, Some(id.to_owned()));

        let good = vec![plan(), owner("loop", "each", &["plan"]), each()];
        assert_eq!(codes(good), []);
        let unlinked = vec![plan(), owner("loop", "", &["plan"]), each()];
        assert!(codes(unlinked).contains(&at(IssueCode::LoopNoTarget, "loop")));
        let nested = vec![
            plan(),
            owner("loop", "again", &["plan"]),
            owner("again", "each", &["loop"]),
            agent("each", "m", &["again"]),
        ];
        assert!(codes(nested).contains(&at(IssueCode::LoopNested, "again")));
        let shared = vec![
            plan(),
            owner("loop", "each", &["plan"]),
            each(),
            agent("after", "m", &["loop"]),
            agent("both", "m", &["each", "after"]),
        ];
        assert!(codes(shared).contains(&at(IssueCode::LoopShared, "both")));
        let mut back = flow(
            vec![plan(), owner("loop", "each", &["plan"]), each()],
            vec![],
        );
        back.rework_edges.push(ReworkEdge {
            from: "each".into(),
            to: "loop".into(),
            max_loops: 1,
        });
        let issues = validate(&back, &profiles);
        assert!(issues.iter().any(|i| i.code == IssueCode::LoopBack));
    }

    #[test]
    fn condition_validates_branches_targets_loop_bounds_and_profiles() {
        let mut disabled = profile("off", "orchestrator", false);
        disabled.enabled = false;
        let mut reviewer = profile("r", "reviewer", false);
        reviewer.output_schema = crate::run::report::REVIEW.into();
        let profiles = [profile("m", "manager", false), reviewer, disabled];

        // Valid rule condition with bounded ancestor rework loop and empty finish target.
        let valid_rule = vec![
            agent("build", "m", &[]),
            agent("review", "r", &["build"]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![
                    branch("Approved", "approved", "", None),
                    branch("Needs fixes", "changes_requested", "build", Some(2)),
                ],
            ),
        ];
        assert!(validate(&flow(valid_rule, vec![]), &profiles).is_empty());

        // Fewer than 2 branches -> InvalidCondition.
        let one_branch = vec![
            agent("review", "r", &[]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![branch("Approved", "approved", "", None)],
            ),
        ];
        assert!(
            codes(&validate(&flow(one_branch, vec![]), &profiles))
                .contains(&IssueCode::InvalidCondition)
        );

        // Wrong `when` value for ReviewApproved -> InvalidCondition.
        let bad_when = vec![
            agent("review", "r", &[]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![
                    branch("Passed", "passed", "", None),
                    branch("Failed", "failed", "", None),
                ],
            ),
        ];
        assert!(
            codes(&validate(&flow(bad_when, vec![]), &profiles))
                .contains(&IssueCode::InvalidCondition)
        );

        // Nonexistent target or self-target -> InvalidCondition.
        let ghost_target = vec![
            agent("review", "r", &[]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![
                    branch("Approved", "approved", "ghost", None),
                    branch("Needs fixes", "changes_requested", "check", None),
                ],
            ),
        ];
        assert!(
            codes(&validate(&flow(ghost_target, vec![]), &profiles))
                .contains(&IssueCode::InvalidCondition)
        );

        // Forward target missing `depends_on` -> InvalidCondition.
        let unlinked_forward = vec![
            agent("review", "r", &[]),
            condition(
                "check",
                ConditionMode::Rule,
                ConditionRule::ReviewApproved,
                None,
                &["review"],
                vec![
                    branch("Approved", "approved", "ship", None),
                    branch("Needs fixes", "changes_requested", "", None),
                ],
            ),
            agent("ship", "m", &["review"]), // does not depend on `check`
        ];
        assert!(
            codes(&validate(&flow(unlinked_forward, vec![]), &profiles))
                .contains(&IssueCode::InvalidCondition)
        );

        // Ancestor rework target without max_loops or exceeding max_rework_loops -> ReworkUnbounded.
        for bad_loops in [None, Some(0), Some(4)] {
            let bad_rework = vec![
                agent("build", "m", &[]),
                agent("review", "r", &["build"]),
                condition(
                    "check",
                    ConditionMode::Rule,
                    ConditionRule::ReviewApproved,
                    None,
                    &["review"],
                    vec![
                        branch("Approved", "approved", "", None),
                        branch("Needs fixes", "changes_requested", "build", bad_loops),
                    ],
                ),
            ];
            assert!(
                codes(&validate(&flow(bad_rework, vec![]), &profiles))
                    .contains(&IssueCode::ReworkUnbounded),
                "{bad_loops:?}"
            );
        }

        // AgentDecision profile checks: unknown -> Error, disabled -> Warning, criteria > 2000 -> Error.
        let mut route = condition(
            "route",
            ConditionMode::AgentDecision,
            ConditionRule::DecisionChoice,
            Some("ghost"),
            &[],
            vec![
                branch("A", "a", "node_a", None),
                branch("B", "b", "node_b", None),
            ],
        );
        let nodes_unknown = vec![
            route.clone(),
            agent("node_a", "m", &["route"]),
            agent("node_b", "m", &["route"]),
        ];
        let issues = validate(&flow(nodes_unknown, vec![]), &profiles);
        assert!(
            issues
                .iter()
                .any(|i| i.code == IssueCode::MissingProfile && i.severity == Severity::Error)
        );

        route.profile_id = Some("off".into());
        let nodes_disabled = vec![
            route.clone(),
            agent("node_a", "m", &["route"]),
            agent("node_b", "m", &["route"]),
        ];
        let issues = validate(&flow(nodes_disabled, vec![]), &profiles);
        assert!(
            issues
                .iter()
                .any(|i| i.code == IssueCode::MissingProfile && i.severity == Severity::Warning)
        );
        assert!(!has_errors(&issues));

        route.profile_id = Some("m".into());
        route.config.condition.criteria = "x".repeat(2001);
        let nodes_long = vec![
            route,
            agent("node_a", "m", &["route"]),
            agent("node_b", "m", &["route"]),
        ];
        assert!(
            codes(&validate(&flow(nodes_long, vec![]), &profiles))
                .contains(&IssueCode::InvalidCondition)
        );
    }

    #[test]
    fn condition_agent_counts_toward_stage_concurrency() {
        let mut profiles = [profile("m", "manager", false)];
        profiles[0].limits.max_instances = 6;
        let mut a = agent("a", "m", &[]);
        a.spawn.max_instances = 6;
        let route = condition(
            "route",
            ConditionMode::AgentDecision,
            ConditionRule::DecisionChoice,
            Some("m"),
            &[],
            vec![branch("A", "a", "", None), branch("B", "b", "", None)],
        );
        let issues = validate(&flow(vec![a, route], vec![]), &profiles);
        assert!(codes(&issues).contains(&IssueCode::ConcurrencyExceeded));
    }

    #[test]
    fn new_nodes_validate_empty_unsafe_paths_and_expressions() {
        let mut empty_file = FlowNode::new("f1", NodeKind::File);
        empty_file.config.file = FileNodeConfig {
            op: FileOp::Read,
            path: String::new(),
            format: FileFormat::Text,
            content_template: String::new(),
        };
        assert!(
            codes(&validate(&flow(vec![empty_file], vec![]), &[]))
                .contains(&IssueCode::InvalidNodeConfig)
        );

        let mut escape_file = FlowNode::new("f2", NodeKind::File);
        escape_file.config.file = FileNodeConfig {
            op: FileOp::Write,
            path: "../outside.txt".into(),
            format: FileFormat::Text,
            content_template: "hi".into(),
        };
        assert!(
            codes(&validate(&flow(vec![escape_file], vec![]), &[]))
                .contains(&IssueCode::InvalidNodeConfig)
        );

        let mut bad_loop = FlowNode::new("lp", NodeKind::Loop);
        bad_loop.config.loop_cfg.max_iterations = 0;
        bad_loop.config.loop_cfg.items_expr = "{{a.items}}".into();
        assert!(
            codes(&validate(&flow(vec![bad_loop], vec![]), &[]))
                .contains(&IssueCode::InvalidNodeConfig)
        );

        let mut bad_expr = condition(
            "expr_cond",
            ConditionMode::Rule,
            ConditionRule::Expression,
            None,
            &[],
            vec![
                branch("Yes", "true", "", None),
                branch("No", "false", "", None),
            ],
        );
        assert!(
            codes(&validate(&flow(vec![bad_expr.clone()], vec![]), &[]))
                .contains(&IssueCode::InvalidCondition)
        );

        // A comparison without its value is pointed out, and one that never works is refused.
        for (expr, severity) in [
            ("build.exit_code == \"\"", Some(Severity::Warning)),
            ("build.exit_code > \"many\"", Some(Severity::Error)),
            ("build.exit_code > 3", None),
            ("is_empty(build.stdout)", None),
        ] {
            bad_expr.config.condition.expression = expr.into();
            let issues = validate(&flow(vec![bad_expr.clone()], vec![]), &[]);
            let found = issues
                .iter()
                .find(|i| i.code == IssueCode::InvalidCondition)
                .map(|i| i.severity);
            assert_eq!(found, severity, "{expr}");
        }
    }

    #[test]
    fn a_saved_join_step_still_loads() {
        let node = FlowNode::new("join", NodeKind::Join);
        let saved = serde_json::to_string(&node).unwrap();
        assert!(saved.contains(r#""kind":"join""#), "{saved}");
        assert_eq!(serde_json::from_str::<FlowNode>(&saved).unwrap(), node);
    }
}
