//! The dynamic nodes in the engine: fan-out, decisions and the spawn policies, on the fake
//! backend. The pure rules are tested next to the code in `dynamic.rs`.

use super::*;
use crate::run::report;

mod decisions;
mod fan_out;
mod findings;

// ---- Building blocks ---------------------------------------------------------------

fn profile(store: &Store, name: &str, role: &str, schema: &str) -> String {
    let mut input = agent_input(name, role);
    input.limits.max_instances = 4;
    input.output_schema = schema.into();
    store.create_agent(input).unwrap().id
}

fn planner(store: &Store) -> String {
    profile(store, "Pia Planner", "planner", report::PLAN)
}

fn boss(store: &Store) -> String {
    profile(store, "Bo Boss", "orchestrator", report::DECISION)
}

fn spawning(mut node: FlowNode, policy: SpawnPolicy, min: u32, max: u32, cap: u32) -> FlowNode {
    node.spawn = Spawn {
        policy,
        min_instances: min,
        max_instances: max,
        concurrency_cap: cap,
    };
    node
}

/// A plan report with an item per title.
fn plan_of<T: AsRef<str>>(titles: &[T]) -> String {
    let items: Vec<_> = titles
        .iter()
        .map(|t| {
            serde_json::json!({
                "title": t.as_ref(),
                "description": format!("do {}", t.as_ref()),
                "paths": [format!("src/{}.rs", t.as_ref())],
            })
        })
        .collect();
    serde_json::json!({"version": report::PLAN, "summary": "PLAN-SUMMARY", "items": items})
        .to_string()
}

fn titles(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i}")).collect()
}

fn decision_of(choice: &str, count: u32) -> String {
    serde_json::json!({
        "version": report::DECISION, "choice": choice, "count": count, "reason": "why"
    })
    .to_string()
}

/// `plan` -> `fan` -> `each`, which runs once per item and at most four at a time.
fn fan_flow(rig: &Rig) -> Vec<FlowNode> {
    let (p, w) = (planner(rig.store()), worker(rig.store()));
    vec![
        agent("plan", &p, &[]),
        plain("fan", NodeKind::DynamicFanout, &["plan"]),
        spawning(
            agent("each", &w, &["fan"]),
            SpawnPolicy::PerPlanItem,
            1,
            4,
            4,
        ),
    ]
}

fn decide(options: &[&str], deps: &[&str]) -> FlowNode {
    let mut node = plain("decide", NodeKind::OrchestratorDecision, deps);
    node.config.options = options.iter().map(|o| (*o).to_owned()).collect();
    node
}

/// `boss` -> `decide` (small or big) -> a conditional node for each option.
fn choice_flow(rig: &Rig) -> Vec<FlowNode> {
    let (b, w) = (boss(rig.store()), worker(rig.store()));
    let conditional = |id: &str| {
        spawning(
            agent(id, &w, &["decide"]),
            SpawnPolicy::Conditional,
            1,
            1,
            1,
        )
    };
    vec![
        agent("boss", &b, &[]),
        decide(&["small", "big"], &["boss"]),
        conditional("small"),
        conditional("big"),
    ]
}

/// A run's roomy budget, for flows that start many agents.
fn roomy(rig: &Rig) {
    rig.store()
        .save_budget(&Budget {
            max_agent_runs: Some(100),
            ..Budget::default()
        })
        .unwrap();
}

fn count(rig: &Rig, node: &str) -> usize {
    rig.fake.launched().iter().filter(|n| *n == node).count()
}
