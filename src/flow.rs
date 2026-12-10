//! Workflow definition validation. Pure: it never touches storage and never
//! returns prose. The UI translates `FlowIssue::code` under `flow.issue.<code>`.

use std::collections::{HashMap, HashSet};

use crate::model::{AgentProfile, FlowInput, NodeKind, READ_ONLY_ROLES};

/// Most agents a project lets run at the same time. A flow's own limit may be lower.
pub const PROJECT_CONCURRENCY_CAP: u32 = 8;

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
    /// Instances that can start in one stage exceed the flow limit or the project cap.
    ConcurrencyExceeded,
    /// A read-only role has a profile that can write, without a confirmed override.
    ReadOnlyViolation,
    /// The flow has more than one connected component.
    Disconnected,
    /// A worker is not preceded by a planner and a human approval gate.
    WorkerWithoutPlan,
    /// An agent node has no profile, an unknown profile, or a disabled one (warning).
    MissingProfile,
    /// Spawn counts are inconsistent or above the profile's limit.
    InvalidSpawn,
    /// Flow settings are out of range.
    InvalidSettings,
    EmptyFlow,
}

impl IssueCode {
    #[cfg(test)]
    pub const ALL: [IssueCode; 11] = [
        Self::Cycle,
        Self::NoTerminal,
        Self::ReworkUnbounded,
        Self::ConcurrencyExceeded,
        Self::ReadOnlyViolation,
        Self::Disconnected,
        Self::WorkerWithoutPlan,
        Self::MissingProfile,
        Self::InvalidSpawn,
        Self::InvalidSettings,
        Self::EmptyFlow,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Cycle => "cycle",
            Self::NoTerminal => "no_terminal",
            Self::ReworkUnbounded => "rework_unbounded",
            Self::ConcurrencyExceeded => "concurrency_exceeded",
            Self::ReadOnlyViolation => "read_only_violation",
            Self::Disconnected => "disconnected",
            Self::WorkerWithoutPlan => "worker_without_plan",
            Self::MissingProfile => "missing_profile",
            Self::InvalidSpawn => "invalid_spawn",
            Self::InvalidSettings => "invalid_settings",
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
    if !(1..=10).contains(&settings.max_rework_loops) {
        add(
            IssueCode::InvalidSettings,
            Severity::Error,
            None,
            vec![("field", "max_rework_loops".into())],
        );
    }
    if !(1..=PROJECT_CONCURRENCY_CAP).contains(&settings.max_concurrency) {
        add(
            IssueCode::InvalidSettings,
            Severity::Error,
            None,
            vec![("field", "max_concurrency".into())],
        );
    }
    if !settings.budget_usd.is_finite() || settings.budget_usd <= 0.0 {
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
    for node in nodes.iter().filter(|n| n.kind == NodeKind::Agent) {
        let s = stage(&node.id, &deps, &mut memo, &mut HashSet::new());
        match totals.iter_mut().find(|t| t.0 == s) {
            Some(total) => total.2 += node.spawn.max_instances,
            None => totals.push((s, &node.id, node.spawn.max_instances)),
        }
    }
    let limit = settings.max_concurrency.min(PROJECT_CONCURRENCY_CAP);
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
        let profile = node
            .profile_id
            .as_deref()
            .filter(|_| node.kind == NodeKind::Agent)
            .and_then(|id| profiles_by_id.get(id).copied());

        if let Some(profile) = profile
            && READ_ONLY_ROLES.contains(&profile.role.as_str())
            && !node.write_override
            && profile.permissions.can_write()
        {
            add(
                IssueCode::ReadOnlyViolation,
                Severity::Error,
                Some(&node.id),
                vec![
                    ("role", profile.role.clone()),
                    ("profile", profile.id.clone()),
                ],
            );
        }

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
                    if profile.role == "worker" {
                        let (mut planner, mut approval) = (false, false);
                        for ancestor in ancestors_of(&node.id) {
                            let a = by_id[ancestor];
                            approval |= a.kind == NodeKind::HumanApproval;
                            planner |= a.kind == NodeKind::Agent
                                && a.profile_id
                                    .as_deref()
                                    .and_then(|id| profiles_by_id.get(id))
                                    .is_some_and(|p| p.role == "planner");
                        }
                        if !planner || !approval {
                            let missing = match (planner, approval) {
                                (false, false) => "both",
                                (true, _) => "approval",
                                _ => "planner",
                            };
                            add(
                                IssueCode::WorkerWithoutPlan,
                                Severity::Warning,
                                Some(&node.id),
                                vec![("missing", missing.into())],
                            );
                        }
                    }
                }
            }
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
    fn read_only_roles_cannot_write_without_override() {
        let profiles = [profile("p", "planner", true)];
        let mut node = agent("a", "p", &[]);
        assert!(
            codes(&validate(&flow(vec![node.clone()], vec![]), &profiles))
                .contains(&IssueCode::ReadOnlyViolation)
        );
        node.write_override = true;
        assert!(
            !codes(&validate(&flow(vec![node], vec![]), &profiles))
                .contains(&IssueCode::ReadOnlyViolation)
        );
    }

    #[test]
    fn worker_needs_planner_and_approval() {
        let profiles = [profile("w", "worker", true), profile("p", "planner", false)];
        let issues = validate(&flow(vec![agent("w", "w", &[])], vec![]), &profiles);
        let warning = issues
            .iter()
            .find(|i| i.code == IssueCode::WorkerWithoutPlan)
            .unwrap();
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(warning.params, vec![("missing", "both".to_string())]);

        let mut gate = FlowNode::new("gate", NodeKind::HumanApproval);
        gate.depends_on = vec!["p".into()];
        let nodes = vec![agent("p", "p", &[]), gate, agent("w", "w", &["gate"])];
        assert!(
            !codes(&validate(&flow(nodes, vec![]), &profiles))
                .contains(&IssueCode::WorkerWithoutPlan)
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
        f.settings.max_rework_loops = 11;
        f.settings.max_concurrency = 0;
        f.settings.budget_usd = 0.0;
        let issues = validate(&f, &[]);
        assert_eq!(
            issues
                .iter()
                .filter(|i| i.code == IssueCode::InvalidSettings)
                .count(),
            3
        );
    }
}
