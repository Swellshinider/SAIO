//! Guided threads: a chat thread that follows a workflow's stages in order, run by the same
//! chat agent in its own session, with a human approval stage as an inline gate. This module is
//! pure: it only decides what the stages are and what comes after a finished one. The thread
//! supervisor owns the state changes and the turns.

use super::session::{default_redactor, sanitize_multiline};
use super::thread::MAX_SESSION_INSTRUCTION_CHARS;
use crate::model::*;

/// Why a workflow does not qualify to guide a conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideEligibility {
    Empty,
    HasReworkEdges,
    UnsupportedNodeKind,
    NotLinearChain,
    StartsWithGate,
    MissingAgentProfile,
}

impl GuideEligibility {
    #[cfg(test)]
    pub const ALL: [Self; 6] = [
        Self::Empty,
        Self::HasReworkEdges,
        Self::UnsupportedNodeKind,
        Self::NotLinearChain,
        Self::StartsWithGate,
        Self::MissingAgentProfile,
    ];

    /// Catalog key suffix under `workflows.guided.reason.<key>`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::HasReworkEdges => "rework_edges",
            Self::UnsupportedNodeKind => "node_kind",
            Self::NotLinearChain => "not_linear",
            Self::StartsWithGate => "starts_with_gate",
            Self::MissingAgentProfile => "missing_profile",
        }
    }
}

/// Checks whether a workflow's nodes and rework edges form a guided workflow, returning either
/// its ordered stages or the specific reason it is orchestrated-only.
pub fn check_guided_input(
    nodes: &[FlowNode],
    rework_edges: &[ReworkEdge],
    agents: &[AgentProfile],
) -> Result<Vec<GuideStage>, GuideEligibility> {
    if nodes.is_empty() {
        return Err(GuideEligibility::Empty);
    }
    if !rework_edges.is_empty() {
        return Err(GuideEligibility::HasReworkEdges);
    }
    let is_node = |n: &FlowNode| matches!(n.kind, NodeKind::Agent | NodeKind::HumanApproval);
    if !nodes.iter().all(is_node) {
        return Err(GuideEligibility::UnsupportedNodeKind);
    }
    let mut roots = nodes.iter().filter(|n| n.depends_on.is_empty());
    let (Some(mut current), None) = (roots.next(), roots.next()) else {
        return Err(GuideEligibility::NotLinearChain);
    };
    if current.kind != NodeKind::Agent {
        return Err(GuideEligibility::StartsWithGate);
    }
    let mut chain = vec![current];
    // Bounded by the node count, so a repeated id cannot loop forever.
    while chain.len() < nodes.len() {
        let mut next = nodes
            .iter()
            .filter(|n| n.depends_on.len() == 1 && n.depends_on[0] == current.id);
        let (Some(n), None) = (next.next(), next.next()) else {
            return Err(GuideEligibility::NotLinearChain);
        };
        chain.push(n);
        current = n;
    }
    // A leftover node would hang off a fork or a cycle; a chain uses every node once.
    if nodes
        .iter()
        .any(|n| !chain.iter().any(|c| std::ptr::eq(*c, n)))
    {
        return Err(GuideEligibility::NotLinearChain);
    }
    chain
        .into_iter()
        .map(|n| {
            let gate = n.kind == NodeKind::HumanApproval;
            let brief = n.config.brief.trim();
            let prompt = if !brief.is_empty() {
                brief.to_owned()
            } else if gate {
                String::new()
            } else {
                let profile = agents
                    .iter()
                    .find(|a| Some(&a.id) == n.profile_id.as_ref())
                    .ok_or(GuideEligibility::MissingAgentProfile)?;
                let custom = profile.instructions.custom.as_deref().unwrap_or("").trim();
                format!("Role: {}\n{custom}", profile.role)
                    .trim()
                    .to_owned()
            };
            Ok(GuideStage {
                node_id: n.id.clone(),
                title: title(&n.id),
                gate,
                prompt,
            })
        })
        .collect()
}

