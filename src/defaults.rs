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
        "Implements one plan item.",
        "worker",
        provider,
        builder_model,
        "Implement only the plan item you were given and nothing else. Keep the change small and \
         follow the conventions of the repository. Do not commit: SAIO commits your work.",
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

    let mut build = node("build", NodeKind::Agent, Some(&builder.id), &["fanout"]);
    build.spawn = Spawn {
        policy: SpawnPolicy::PerPlanItem,
        min_instances: 1,
        max_instances: 4,
        concurrency_cap: 4,
    };
    store.create_flow(FlowInput {
        name: "Plan, build, review".into(),
        description: "A planner splits the task, you approve the plan, builders work on the items \
                      in parallel, and a reviewer checks the integrated branch."
            .into(),
        nodes: vec![
            node("plan", NodeKind::Agent, Some(&planner.id), &[]),
            node("approve_plan", NodeKind::HumanApproval, None, &["plan"]),
            node("fanout", NodeKind::DynamicFanout, None, &["approve_plan"]),
            build,
            node("integrate", NodeKind::Integration, None, &["build"]),
            node(
                "review",
                NodeKind::Agent,
                Some(&reviewer.id),
                &["integrate"],
            ),
        ],
        rework_edges: vec![ReworkEdge {
            from: "review".into(),
            to: "build".into(),
            max_loops: 2,
        }],
        settings: FlowSettings::default(),
    })?;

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
            }
        }
    }
}
