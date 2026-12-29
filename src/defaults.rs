//! First-install global defaults: starter roles, agents and workflow. They are plain
//! records: the operator edits, renames, disables or deletes them like any other.

use crate::error::Result;
use crate::model::*;
use crate::run::agent::Client;
use crate::run::report;
use crate::store::Store;

/// Starter roles seeded once when the app database is initialized.
pub const DEFAULT_ROLES: [(&str, &str); 6] = [
    (
        "planner",
        "Reads the task and splits it into independent plan items.",
    ),
    (
        "worker",
        "Implements changes for a task or plan item in an isolated worktree.",
    ),
    (
        "reviewer",
        "Reviews integrated changes against the task and acceptance criteria.",
    ),
    (
        "explorer",
        "Inspects the repository and summarizes architecture or relevant context.",
    ),
    (
        "orchestrator",
        "Coordinates decisions and routing across workflow stages.",
    ),
    (
        "test agent",
        "Writes and runs automated verification tests.",
    ),
];

/// The tools the Limits and tools screen offers to add: an id for the catalog keys
/// `policies.example.<id>.name` and `.description`, and the command.
pub const TOOL_EXAMPLES: [(&str, &str); 7] = [
    ("cargo_test", "cargo test"),
    ("cargo_clippy", "cargo clippy --all-targets -- -D warnings"),
    ("cargo_fmt", "cargo fmt --check"),
    ("git_status", "git status"),
    ("git_diff", "git diff"),
    ("pnpm_test", "pnpm test"),
    ("pnpm_lint", "pnpm lint"),
];

fn profile(
    name: &str,
    description: &str,
    role: &str,
    provider: &str,
    model: &str,
    custom: &str,
    schema: &str,
) -> AgentInput {
    AgentInput {
        name: name.into(),
        description: description.into(),
        role: role.into(),
        model_policy: ModelPolicy {
            provider: provider.into(),
            model: model.into(),
            effort: ReasoningEffort::Default,
            fallbacks: vec![],
        },
        instructions: Instructions {
            preset: role.into(),
            custom: Some(custom.into()),
        },
        permissions: AgentPermissions::read_only(),
        limits: AgentLimits::default(),
        output_schema: schema.into(),
        skill_ids: Vec::new(),
        excluded_skill_ids: Vec::new(),
        instruction_ids: Vec::new(),
        excluded_instruction_ids: Vec::new(),
    }
}

fn node(id: &str, kind: NodeKind, profile_id: Option<&str>, depends_on: &[&str]) -> FlowNode {
    FlowNode {
        profile_id: profile_id.map(str::to_owned),
        depends_on: depends_on.iter().map(|d| (*d).to_owned()).collect(),
        ..FlowNode::new(id, kind)
    }
}

fn find_agent(
    agents: &[AgentProfile],
    pred: impl Fn(&AgentProfile) -> bool,
) -> Option<&AgentProfile> {
    agents
        .iter()
        .find(|a| a.enabled && pred(a))
        .or_else(|| agents.iter().find(|a| pred(a)))
}

