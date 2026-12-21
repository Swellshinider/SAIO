// ---- Names -----------------------------------------------------------------

/// Whether `name` may be a ref component or a folder name: lowercase letters,
/// digits, `.`, `_` and `-`, not starting with `-` or `.`, with no `..` and
/// no `.lock` or `.` ending.
pub fn is_safe_name(name: &str) -> bool {
    let chars = name
        .bytes()
        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'));
    chars
        && (1..=64).contains(&name.len())
        && !name.starts_with(['-', '.'])
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
}

/// A branch name made of safe components, such as `saio/run-1/a-0`.
pub fn is_safe_branch(branch: &str) -> bool {
    !branch.is_empty() && branch.split('/').all(is_safe_name)
}

/// A remote name: one safe component, capital letters allowed.
pub fn is_safe_remote(name: &str) -> bool {
    is_safe_name(&name.to_ascii_lowercase())
}

pub(super) fn is_commit_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `saio/<task>-<run>`, where integration puts the run's result.
pub fn run_branch(task_id: &str, run_id: &str) -> Option<String> {
    let name = format!("{task_id}-{run_id}");
    (is_safe_name(task_id) && is_safe_name(run_id) && is_safe_name(&name))
        .then(|| format!("saio/{name}"))
}

/// `saio/run-<run>`, used when a Git run has no linked task.
pub fn ad_hoc_run_branch(run_id: &str) -> Option<String> {
    let name = format!("ad-hoc-{run_id}");
    (is_safe_name(run_id) && is_safe_name(&name)).then(|| format!("saio/{name}"))
}

/// The worktree folder of instance `instance` of `node`.
pub fn tree_name(node_id: &str, instance: u32) -> String {
    format!("{node_id}-{instance}")
}

/// `saio/<run>/<node>-<n>`, the branch of one agent instance.
pub fn worker_branch(run_id: &str, node_id: &str, instance: u32) -> String {
    format!("saio/{run_id}/{}", tree_name(node_id, instance))
}

/// Keeps one line of text a commit, a pull request or a person field can hold.
pub fn one_line(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}
