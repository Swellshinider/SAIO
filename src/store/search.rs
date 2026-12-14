use std::collections::HashMap;

use crate::run::redact::Redactor;
use crate::run::session::sanitize_line;

use super::*;

/// Which conversations `Store::search_project` considers before applying `limit_per_kind`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadSearchFilter {
    #[default]
    All,
    ActiveOnly,
    ArchivedOnly,
    RunningOnly,
    AttentionOnly,
    GuidedOnly,
}

/// Bounds and scope for local SQLite search (`Store::search_project`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub thread_filter: ThreadSearchFilter,
    pub include_messages: bool,
    pub limit_per_kind: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            thread_filter: ThreadSearchFilter::All,
            include_messages: true,
            limit_per_kind: 12,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSearchHit {
    pub id: String,
    pub title: String,
    pub profile_name: String,
    pub status: ThreadStatus,
    pub archived: bool,
    pub has_guide: bool,
    pub updated_at: String,
    /// Sanitized, redacted plain-text excerpt when a query matched inside message content.
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSearchHit {
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    pub updated_at: String,
    pub snippet: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunSearchHit {
    pub id: String,
    pub task_title: String,
    pub workflow_name: String,
    pub status: RunStatus,
    pub blocked: bool,
    pub created_at: String,
    pub cost_usd: f64,
    pub cost_unreported: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSearchResults {
    pub threads: Vec<ThreadSearchHit>,
    pub tasks: Vec<TaskSearchHit>,
    pub runs: Vec<RunSearchHit>,
}

const MAX_SEARCH_QUERY_CHARS: usize = 200;
const MAX_SEARCH_TERMS: usize = 8;
const MAX_SEARCH_ITEM_SCAN: usize = 500;
const MAX_SEARCH_RUN_SCAN: usize = 200;
const MAX_SNIPPET_CHARS: usize = 120;

impl Store {
    /// Bounded, lenient local search across conversations (including optional message content),
    /// tasks, and recent runs. Snippets are sanitized and redacted plain text.
    pub fn search_project(
        &self,
        query: &str,
        options: &SearchOptions,
    ) -> Result<ProjectSearchResults> {
        let terms = search_terms(query);
        if terms.is_empty() || options.limit_per_kind == 0 {
            return Ok(ProjectSearchResults::default());
        }
        let redactor = Redactor::new(std::iter::empty());

        // 1. Threads (apply filter before message scan and before limiting hits).
        let include_archived = matches!(
            options.thread_filter,
            ThreadSearchFilter::All | ThreadSearchFilter::ArchivedOnly
        );
        let git_waiting = if options.thread_filter == ThreadSearchFilter::AttentionOnly {
            self.threads_with_pending_git_job().unwrap_or_default()
        } else {
            std::collections::HashSet::new()
        };
        let all_threads: Vec<Thread> = self
            .recent_threads(usize::MAX, include_archived)?
            .threads
            .into_iter()
            .filter(|th| match options.thread_filter {
                ThreadSearchFilter::All => true,
                ThreadSearchFilter::ActiveOnly => !th.archived,
                ThreadSearchFilter::ArchivedOnly => th.archived,
                ThreadSearchFilter::RunningOnly => !th.archived && th.status.is_active(),
                ThreadSearchFilter::AttentionOnly => {
                    !th.archived
                        && (th.status == ThreadStatus::AwaitingApproval
                            || git_waiting.contains(&th.id))
                }
                ThreadSearchFilter::GuidedOnly => !th.archived && th.guide.is_some(),
            })
            .collect();
        let mut message_snippets: HashMap<String, String> = HashMap::new();
        let longest_term_chars = terms.iter().map(|t| t.chars().count()).max().unwrap_or(0);
        if options.include_messages && longest_term_chars >= 2 && !all_threads.is_empty() {
            let allowed_ids: std::collections::HashSet<&str> =
                all_threads.iter().map(|t| t.id.as_str()).collect();
            // Bundled SQLite LOWER() only folds ASCII, so only prefilter with LIKE when a
            // pure-ASCII term of length >= 2 exists; otherwise scan the bounded window directly
            // and evaluate Unicode case-insensitive matching in Rust.
            let ascii_term = terms
                .iter()
                .filter(|t| t.is_ascii() && t.len() >= 2)
                .max_by_key(|t| t.len())
                .map(String::as_str);
            let raw_rows: Vec<String> = if let Some(term) = ascii_term {
                let pattern = format!("%{}%", escape_like(term));
                let mut stmt = self.conn.prepare(
                    "SELECT data FROM docs
                     WHERE kind = ?1 AND LOWER(data) LIKE ?2 ESCAPE '\\'
                     ORDER BY rowid DESC
                     LIMIT ?3",
                )?;
                let mapped = stmt.query_map(
                    params![THREAD_ITEM, pattern, MAX_SEARCH_ITEM_SCAN as i64],
                    |row| row.get::<_, String>(0),
                )?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            } else {
                let mut stmt = self.conn.prepare(
                    "SELECT data FROM docs
                     WHERE kind = ?1
                     ORDER BY rowid DESC
                     LIMIT ?2",
                )?;
                let mapped = stmt
                    .query_map(params![THREAD_ITEM, MAX_SEARCH_ITEM_SCAN as i64], |row| {
                        row.get::<_, String>(0)
                    })?;
                mapped.collect::<std::result::Result<Vec<_>, _>>()?
            };
            for row in raw_rows {
                let Ok(item) = serde_json::from_str::<ThreadItem>(&row) else {
                    continue;
                };
                if !allowed_ids.contains(item.thread_id.as_str())
                    || message_snippets.contains_key(&item.thread_id)
                {
                    continue;
                }
                let text = match &item.kind {
                    ThreadItemKind::OperatorMessage { text, .. }
                    | ThreadItemKind::AgentMessage { text, .. } => Some(text.as_str()),
                    ThreadItemKind::Reasoning { summary, .. } => Some(summary.as_str()),
                    ThreadItemKind::GuideStage { title, .. } => Some(title.as_str()),
                    _ => None,
                };
                let Some(text) = text else {
                    continue;
                };
                if matches_all_terms(text, &terms) {
                    let snippet = excerpt_for_terms(&redactor, text, &terms);
                    if !snippet.is_empty() {
                        message_snippets.insert(item.thread_id, snippet);
                    }
                }
            }
        }

        let mut threads = Vec::new();
        for thread in all_threads {
            let meta_haystack = format!(
                "{} {} {}",
                thread.title,
                thread.profile_name,
                thread.worktree_branch.as_deref().unwrap_or_default()
            );
            let meta_match = matches_all_terms(&meta_haystack, &terms);
            let snippet = message_snippets.remove(&thread.id);
            if meta_match || snippet.is_some() {
                threads.push(ThreadSearchHit {
                    id: thread.id,
                    title: thread.title,
                    profile_name: thread.profile_name,
                    status: thread.status,
                    archived: thread.archived,
                    has_guide: thread.guide.is_some(),
                    updated_at: thread.updated_at,
                    snippet,
                });
                if threads.len() >= options.limit_per_kind {
                    break;
                }
            }
        }

        // 2. Tasks.
        let mut tasks = Vec::new();
        let (all_tasks, _) = self.list_lenient::<Task>(TASK)?;
        for task in all_tasks.into_iter().rev() {
            let labels = task.labels.join(" ");
            let criteria = task.acceptance_criteria.join(" ");
            let title_match = matches_all_terms(&task.title, &terms);
            let full = format!(
                "{} {} {} {}",
                task.title, task.description, criteria, labels
            );
            if !matches_all_terms(&full, &terms) {
                continue;
            }
            let snippet = if title_match {
                None
            } else if matches_all_terms(&task.description, &terms) {
                Some(excerpt_for_terms(&redactor, &task.description, &terms))
            } else if matches_all_terms(&criteria, &terms) {
                Some(excerpt_for_terms(&redactor, &criteria, &terms))
            } else if !labels.is_empty() {
                Some(sanitize_line(&redactor, &labels, MAX_SNIPPET_CHARS))
            } else {
                None
            };
            tasks.push(TaskSearchHit {
                id: task.id,
                title: task.title,
                status: task.status,
                updated_at: task.updated_at,
                snippet: snippet.filter(|s| !s.is_empty()),
            });
            if tasks.len() >= options.limit_per_kind {
                break;
            }
        }

        // 3. Recent runs.
        let mut runs = Vec::new();
        for run in self.recent_runs(MAX_SEARCH_RUN_SCAN)?.runs {
            let haystack = format!("{} {} {}", run.task.title, run.flow.name, run.branch);
            if matches_all_terms(&haystack, &terms) {
                runs.push(RunSearchHit {
                    blocked: run.is_blocked(),
                    cost_unreported: run.cost_unreported(),
                    cost_usd: run.totals.cost_usd,
                    id: run.id,
                    task_title: run.task.title,
                    workflow_name: run.flow.name,
                    status: run.status,
                    created_at: run.created_at,
                });
                if runs.len() >= options.limit_per_kind {
                    break;
                }
            }
        }

        Ok(ProjectSearchResults {
            threads,
            tasks,
            runs,
        })
    }
}

fn search_terms(query: &str) -> Vec<String> {
    let trimmed: String = query.chars().take(MAX_SEARCH_QUERY_CHARS).collect();
    trimmed
        .split_whitespace()
        .map(str::to_lowercase)
        .filter(|s| !s.is_empty())
        .take(MAX_SEARCH_TERMS)
        .collect()
}

fn escape_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn matches_all_terms(haystack: &str, terms: &[String]) -> bool {
    let lower = haystack.to_lowercase();
    terms.iter().all(|term| lower.contains(term.as_str()))
}

fn excerpt_for_terms(redactor: &Redactor, raw: &str, terms: &[String]) -> String {
    let clean = sanitize_line(redactor, raw, 2_000);
    if clean.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = clean.chars().collect();
    if chars.len() <= MAX_SNIPPET_CHARS {
        return clean;
    }
    // Map lowercased byte offsets back to original character indices so characters whose
    // Unicode lowercase expands (such as `İ` -> `i\u{307}`) never produce out-of-bounds slices.
    let mut lower = String::with_capacity(clean.len());
    let mut byte_to_orig_char: Vec<(usize, usize)> = Vec::with_capacity(chars.len());
    for (orig_idx, ch) in chars.iter().enumerate() {
        let byte_start = lower.len();
        for lc in ch.to_lowercase() {
            lower.push(lc);
        }
        byte_to_orig_char.push((byte_start, orig_idx));
    }
    let match_char = terms
        .iter()
        .filter_map(|t| lower.find(t.as_str()))
        .min()
        .map(
            |byte_idx| match byte_to_orig_char.binary_search_by_key(&byte_idx, |(b, _)| *b) {
                Ok(pos) => byte_to_orig_char[pos].1,
                Err(pos) => pos.checked_sub(1).map_or(0, |p| byte_to_orig_char[p].1),
            },
        )
        .unwrap_or(0)
        .min(chars.len().saturating_sub(1));
    let start = match_char.saturating_sub(36);
    let end = (start + MAX_SNIPPET_CHARS).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < chars.len() { "…" } else { "" };
    format!("{prefix}{}{suffix}", slice.trim())
}
