//! Unified local trigger evaluator: `Schedule`, `FileWatch` (with debounce and self-write
//! suppression), `TaskEvent`, `GitEvent`, and `FlowCompleted` (with anti-cycle chain tracking).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;

use crate::model::{
    ProjectTrigger, RunStatus, RunTriggerKind, RunTriggerMeta, TaskStatus, TriggerSpec,
};
use crate::project;
use crate::run::workspace::is_denied_rel_path;
use crate::store::Store;

pub const MAX_TRIGGER_CHAIN_DEPTH: usize = 8;
const SELF_WRITE_TTL: Duration = Duration::from_secs(10);

/// Tracks files recently written by SAIO workflows so `FileWatch` triggers ignore self-writes.
#[derive(Clone, Default)]
pub struct SelfWriteLedger {
    inner: Arc<Mutex<HashMap<String, Instant>>>,
}

impl SelfWriteLedger {
    pub fn record(&self, rel_path: &str) {
        let key = rel_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_owned();
        let mut map = self.inner.lock().unwrap();
        let now = Instant::now();
        map.retain(|_, ts| now.saturating_duration_since(*ts) <= SELF_WRITE_TTL);
        map.insert(key, now);
    }

    pub fn is_recent(&self, rel_path: &str) -> bool {
        let normalized = rel_path.replace('\\', "/");
        let key = normalized.trim_start_matches('/');
        let mut map = self.inner.lock().unwrap();
        let now = Instant::now();
        map.retain(|_, ts| now.saturating_duration_since(*ts) <= SELF_WRITE_TTL);
        map.contains_key(key)
    }
}

/// One fired trigger ready to be submitted via `Runner::start_request` with `queue_if_full: true`.
#[derive(Clone, Debug, PartialEq)]
pub struct FiredTrigger {
    pub trigger_id: String,
    pub flow_id: String,
    pub inputs: BTreeMap<String, Value>,
    pub meta: RunTriggerMeta,
}

/// Stateless/polled evaluator owned by one open project.
#[derive(Default)]
pub struct TriggerEvaluator {
    pub self_writes: SelfWriteLedger,
    last_schedule: HashMap<String, Instant>,
    file_snapshots: HashMap<String, BTreeMap<String, (u64, Option<SystemTime>)>>,
    pending_debounce: HashMap<(String, String), Instant>,
    task_statuses: Option<BTreeMap<String, TaskStatus>>,
    last_git_head: Option<String>,
    /// Tracks run ids already evaluated by `on_run_finished` to prevent duplicate chaining.
    handled_finished_runs: HashSet<String>,
}

impl TriggerEvaluator {
    /// Returns `true` when triggers are unpaused and at least one trigger is enabled.
    pub fn has_active_triggers(store: &Store) -> bool {
        if store.trigger_state().is_ok_and(|s| s.paused) {
            return false;
        }
        store
            .triggers()
            .is_ok_and(|list| list.iter().any(|t| t.enabled))
    }