/// The stages of `flow`, in order, or `flow_not_guided` when the flow is not a guided one.
///
/// A guided flow has at least one node, only `Agent` and `HumanApproval` nodes, one straight
/// chain (the first node depends on nothing, every other node on exactly the one before it),
/// an agent as the first node, and no rework edges. The stage prompt is the node's `brief`, or
/// else its agent's role and custom instructions, as plain text.
pub fn guided_stages(
    flow: &WorkflowDefinition,
    agents: &[AgentProfile],
) -> Result<Vec<GuideStage>, &'static str> {
    check_guided_input(&flow.nodes, &flow.rework_edges, agents).map_err(|_| "flow_not_guided")
}

/// "approve_plan" as "Approve plan".
fn title(id: &str) -> String {
    let spaced = id.replace(['_', '-'], " ");
    let mut chars = spaced.trim().chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The message that starts stage `index` (zero-based) of `total`: a header and the stage prompt,
/// sanitized and capped like the other text a session is given.
pub fn stage_prompt(stage: &GuideStage, index: usize, total: usize) -> String {
    let text = format!(
        "Stage {}/{total}: {}\n\n{}",
        index + 1,
        stage.title,
        stage.prompt
    );
    sanitize_multiline(
        &default_redactor(),
        text.trim(),
        MAX_SESSION_INSTRUCTION_CHARS,
    )
}

/// What the supervisor does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Start the agent stage at this index.
    Dispatch(usize),
    /// Stop at the gate stage at this index and wait for the operator.
    Gate(usize),
    /// Stop and wait: the stage failed or was interrupted, or the operator queued a message.
    Pause,
    /// There is no stage left.
    Done,
}

