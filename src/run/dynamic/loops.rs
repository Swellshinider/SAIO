//! What a `Loop` step repeats, the item each pass works on and what the loop hands on.
//!
//! The steps after "for each item" (`LoopConfig::target_node` and everything that follows it)
//! run once per item, one item at a time. The other steps that follow the loop run once, when
//! the last item is done. A loop without a target only reads its list.

use serde_json::Value;

use super::*;
use crate::run::engine::downstream;

/// Why a repeated step was left out: the loop had no item to work on.
pub const EMPTY_LIST: &str = "empty_list";

/// The most text the results of a whole loop keep, shared by its items.
const MAX_RESULTS: usize = 128 * 1024;
const MAX_RESULT: usize = 4 * 1024;

/// The steps the loop `owner` repeats, or none when it has no first step linked to it.
pub fn body(nodes: &[FlowNode], owner: &FlowNode) -> Vec<String> {
    let target = &owner.config.loop_cfg.target_node;
    let linked = owner.kind == NodeKind::Loop
        && nodes
            .iter()
            .any(|n| n.id == *target && n.depends_on.contains(&owner.id));
    if linked {
        downstream(nodes, target)
    } else {
        Vec::new()
    }
}

/// `from` and every step that follows it, directly or not.
pub fn following(nodes: &[FlowNode], from: &str) -> Vec<String> {
    downstream(nodes, from)
}

/// The loop that repeats the step `id`.
pub fn owner<'a>(nodes: &'a [FlowNode], id: &str) -> Option<&'a FlowNode> {
    nodes
        .iter()
        .find(|n| n.kind == NodeKind::Loop && body(nodes, n).iter().any(|b| b == id))
}

/// Whether the loop `owner` is on an item now, so its repeated steps may start.
pub fn repeating(run: &Run, owner: &str) -> bool {
    run.node(owner)
        .is_some_and(|s| s.status == NodeStatus::Running && s.loop_pass.is_some())
}

/// The item the repeated step `id` works on: its place from 0, how many there are and its value.
pub fn current_item(run: &Run, id: &str) -> Option<(usize, usize, TypedValue)> {
    let state = run.node(&owner(&run.flow.nodes, id)?.id)?;
    let pass = state.loop_pass.as_ref()?;
    let items = state.outputs.get("items")?;
    let value = items.value.get(pass.index as usize)?.clone();
    let item = crate::run::expr::typed_from_value(value, items.taint);
    Some((pass.index as usize, pass.total as usize, item))
}

/// Why a repeated step is left out when its loop is not repeating any more.
pub(super) fn left_out(run: &Run, id: &str) -> Option<&'static str> {
    let state = run.node(&owner(&run.flow.nodes, id)?.id)?;
    match state.status {
        NodeStatus::Succeeded => Some(EMPTY_LIST),
        NodeStatus::Skipped => Some(SOURCE_SKIPPED),
        _ => None,
    }
}

/// A loop item as the prompt of a repeated agent shows it. A plan item keeps its parts, and
/// anything else is its text.
pub fn work_item(value: &Value) -> WorkItem {
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let title = text("title").or_else(|| text("name"));
    let paths = value.get("paths").and_then(Value::as_array);
    let all = crate::run::expr::value_to_display(value);
    let description = match (title, text("description")) {
        (Some(_), Some(description)) => description.to_owned(),
        _ => all.clone(),
    };
    WorkItem {
        title: one_line(title.unwrap_or(&all), MAX_TITLE),
        description: description
            .chars()
            .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
            .take(MAX_DESCRIPTION)
            .collect(),
        paths: paths
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|path| one_line(path, MAX_PATH))
            .filter(|path| !path.is_empty())
            .take(MAX_PATHS)
            .collect(),
    }
}

/// The steps whose reports a repeated agent is not shown, because they hold the whole list.
pub fn hidden(run: &Run, id: &str) -> Vec<String> {
    owner(&run.flow.nodes, id)
        .map(|n| crate::run::expr::references(&n.config.loop_cfg.items_expr))
        .unwrap_or_default()
}

/// What one pass of the loop produced: the reports of the last repeated steps that ran, cut to
/// this item's share.
pub fn pass_result(run: &Run, owner: &FlowNode, total: usize) -> String {
    let nodes = &run.flow.nodes;
    let body = body(nodes, owner);
    let reports = |id: &String| {
        run.node(id)
            .filter(|s| s.status == NodeStatus::Succeeded && !s.reports.is_empty())
            .map(|s| s.reports.join("\n"))
    };
    let last = body.iter().filter(|id| {
        !nodes
            .iter()
            .any(|n| body.contains(&n.id) && n.depends_on.contains(id))
    });
    let mut text = last.filter_map(reports).collect::<Vec<_>>().join("\n");
    if text.is_empty() {
        let in_order = nodes.iter().rev().filter(|n| body.contains(&n.id));
        text = in_order
            .map(|n| &n.id)
            .find_map(reports)
            .unwrap_or_default();
    }
    let mut end = text.len().min(MAX_RESULT.min(MAX_RESULTS / total.max(1)));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text
}