    /// Reads `.git/HEAD` safely without spawning processes or following symlinks, returning
    /// `(signature, event_kind)` when the project is a Git repository.
    pub fn read_git_head_signature(root: &Path) -> Option<(String, &'static str)> {
        let git_dir = root.join(".git");
        let meta = fs::symlink_metadata(&git_dir).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
        let head_path = git_dir.join("HEAD");
        let head_meta = fs::symlink_metadata(&head_path).ok()?;
        if head_meta.file_type().is_symlink() || !head_meta.is_file() || head_meta.len() > 1024 {
            return None;
        }
        let head_raw = fs::read_to_string(&head_path).ok()?;
        let head = head_raw.trim();
        if let Some(ref_name) = head.strip_prefix("ref: ") {
            let rel = ref_name.trim();
            if rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
                return None;
            }
            let ref_path = git_dir.join(rel);
            let commit = fs::symlink_metadata(&ref_path)
                .ok()
                .filter(|m| !m.file_type().is_symlink() && m.is_file() && m.len() <= 256)
                .and_then(|_| fs::read_to_string(&ref_path).ok())
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            Some((format!("{rel}@{commit}"), "branch_changed"))
        } else if !head.is_empty() {
            Some((head.to_owned(), "head_changed"))
        } else {
            None
        }
    }

    #[cfg(test)]
    pub fn with_ledger(self_writes: SelfWriteLedger) -> Self {
        Self {
            self_writes,
            ..Self::default()
        }
    }

    /// Evaluates `Schedule`, `FileWatch`, and `TaskEvent` triggers against the project.
    /// Does nothing when `store.trigger_state()?.paused` is `true`.
    pub fn poll(
        &mut self,
        root: &Path,
        store: &Store,
        denied_paths: &[String],
        now: Instant,
    ) -> Vec<FiredTrigger> {
        if store.trigger_state().is_ok_and(|s| s.paused) {
            return Vec::new();
        }
        let Ok(triggers) = store.triggers() else {
            return Vec::new();
        };
        let mut fired = Vec::new();
        let current_tasks = store.tasks().ok().map(|list| {
            list.into_iter()
                .map(|t| (t.id, t.status))
                .collect::<BTreeMap<_, _>>()
        });
        let task_changes = match (&self.task_statuses, &current_tasks) {
            (Some(prev), Some(curr)) => {
                let mut evs = Vec::new();
                for (id, status) in curr {
                    match prev.get(id) {
                        None => evs.push(("created", id.clone())),
                        Some(old) if old != status => evs.push(("status_changed", id.clone())),
                        _ => {}
                    }
                }
                evs
            }
            _ => Vec::new(),
        };
        self.task_statuses = current_tasks;

        for trigger in triggers.into_iter().filter(|t| t.enabled) {
            match &trigger.spec {
                TriggerSpec::Schedule { interval_seconds } => {
                    let due = self.last_schedule.get(&trigger.id).is_none_or(|last| {
                        now.saturating_duration_since(*last).as_secs() >= *interval_seconds
                    });
                    if due {
                        self.last_schedule.insert(trigger.id.clone(), now);
                        fired.push(FiredTrigger {
                            trigger_id: trigger.id.clone(),
                            flow_id: trigger.flow_id.clone(),
                            inputs: BTreeMap::new(),
                            meta: RunTriggerMeta {
                                kind: RunTriggerKind::Schedule,
                                label: trigger.name.clone(),
                                source_run_id: None,
                                chain: vec![trigger.flow_id.clone()],
                            },
                        });
                    }
                }
                TriggerSpec::FileWatch {
                    directory,
                    pattern,
                    debounce_ms,
                } => {
                    fired.extend(self.poll_file_watch(
                        root,
                        &trigger,
                        directory,
                        pattern,
                        Duration::from_millis(*debounce_ms),
                        denied_paths,
                        now,
                    ));
                }
                TriggerSpec::TaskEvent { event } => {
                    for (kind, task_id) in &task_changes {
                        if event.is_empty() || event == "any" || event == *kind {
                            let mut inputs = BTreeMap::new();
                            inputs.insert("task_id".into(), Value::String(task_id.clone()));
                            inputs.insert("event".into(), Value::String((*kind).to_owned()));
                            fired.push(FiredTrigger {
                                trigger_id: trigger.id.clone(),
                                flow_id: trigger.flow_id.clone(),
                                inputs,
                                meta: RunTriggerMeta {
                                    kind: RunTriggerKind::TaskEvent,
                                    label: format!("{} ({kind})", trigger.name),
                                    source_run_id: None,
                                    chain: vec![trigger.flow_id.clone()],
                                },
                            });
                        }
                    }
                }
                TriggerSpec::GitEvent { .. } | TriggerSpec::FlowCompleted { .. } => {}
            }
        }
        fired
    }

    /// Evaluates `GitEvent` triggers when the current repository HEAD/branch changes.
    pub fn on_git_head(&mut self, store: &Store, head_sig: &str, kind: &str) -> Vec<FiredTrigger> {
        if store.trigger_state().is_ok_and(|s| s.paused) {
            return Vec::new();
        }
        if self.last_git_head.as_deref() == Some(head_sig) {
            return Vec::new();
        }
        let first_seen = self.last_git_head.is_none();
        self.last_git_head = Some(head_sig.to_owned());
        if first_seen {
            return Vec::new();
        }
        let Ok(triggers) = store.triggers() else {
            return Vec::new();
        };
        triggers
            .into_iter()
            .filter(|t| t.enabled)
            .filter_map(|t| {
                let TriggerSpec::GitEvent { event } = &t.spec else {
                    return None;
                };
                if event.is_empty() || event == "any" || event == kind {
                    let mut inputs = BTreeMap::new();
                    inputs.insert("git_head".into(), Value::String(head_sig.to_owned()));
                    inputs.insert("event".into(), Value::String(kind.to_owned()));
                    Some(FiredTrigger {
                        trigger_id: t.id.clone(),
                        flow_id: t.flow_id.clone(),
                        inputs,
                        meta: RunTriggerMeta {
                            kind: RunTriggerKind::GitEvent,
                            label: format!("{} ({kind})", t.name),
                            source_run_id: None,
                            chain: vec![t.flow_id.clone()],
                        },
                    })
                } else {
                    None
                }
            })
            .collect()
    }

    /// Evaluates `FlowCompleted` triggers with strict anti-cycle, depth, and per-run dedup checks.
    pub fn on_run_finished(
        &mut self,
        store: &Store,
        source_run_id: &str,
        source_flow_id: &str,
        status: RunStatus,
        prior_chain: &[String],
    ) -> Vec<FiredTrigger> {
        if store.trigger_state().is_ok_and(|s| s.paused) {
            return Vec::new();
        }
        if !self.handled_finished_runs.insert(source_run_id.to_owned()) {
            return Vec::new();
        }
        if prior_chain.len() >= MAX_TRIGGER_CHAIN_DEPTH {
            return Vec::new();
        }
        let Ok(triggers) = store.triggers() else {
            return Vec::new();
        };
        let status_key = match status {
            RunStatus::Succeeded => "succeeded",
            RunStatus::Failed => "failed",
            _ => return Vec::new(),
        };
        let mut chain_base: Vec<String> = prior_chain.to_vec();
        if !chain_base.iter().any(|id| id == source_flow_id) {
            chain_base.push(source_flow_id.to_owned());
        }
        triggers
            .into_iter()
            .filter(|t| t.enabled)
            .filter_map(|t| {
                let TriggerSpec::FlowCompleted {
                    source_flow_id: want,
                    on_status,
                } = &t.spec
                else {
                    return None;
                };
                if want != source_flow_id {
                    return None;
                }
                if !(on_status.is_empty() || on_status == "any" || on_status == status_key) {
                    return None;
                }
                // Anti-cycle guard: never re-trigger a flow already visited in this chain.
                if chain_base.iter().any(|id| id == &t.flow_id) {
                    return None;
                }
                let mut next_chain = chain_base.clone();
                next_chain.push(t.flow_id.clone());
                let mut inputs = BTreeMap::new();
                inputs.insert(
                    "source_run_id".into(),
                    Value::String(source_run_id.to_owned()),
                );
                inputs.insert(
                    "source_flow_id".into(),
                    Value::String(source_flow_id.to_owned()),
                );
                inputs.insert("status".into(), Value::String(status_key.to_owned()));
                Some(FiredTrigger {
                    trigger_id: t.id.clone(),
                    flow_id: t.flow_id.clone(),
                    inputs,
                    meta: RunTriggerMeta {
                        kind: RunTriggerKind::FlowCompleted,
                        label: format!("{} ({status_key})", t.name),
                        source_run_id: Some(source_run_id.to_owned()),
                        chain: next_chain,
                    },
                })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn poll_file_watch(
        &mut self,
        root: &Path,
        trigger: &ProjectTrigger,
        directory: &str,
        pattern: &str,
        debounce: Duration,
        denied_paths: &[String],
        now: Instant,
    ) -> Vec<FiredTrigger> {
        let dir = if directory.is_empty() {
            root.to_path_buf()
        } else {
            root.join(directory)
        };
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Vec::new();
        }
        let mut current = BTreeMap::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == project::DIR {
                    continue;
                }
                let rel = if directory.is_empty() {
                    name.clone()
                } else {
                    format!("{directory}/{name}")
                };
                if is_denied_rel_path(&rel, denied_paths) {
                    continue;
                }
                if !pattern.is_empty() && !matches_glob(&name, pattern) {
                    continue;
                }
                if let Ok(meta) = fs::symlink_metadata(entry.path())
                    && !meta.file_type().is_symlink()
                    && meta.is_file()
                {
                    current.insert(rel, (meta.len(), meta.modified().ok()));
                }
            }
        }
        let Some(prev) = self.file_snapshots.get(&trigger.id).cloned() else {
            self.file_snapshots.insert(trigger.id.clone(), current);
            return Vec::new();
        };
        for (rel, sig) in &current {
            if prev.get(rel) != Some(sig) && !self.self_writes.is_recent(rel) {
                self.pending_debounce
                    .insert((trigger.id.clone(), rel.clone()), now);
            }
        }
        self.file_snapshots.insert(trigger.id.clone(), current);

        let ready_keys: Vec<(String, String)> = self
            .pending_debounce
            .iter()
            .filter(|((tid, _), ts)| {
                tid == &trigger.id && now.saturating_duration_since(**ts) >= debounce
            })
            .map(|(k, _)| k.clone())
            .collect();
        let mut fired = Vec::new();
        for key in ready_keys {
            self.pending_debounce.remove(&key);
            let rel = key.1;
            let mut inputs = BTreeMap::new();
            inputs.insert("path".into(), Value::String(rel.clone()));
            fired.push(FiredTrigger {
                trigger_id: trigger.id.clone(),
                flow_id: trigger.flow_id.clone(),
                inputs,
                meta: RunTriggerMeta {
                    kind: RunTriggerKind::FileWatch,
                    label: rel,
                    source_run_id: None,
                    chain: vec![trigger.flow_id.clone()],
                },
            });
        }
        fired
    }
}