/// What follows the stage at `guide.current`, once its turn has ended.
///
/// - A turn that did not end cleanly (`clean_turn` false) pauses the guide.
/// - A clean turn with queued operator messages (`queue_empty` false) pauses too, so the
///   operator's message runs first; the caller moves `current` on to the next stage.
/// - Otherwise the next stage is `Done` when there is none, a `Gate` when it is a human
///   approval, and a `Dispatch` when it is an agent stage.
pub fn next(guide: &ThreadGuide, clean_turn: bool, queue_empty: bool) -> Step {
    if !clean_turn || !queue_empty {
        return Step::Pause;
    }
    let i = guide.current + 1;
    match guide.stages.get(i) {
        None => Step::Done,
        Some(stage) if stage.gate => Step::Gate(i),
        Some(_) => Step::Dispatch(i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::defaults;
    use crate::store::tests::memory;

    fn agent(id: &str, role: &str, custom: Option<&str>) -> AgentProfile {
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
                custom: custom.map(str::to_owned),
            },
            permissions: AgentPermissions::read_only(),
            limits: AgentLimits::default(),
            output_schema: String::new(),
            skill_ids: vec![],
            excluded_skill_ids: vec![],
            instruction_ids: Default::default(),
            excluded_instruction_ids: Default::default(),
            updated_at: String::new(),
            versions: vec![],
        }
    }

    fn node(id: &str, kind: NodeKind, deps: &[&str]) -> FlowNode {
        let mut node = FlowNode::new(id, kind);
        node.profile_id = (kind == NodeKind::Agent).then(|| "a".to_owned());
        node.depends_on = deps.iter().map(|d| (*d).to_owned()).collect();
        node
    }

    fn flow(nodes: Vec<FlowNode>) -> WorkflowDefinition {
        WorkflowDefinition {
            id: "f".into(),
            name: "F".into(),
            description: String::new(),
            version: 1,
            nodes,
            rework_edges: vec![],
            settings: FlowSettings::default(),
            updated_at: String::new(),
            versions: vec![],
            layout: Default::default(),
        }
    }

    fn stages(nodes: Vec<FlowNode>) -> Result<Vec<GuideStage>, &'static str> {
        guided_stages(&flow(nodes), &[agent("a", "worker", Some("Be brief."))])
    }

    #[test]
    fn a_straight_chain_is_ordered_by_dependency() {
        let got = stages(vec![
            node("review", NodeKind::Agent, &["approve_plan"]),
            node("plan", NodeKind::Agent, &[]),
            node("approve_plan", NodeKind::HumanApproval, &["plan"]),
        ])
        .unwrap();
        let ids: Vec<_> = got.iter().map(|s| s.node_id.as_str()).collect();
        assert_eq!(ids, ["plan", "approve_plan", "review"]);
        assert_eq!(
            got.iter().map(|s| s.gate).collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(got[1].title, "Approve plan");
    }

    #[test]
    fn every_other_shape_is_refused() {
        let bad: Vec<Vec<FlowNode>> = vec![
            vec![],
            // First node is a gate.
            vec![node("g", NodeKind::HumanApproval, &[])],
            // Not an agent or approval.
            vec![
                node("a", NodeKind::Agent, &[]),
                node("t", NodeKind::TestPipeline, &["a"]),
            ],
            // Two roots.
            vec![
                node("a", NodeKind::Agent, &[]),
                node("b", NodeKind::Agent, &[]),
            ],
            // A fork.
            vec![
                node("a", NodeKind::Agent, &[]),
                node("b", NodeKind::Agent, &["a"]),
                node("c", NodeKind::Agent, &["a"]),
            ],
            // A join (two dependencies).
            vec![
                node("a", NodeKind::Agent, &[]),
                node("b", NodeKind::Agent, &["a"]),
                node("c", NodeKind::Agent, &["a", "b"]),
            ],
            // A node that hangs off nothing in the chain.
            vec![
                node("a", NodeKind::Agent, &[]),
                node("b", NodeKind::Agent, &["a"]),
                node("c", NodeKind::Agent, &["ghost"]),
            ],
            // A node that depends on itself.
            vec![
                node("a", NodeKind::Agent, &[]),
                node("b", NodeKind::Agent, &["b"]),
            ],
        ];
        for nodes in bad {
            assert_eq!(stages(nodes.clone()), Err("flow_not_guided"), "{nodes:?}");
        }

        let mut looped = flow(vec![
            node("a", NodeKind::Agent, &[]),
            node("b", NodeKind::Agent, &["a"]),
        ]);
        looped.rework_edges = vec![ReworkEdge {
            from: "b".into(),
            to: "a".into(),
            max_loops: 1,
        }];
        assert_eq!(guided_stages(&looped, &[]), Err("flow_not_guided"));
    }

    #[test]
    fn the_prompt_is_the_brief_or_else_the_role_and_instructions() {
        let mut with_brief = node("a", NodeKind::Agent, &[]);
        with_brief.config.brief = "  Do the thing.  ".into();
        let mut gate = node("g", NodeKind::HumanApproval, &["a"]);
        gate.config.brief = "Check it.".into();
        let got = stages(vec![with_brief, gate, node("c", NodeKind::Agent, &["g"])]).unwrap();
        assert_eq!(got[0].prompt, "Do the thing.");
        assert_eq!(got[1].prompt, "Check it.");
        assert_eq!(got[2].prompt, "Role: worker\nBe brief.");

        // Without a brief the agent must exist.
        let flow = flow(vec![node("a", NodeKind::Agent, &[])]);
        assert_eq!(guided_stages(&flow, &[]), Err("flow_not_guided"));
    }

    #[test]
    fn the_stage_prompt_has_a_header_and_is_capped() {
        let stage = GuideStage {
            node_id: "plan".into(),
            title: "Plan".into(),
            gate: false,
            prompt: "Write the plan.".into(),
        };
        assert_eq!(
            stage_prompt(&stage, 0, 3),
            "Stage 1/3: Plan\n\nWrite the plan."
        );
        let long = GuideStage {
            prompt: "x".repeat(MAX_SESSION_INSTRUCTION_CHARS * 2),
            ..stage
        };
        assert_eq!(
            stage_prompt(&long, 1, 3).chars().count(),
            MAX_SESSION_INSTRUCTION_CHARS
        );
    }

    fn guide(gates: &[bool], current: usize) -> ThreadGuide {
        ThreadGuide {
            flow_id: "f".into(),
            flow_name: "F".into(),
            stages: gates
                .iter()
                .map(|gate| GuideStage {
                    node_id: "n".into(),
                    title: "T".into(),
                    gate: *gate,
                    prompt: String::new(),
                })
                .collect(),
            current,
            status: GuideStatus::Running,
            stage_turn: None,
            revision: None,
            item_id: None,
        }
    }

    #[test]
    fn a_guide_without_revision_feedback_loads_with_no_pending_revision() {
        let mut stored = serde_json::to_value(guide(&[false, true], 1)).unwrap();
        stored.as_object_mut().unwrap().remove("revision");
        let decoded: ThreadGuide = serde_json::from_value(stored).unwrap();
        assert!(decoded.revision.is_none());
    }

    #[test]
    fn next_follows_the_contract() {
        let g = guide(&[false, true, false], 0);
        assert_eq!(next(&g, false, true), Step::Pause);
        assert_eq!(next(&g, true, false), Step::Pause);
        assert_eq!(next(&g, true, true), Step::Gate(1));
        let g = guide(&[false, true, false], 1);
        assert_eq!(next(&g, true, true), Step::Dispatch(2));
        let g = guide(&[false, true, false], 2);
        assert_eq!(next(&g, true, true), Step::Done);
        assert_eq!(next(&g, false, false), Step::Pause);
    }

    #[test]
    fn the_seeded_guided_flow_is_guided() {
        let store = memory();
        defaults::seed(&store).unwrap();
        let (flows, agents) = (store.flows().unwrap(), store.agents().unwrap());
        let guided = flows.iter().find(|f| f.name.starts_with("Guided")).unwrap();
        let got = guided_stages(guided, &agents).unwrap();
        let ids: Vec<_> = got.iter().map(|s| s.node_id.as_str()).collect();
        assert_eq!(ids, ["plan", "approve_plan", "build", "review"]);
        assert!(got.iter().all(|s| s.gate || !s.prompt.is_empty()));
        // The first flow has a fan-out and a rework edge, so it is not guided.
        assert_eq!(guided_stages(&flows[0], &agents), Err("flow_not_guided"));
        assert_eq!(
            check_guided_input(&flows[0].nodes, &flows[0].rework_edges, &agents),
            Err(GuideEligibility::HasReworkEdges)
        );
    }

    #[test]
    fn check_guided_input_reports_each_specific_ineligibility_reason() {
        let agents = [agent("a", "worker", Some("Be brief."))];
        assert_eq!(
            check_guided_input(&[], &[], &agents),
            Err(GuideEligibility::Empty)
        );
        assert_eq!(
            check_guided_input(
                &[
                    node("a", NodeKind::Agent, &[]),
                    node("b", NodeKind::Agent, &["a"])
                ],
                &[ReworkEdge {
                    from: "b".into(),
                    to: "a".into(),
                    max_loops: 1,
                }],
                &agents,
            ),
            Err(GuideEligibility::HasReworkEdges)
        );
        assert_eq!(
            check_guided_input(
                &[
                    node("a", NodeKind::Agent, &[]),
                    node("t", NodeKind::TestPipeline, &["a"]),
                ],
                &[],
                &agents,
            ),
            Err(GuideEligibility::UnsupportedNodeKind)
        );
        assert_eq!(
            check_guided_input(&[node("g", NodeKind::HumanApproval, &[])], &[], &agents),
            Err(GuideEligibility::StartsWithGate)
        );
        assert_eq!(
            check_guided_input(
                &[
                    node("a", NodeKind::Agent, &[]),
                    node("b", NodeKind::Agent, &["a"]),
                    node("c", NodeKind::Agent, &["a"]),
                ],
                &[],
                &agents,
            ),
            Err(GuideEligibility::NotLinearChain)
        );
        assert_eq!(
            check_guided_input(&[node("a", NodeKind::Agent, &[])], &[], &[]),
            Err(GuideEligibility::MissingAgentProfile)
        );
    }
}