/// Starter template: plan -> approve_plan -> split_plan -> build (per plan item) -> integrate
/// -> review -> review_check (`Condition`, `ReviewApproved` with bounded rework loop to `build`).
pub fn template_plan_build_review(agents: &[AgentProfile]) -> FlowInput {
    let planner = find_agent(agents, |a| a.output_schema.trim() == report::PLAN)
        .or_else(|| find_agent(agents, |a| a.role.eq_ignore_ascii_case("planner")));
    let builder = find_agent(agents, |a| a.role.eq_ignore_ascii_case("worker"))
        .or_else(|| find_agent(agents, |a| a.output_schema.trim() == report::WORKER));
    let reviewer = find_agent(agents, |a| a.output_schema.trim() == report::REVIEW)
        .or_else(|| find_agent(agents, |a| a.role.eq_ignore_ascii_case("reviewer")));

    let max_builders = builder.map_or(4, |b| b.limits.max_instances.clamp(1, 4));
    let mut build = node(
        "build",
        NodeKind::Agent,
        builder.map(|a| a.id.as_str()),
        &["split_plan"],
    );
    build.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: max_builders,
        concurrency_cap: max_builders,
    };

    let mut review_check = node("review_check", NodeKind::Condition, None, &["review"]);
    review_check.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: "Approved".into(),
                when: "approved".into(),
                target: String::new(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Needs fixes".into(),
                when: "changes_requested".into(),
                target: "build".into(),
                max_loops: Some(2),
            },
        ],
    };

    FlowInput {
        name: "Plan, build, review".into(),
        description: "A planner splits the task, you approve the plan, builders work on the items \
                      in parallel, a reviewer checks the integrated branch, and a condition routes \
                      requested fixes back to build."
            .into(),
        nodes: vec![
            node("plan", NodeKind::Agent, planner.map(|a| a.id.as_str()), &[]),
            node("approve_plan", NodeKind::HumanApproval, None, &["plan"]),
            node(
                "split_plan",
                NodeKind::DynamicFanout,
                None,
                &["approve_plan"],
            ),
            build,
            node("integrate", NodeKind::Integration, None, &["build"]),
            node(
                "review",
                NodeKind::Agent,
                reviewer.map(|a| a.id.as_str()),
                &["integrate"],
            ),
            review_check,
        ],
        rework_edges: Vec::new(),
        settings: FlowSettings::default(),
    }
}

/// Starter template: `route` (`Condition` in `AgentDecision` mode) -> `agent_a` / `agent_b`.
pub fn template_conditional_routing(agents: &[AgentProfile]) -> FlowInput {
    let router = find_agent(agents, |a| a.role.eq_ignore_ascii_case("orchestrator"))
        .or_else(|| find_agent(agents, |a| a.output_schema.trim() == report::DECISION))
        .or_else(|| find_agent(agents, |a| a.role.eq_ignore_ascii_case("planner")))
        .or_else(|| find_agent(agents, |_| true));
    let worker_a = find_agent(agents, |a| a.role.eq_ignore_ascii_case("worker"))
        .or_else(|| find_agent(agents, |_| true));
    let worker_b = worker_a
        .and_then(|first| {
            find_agent(agents, |a| {
                a.id != first.id && a.role.eq_ignore_ascii_case("worker")
            })
        })
        .or(worker_a);

    let mut route = node(
        "route",
        NodeKind::Condition,
        router.map(|a| a.id.as_str()),
        &[],
    );
    route.config.condition = ConditionConfig {
        mode: ConditionMode::AgentDecision,
        rule: ConditionRule::DecisionChoice,
        criteria: "Inspect the task and pick the branch that best fits the work.".into(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: "Path A".into(),
                when: "path_a".into(),
                target: "agent_a".into(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Path B".into(),
                when: "path_b".into(),
                target: "agent_b".into(),
                max_loops: None,
            },
        ],
    };

    FlowInput {
        name: "Conditional routing".into(),
        description:
            "An AI condition inspects the task and routes work to the matching agent branch.".into(),
        nodes: vec![
            route,
            node(
                "agent_a",
                NodeKind::Agent,
                worker_a.map(|a| a.id.as_str()),
                &["route"],
            ),
            node(
                "agent_b",
                NodeKind::Agent,
                worker_b.map(|a| a.id.as_str()),
                &["route"],
            ),
        ],
        rework_edges: Vec::new(),
        settings: FlowSettings::default(),
    }
}