fn matches_glob(text: &str, pattern: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let pat = pattern.trim().to_ascii_lowercase();
    if !pat.contains('*') {
        return text == pat;
    }
    let parts: Vec<&str> = pat.split('*').collect();
    let mut rest = text.as_str();
    if !parts[0].is_empty() {
        let Some(after) = rest.strip_prefix(parts[0]) else {
            return false;
        };
        rest = after;
    }
    for middle in &parts[1..parts.len() - 1] {
        if middle.is_empty() {
            continue;
        }
        let Some(idx) = rest.find(middle) else {
            return false;
        };
        rest = &rest[idx + middle.len()..];
    }
    let last = parts[parts.len() - 1];
    last.is_empty() || rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProjectTrigger, TriggerState};
    use crate::project::tests::Scratch;

    #[test]
    fn file_watch_debounces_and_ignores_self_writes() {
        let dir = Scratch::new("trigger-fw");
        let store = crate::store::tests::memory();
        let trigger = store
            .save_trigger(&ProjectTrigger {
                name: "CSV Arrival".into(),
                flow_id: "wf-1".into(),
                enabled: true,
                spec: TriggerSpec::FileWatch {
                    directory: String::new(),
                    pattern: "*.csv".into(),
                    debounce_ms: 200,
                },
                ..ProjectTrigger::default()
            })
            .unwrap();
        let ledger = SelfWriteLedger::default();
        let mut ev = TriggerEvaluator::with_ledger(ledger.clone());
        let t0 = Instant::now();
        assert!(ev.poll(&dir.0, &store, &[], t0).is_empty());

        // Self-write is ignored.
        ledger.record("auto.csv");
        fs::write(dir.0.join("auto.csv"), "a,b\n1,2\n").unwrap();
        assert!(
            ev.poll(&dir.0, &store, &[], t0 + Duration::from_millis(50))
                .is_empty()
        );
        assert!(
            ev.poll(&dir.0, &store, &[], t0 + Duration::from_millis(300))
                .is_empty()
        );

        // External write is debounced: multiple updates produce one event after debounce elapses.
        fs::write(dir.0.join("inbox.csv"), "a,b\n1,2\n").unwrap();
        assert!(
            ev.poll(&dir.0, &store, &[], t0 + Duration::from_millis(350))
                .is_empty()
        );
        fs::write(dir.0.join("inbox.csv"), "a,b\n1,2\n3,4\n").unwrap();
        assert!(
            ev.poll(&dir.0, &store, &[], t0 + Duration::from_millis(450))
                .is_empty()
        );
        let fired = ev.poll(&dir.0, &store, &[], t0 + Duration::from_millis(700));
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].trigger_id, trigger.id);
        assert_eq!(fired[0].inputs["path"], "inbox.csv");
    }

    #[test]
    fn flow_completed_prevents_cycles_and_respects_paused_state() {
        let store = crate::store::tests::memory();
        store
            .save_trigger(&ProjectTrigger {
                name: "Chain B".into(),
                flow_id: "wf-b".into(),
                enabled: true,
                spec: TriggerSpec::FlowCompleted {
                    source_flow_id: "wf-a".into(),
                    on_status: "succeeded".into(),
                },
                ..ProjectTrigger::default()
            })
            .unwrap();
        let mut ev = TriggerEvaluator::default();
        // Normal chain A -> B fires once, duplicate notification for run-1 is ignored.
        let fired = ev.on_run_finished(&store, "run-1", "wf-a", RunStatus::Succeeded, &[]);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].meta.chain, vec!["wf-a", "wf-b"]);
        assert!(
            ev.on_run_finished(&store, "run-1", "wf-a", RunStatus::Succeeded, &[])
                .is_empty()
        );

        // Cycle A -> B -> A -> B is blocked.
        let blocked = ev.on_run_finished(
            &store,
            "run-2",
            "wf-a",
            RunStatus::Succeeded,
            &["wf-b".into(), "wf-a".into()],
        );
        assert!(blocked.is_empty());

        // Paused trigger state blocks everything.
        store
            .set_trigger_state(&TriggerState {
                paused: true,
                paused_reason: Some("reopened".into()),
            })
            .unwrap();
        assert!(
            ev.on_run_finished(&store, "run-3", "wf-a", RunStatus::Succeeded, &[])
                .is_empty()
        );
    }
}
