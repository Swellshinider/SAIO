//! A step that starts on the first of its connections (`StartWhen::First`): which one won,
//! what only served the others and what the steps after it see. See `docs/agents/runner.md`.

use std::borrow::Cow;

use super::*;
use crate::run::engine::{downstream, upstream};

/// What the connections of a step say about starting it.
#[derive(Debug, PartialEq, Eq)]
pub enum Race {
    /// Not a race, or nobody can win it: it waits for all of them, as any step does.
    All,
    /// Not yet.
    Wait,
    Won(String),
}

/// Whether the loop `owner` repeats the step `id`: then it is what the step runs inside of,
/// never a competitor.
fn encloses(nodes: &[FlowNode], owner: &str, id: &str) -> bool {
    nodes
        .iter()
        .find(|n| n.id == owner)
        .is_some_and(|n| loops::body(nodes, n).iter().any(|b| b == id))
}

/// The first of the node's connections, in flow order, that succeeded and leads here. A winner
/// already recorded stays one, and is waited for while a rework runs it again.
pub fn race(run: &Run, node: &FlowNode) -> Race {
    let nodes = &run.flow.nodes;
    if node.start_when != StartWhen::First {
        return Race::All;
    }
    let (inside, competing): (Vec<&String>, Vec<&String>) = node
        .depends_on
        .iter()
        .partition(|d| encloses(nodes, d, &node.id));
    if competing.len() < 2 {
        return Race::All;
    }
    if inside.iter().any(|owner| !loops::repeating(run, owner)) {
        return Race::Wait;
    }
    let eligible = |id: &str| {
        run.node(id)
            .is_some_and(|s| s.status == NodeStatus::Succeeded)
            && nodes
                .iter()
                .find(|n| n.id == id)
                .filter(|n| n.kind == NodeKind::Condition)
                .is_none_or(|n| condition::condition_edge_skip(run, n, &node.id).is_none())
    };
    if let Some(held) = run.node(&node.id).and_then(|s| s.winner.as_deref()) {
        if run
            .node(held)
            .is_some_and(|s| !s.status.satisfies_dependents())
        {
            return Race::Wait;
        }
        if eligible(held) {
            return Race::Won(held.to_owned());
        }
    }
    nodes
        .iter()
        .find(|n| competing.contains(&&n.id) && eligible(&n.id))
        .map_or(Race::All, |n| Race::Won(n.id.clone()))
}

/// The workflow as the run goes: a step that started on one connection no longer comes after
/// the others. What a step sees of the work before it follows this. Loops and reworks follow
/// the workflow as drawn.
pub fn graph(run: &Run) -> Cow<'_, [FlowNode]> {
    let drawn = &run.flow.nodes;
    if run.nodes.iter().all(|s| s.winner.is_none()) {
        return Cow::Borrowed(drawn);
    }
    let mut nodes = drawn.clone();
    for node in &mut nodes {
        if let Some(winner) = run.node(&node.id).and_then(|s| s.winner.clone()) {
            let id = node.id.clone();
            node.depends_on
                .retain(|d| *d == winner || encloses(drawn, d, &id));
        }
    }
    Cow::Owned(nodes)
}

/// The steps whose work reaches nothing any more, because every path from them lost a race.
pub fn beaten(run: &Run) -> Vec<String> {
    let mut beaten: Vec<String> = Vec::new();
    let graph = graph(run);
    if matches!(graph, Cow::Borrowed(_)) {
        return beaten;
    }
    let drawn = &run.flow.nodes;
    loop {
        let before = beaten.len();
        for node in drawn {
            // A loop is beaten by what follows it beside its repeated steps, and they with it.
            let body = loops::body(drawn, node);
            let mut after = drawn
                .iter()
                .zip(graph.iter())
                .filter(|(d, _)| d.depends_on.contains(&node.id) && !body.contains(&d.id))
                .peekable();
            if !beaten.contains(&node.id)
                && after.peek().is_some()
                && after
                    .all(|(d, now)| beaten.contains(&d.id) || !now.depends_on.contains(&node.id))
            {
                beaten.push(node.id.clone());
                for id in body {
                    if !beaten.contains(&id) {
                        beaten.push(id);
                    }
                }
            }
        }
        if beaten.len() == before {
            return beaten;
        }
    }
}

/// The unfinished steps that only served to reach the step `id`, which has its winner: those
/// before it, and the body of a losing loop, from which nothing else can be reached. A step
/// that also feeds another path is not one, nor is a loop that `id` is inside of.
pub fn losers(run: &Run, id: &str) -> Vec<String> {
    let drawn = &run.flow.nodes;
    let graph = graph(run);
    let before: Vec<&FlowNode> = upstream(drawn, id)
        .into_iter()
        .filter(|n| n.id != id)
        .collect();
    let after = downstream(drawn, id);
    let loops_before: Vec<&FlowNode> = before
        .iter()
        .copied()
        .filter(|n| n.kind == NodeKind::Loop && !encloses(drawn, &n.id, id))
        .collect();
    // The steps before `id` and the bodies of the losing loops among them. A step another
    // race already stopped counts too: two races may share what comes before them.
    let within = |losing: &[&FlowNode]| -> Vec<String> {
        let mut set: Vec<String> = before.iter().map(|n| n.id.clone()).collect();
        set.extend(losing.iter().flat_map(|n| loops::body(drawn, n)));
        set.extend(
            run.nodes
                .iter()
                .filter(|s| s.skip_reason.as_deref() == Some(OTHER_FIRST))
                .map(|s| s.node_id.clone()),
        );
        set.retain(|n| !after.contains(n) && !encloses(drawn, n, id));
        set
    };
    let leads_only_here =
        |from: &str, set: &[String]| downstream(&graph, from).iter().all(|n| set.contains(n));
    let all = within(&loops_before);
    let losing: Vec<&FlowNode> = loops_before
        .iter()
        .copied()
        .filter(|n| leads_only_here(&n.id, &all))
        .collect();
    let set = within(&losing);
    set.iter()
        .filter(|n| {
            run.node(n)
                .is_some_and(|s| !matches!(s.status, NodeStatus::Succeeded | NodeStatus::Skipped))
                && leads_only_here(n, &set)
        })
        .cloned()
        .collect()
}

/// The winners to keep across a reset of `ids`: of a step none of whose other connections runs
/// again, so that it does not change sides.
pub fn held_winners(run: &Run, ids: &[String]) -> Vec<(String, String)> {
    run.flow
        .nodes
        .iter()
        .filter(|n| ids.contains(&n.id))
        .filter_map(|n| {
            let winner = run.node(&n.id)?.winner.clone()?;
            let alone = !n.depends_on.iter().any(|d| *d != winner && ids.contains(d));
            alone.then(|| (n.id.clone(), winner))
        })
        .collect()
}

pub fn hold(run: &mut Run, held: Vec<(String, String)>) {
    for (id, winner) in held {
        if let Some(i) = run.node_index(&id) {
            run.nodes[i].winner = Some(winner);
        }
    }
}