/// Autonomous PR + CI template: plan -> split_plan -> build (per plan item) -> integrate
/// -> open_pr (`PublishPr`) -> review -> review_check (`ReviewApproved`, rework loop to `build`)
/// -> ci_merge (`WaitCiAndMerge`, waits for CI, merges, syncs base branch)
/// -> ci_check (`ChecksPassed`, rework loop to `build`).
pub fn template_autonomous_pr_ci(agents: &[AgentProfile]) -> FlowInput {
    let planner = find_agent(agents, |a| a.output_schema.trim() == report::PLAN)
        .or_else(|| find_agent(agents, |a| a.role.eq_ignore_ascii_case("planner")));
    let builder = find_agent(agents, |a| a.role.eq_ignore_ascii_case("worker"))
        .or_else(|| find_agent(agents, |a| a.output_schema.trim() == report::WORKER));
    let reviewer = find_agent(agents, |a| a.output_schema.trim() == report::REVIEW)
        .or_else(|| find_agent(agents, |a| a.role.eq_ignore_ascii_case("reviewer")));

    let max_builders = builder.map_or(4, |b| b.limits.max_instances.clamp(1, 4));
    let mut build = node(
        "build",
        NodeKind::Agent,
        builder.map(|a| a.id.as_str()),
        &["split_plan"],
    );
    build.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: max_builders,
        concurrency_cap: max_builders,
    };

    let mut open_pr = node("open_pr", NodeKind::SourceControl, None, &["integrate"]);
    open_pr.config.sc_action = SourceControlAction::PublishPr;
    open_pr.config.skip_approval = true;

    let mut review_check = node("review_check", NodeKind::Condition, None, &["review"]);
    review_check.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ReviewApproved,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: "Approved".into(),
                when: "approved".into(),
                target: "ci_merge".into(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Needs fixes".into(),
                when: "changes_requested".into(),
                target: "build".into(),
                max_loops: Some(3),
            },
        ],
    };

    let mut ci_merge = node("ci_merge", NodeKind::SourceControl, None, &["review_check"]);
    ci_merge.config.sc_action = SourceControlAction::WaitCiAndMerge;
    ci_merge.config.wait_for_ci = true;
    ci_merge.config.merge_pr = true;
    ci_merge.config.update_base_branch = true;
    ci_merge.config.skip_approval = true;

    let mut ci_check = node("ci_check", NodeKind::Condition, None, &["ci_merge"]);
    ci_check.config.condition = ConditionConfig {
        mode: ConditionMode::Rule,
        rule: ConditionRule::ChecksPassed,
        criteria: String::new(),
        expression: String::new(),
        branches: vec![
            ConditionBranch {
                label: "Passed".into(),
                when: "passed".into(),
                target: String::new(),
                max_loops: None,
            },
            ConditionBranch {
                label: "Failed".into(),
                when: "failed".into(),
                target: "build".into(),
                max_loops: Some(3),
            },
        ],
    };

    FlowInput {
        name: "Autonomous PR & CI".into(),
        description: "Plans, builds in parallel, opens and updates a pull request, loops on \
                      review and CI failures, merges once checks pass, and syncs the local base \
                      branch."
            .into(),
        nodes: vec![
            node("plan", NodeKind::Agent, planner.map(|a| a.id.as_str()), &[]),
            node("split_plan", NodeKind::DynamicFanout, None, &["plan"]),
            build,
            node("integrate", NodeKind::Integration, None, &["build"]),
            open_pr,
            node(
                "review",
                NodeKind::Agent,
                reviewer.map(|a| a.id.as_str()),
                &["open_pr"],
            ),
            review_check,
            ci_merge,
            ci_check,
        ],
        rework_edges: Vec::new(),
        settings: FlowSettings {
            mode: FlowMode::Automatic,
            ..FlowSettings::default()
        },
    }
}

/// Seeds the starter roles into `store` if none exist yet.
pub fn seed_roles(store: &Store) -> Result<()> {
    if !store.roles()?.is_empty() {
        return Ok(());
    }
    for (name, description) in DEFAULT_ROLES {
        store.insert_role(RoleInput {
            name: name.into(),
            description: description.into(),
        })?;
    }
    Ok(())
}

/// Seeds starter roles, default agents and the "Plan, build, review" workflow once for a fresh
/// app database.
pub fn seed_app_defaults(store: &Store, client: Client) -> Result<()> {
    seed_roles(store)?;
    if store.agents()?.is_empty() && store.flows()?.is_empty() {
        seed_for(store, client)?;
    }
    Ok(())
}

/// Creates the default agents configured for `ClaudeCode` and the "Plan, build, review" workflow.
#[cfg(test)]
pub fn seed(store: &Store) -> Result<()> {
    seed_roles(store)?;
    seed_for(store, Client::ClaudeCode)
}

/// Creates the default agents configured for `client` and the "Plan, build, review" workflow.
pub fn seed_for(store: &Store, client: Client) -> Result<()> {
    let provider = client.provider_id();
    let (planner_model, builder_model, reviewer_model) = match client {
        Client::ClaudeCode => ("opus", "sonnet", "opus"),
        Client::Codex | Client::Antigravity => ("default", "default", "default"),
    };
    let planner = store.create_agent(profile(
        "Planner",
        "Reads the task and splits it into independent items.",
        "planner",
        provider,
        planner_model,
        "Split the task into 1 to 4 independent items. Fewer is better: one item is fine for a \
         small task. Give each item a clear title, a description another engineer could follow \
         alone, and the paths it touches. Items must not touch the same files, because each one \
         is built in parallel in its own copy of the repository.",
        report::PLAN,
    ))?;
    let mut builder = profile(
        "Builder",
        "Implements changes from a task, step instructions, or a plan item.",
        "worker",
        provider,
        builder_model,
        "Implement the assigned plan item, or follow the task and step instructions directly when \
         working without a plan. Keep the change small and follow the conventions of the \
         repository. Do not commit: SAIO commits your work.",
        report::WORKER,
    );
    builder.permissions.filesystem.write = true;
    // Codex's patch tool can delete files as well as change them, so writable Codex agents
    // require delete permission alongside write.
    builder.permissions.filesystem.delete = client == Client::Codex;
    builder.limits.max_instances = 4;
    let builder = store.create_agent(builder)?;
    let reviewer = store.create_agent(profile(
        "Reviewer",
        "Reviews the integrated change against the task.",
        "reviewer",
        provider,
        reviewer_model,
        "Review the change on the run branch against the task and its acceptance criteria. Ask \
         for changes only for real defects or missing requirements, one finding per problem, with \
         the path it concerns.",
        report::REVIEW,
    ))?;

    store.create_flow(template_plan_build_review(&[planner, builder, reviewer]))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use crate::run::agent::{Client, controls, runnable};
    use crate::run::dynamic;
    use crate::store::tests::memory;
    use crate::{flow, model::ToolPolicy};

    #[test]
    fn every_tool_example_passes_the_checks_of_the_default_policy() {
        let store = memory();
        let tools = TOOL_EXAMPLES
            .iter()
            .map(|(id, command)| Tool {
                id: String::new(),
                name: Locale::English
                    .text(&format!("policies.example.{id}.name"))
                    .to_owned(),
                description: String::new(),
                command: (*command).to_owned(),
                enabled: true,
                agent_ids: Vec::new(),
            })
            .collect();
        let policy = ToolPolicy {
            tools,
            ..ToolPolicy::default()
        };
        let saved = store.save_tool_policy(&policy).unwrap();
        assert_eq!(saved.tools.len(), TOOL_EXAMPLES.len());
        for locale in Locale::ALL {
            for (id, _) in TOOL_EXAMPLES {
                for part in ["name", "description"] {
                    let key = format!("policies.example.{id}.{part}");
                    assert_ne!(locale.text(&key), key, "{locale:?}");
                }
            }
        }
    }

    #[test]
    fn the_defaults_pass_every_check_a_run_makes() {
        for client in Client::ALL {
            let store = memory();
            seed_for(&store, client).unwrap();
            let (agents, flows) = (store.agents().unwrap(), store.flows().unwrap());
            assert_eq!((agents.len(), flows.len()), (3, 1));

            for flow in &flows {
                let issues = flow::validate(&FlowInput::from_definition(flow), &agents);
                assert!(issues.is_empty(), "{client:?}: {issues:?}");
                dynamic::check(&flow.nodes, &agents).unwrap();
                assert!(flow.rework_edges.is_empty());
                assert!(flow.nodes.iter().any(|n| n.id == "split_plan"));
                assert!(
                    flow.nodes
                        .iter()
                        .any(|n| n.id == "review_check" && n.kind == NodeKind::Condition)
                );
            }

            // Both public template builders pass validation and dynamic wiring checks.
            let pbr = template_plan_build_review(&agents);
            assert!(flow::validate(&pbr, &agents).is_empty(), "{client:?}");
            dynamic::check(&pbr.nodes, &agents).unwrap();

            let routing = template_conditional_routing(&agents);
            let routing_issues = flow::validate(&routing, &agents);
            assert!(routing_issues.is_empty(), "{client:?}: {routing_issues:?}");
            dynamic::check(&routing.nodes, &agents).unwrap();

            let autonomous = template_autonomous_pr_ci(&agents);
            let auto_issues = flow::validate(&autonomous, &agents);
            assert!(auto_issues.is_empty(), "{client:?}: {auto_issues:?}");
            dynamic::check(&autonomous.nodes, &agents).unwrap();
            if client == Client::ClaudeCode {
                let saved = store.create_flow(autonomous).unwrap();
                let task = store
                    .create_task(crate::store::tests::task_input("Autonomous"))
                    .unwrap();
                let vcs = crate::run::fake::ScriptedGit::default();
                let prepared = crate::run::prepare(&store, &vcs, &task.id, &saved.id);
                assert!(prepared.is_ok(), "{client:?}: {prepared:?}");
            }

            let strict = ToolPolicy::default();
            let without_denied_paths = ToolPolicy {
                denied_paths: Vec::new(),
                ..strict.clone()
            };
            let chat_policy = ToolPolicy {
                denied_commands: if client == Client::Codex {
                    Vec::new()
                } else {
                    without_denied_paths.denied_commands.clone()
                },
                ..without_denied_paths.clone()
            };

            for agent in &agents {
                assert!(agent.enabled);
                assert_eq!(agent.model_policy.provider, client.provider_id());
                assert!(controls(client, agent, &chat_policy).is_ok());
                let expected = if client == Client::ClaudeCode {
                    &strict
                } else {
                    &without_denied_paths
                };
                assert_eq!(
                    runnable(client, agent, expected),
                    Ok(()),
                    "{client:?}: {}",
                    agent.name
                );
                assert_eq!(
                    runnable(
                        client,
                        &crate::run::condition_router_profile(agent),
                        expected
                    ),
                    Ok(()),
                    "{client:?} condition router: {}",
                    agent.name
                );
            }
        }
    }

    #[test]
    fn seeded_agents_and_templates_are_unlimited() {
        let agents: Vec<AgentProfile> = {
            let store = crate::store::tests::memory();
            seed(&store).unwrap();
            store.agents().unwrap()
        };
        assert!(!agents.is_empty());
        for limits in agents.iter().map(|a| &a.limits) {
            assert_eq!(limits.max_turns, None);
            assert_eq!(limits.max_runtime_seconds, None);
            assert_eq!(limits.max_tool_calls, None);
        }
        for flow in [
            template_plan_build_review(&agents),
            template_conditional_routing(&agents),
            template_autonomous_pr_ci(&agents),
        ] {
            assert_eq!(flow.settings.budget_usd, None);
            for node in &flow.nodes {
                assert_eq!(node.timeout_seconds, None);
                assert_eq!(node.config.ci_timeout_minutes, None);
            }
        }
    }
}
