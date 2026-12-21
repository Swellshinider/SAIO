//! `NodeKind::File` execution: read, write, and list JSON, CSV/TSV, TXT, and MD files safely.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::csv;
use crate::model::{
    FileFormat, FileNodeConfig, FileOp, FileOutputPolicy, FileWriteStatus, PendingFileWrite, Taint,
    TypedValue, ValueType,
};
use crate::project;
use crate::run::expr::{ExprContext, SinkKind, render_template};
use crate::run::workspace::{is_denied_rel_path, is_safe_rel_path};

const MAX_FILE_READ_BYTES: u64 = 4 * 1024 * 1024;

fn detect_format(rel: &str, cfg: FileFormat) -> FileFormat {
    if cfg != FileFormat::Auto {
        return cfg;
    }
    let lower = rel.to_ascii_lowercase();
    if lower.ends_with(".json") {
        FileFormat::Json
    } else if lower.ends_with(".csv") {
        FileFormat::Csv
    } else if lower.ends_with(".tsv") {
        FileFormat::Tsv
    } else if lower.ends_with(".md") || lower.ends_with(".markdown") {
        FileFormat::Markdown
    } else {
        FileFormat::Text
    }
}

fn check_rel(rel: &str, denied: &[String]) -> Result<(), &'static str> {
    if !is_safe_rel_path(rel) {
        return Err("unsafe_path");
    }
    if is_denied_rel_path(rel, denied) {
        return Err("denied_path");
    }
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn execute_file_node(
    root: &Path,
    run_id: &str,
    node_id: &str,
    cfg: &FileNodeConfig,
    policy: FileOutputPolicy,
    denied_paths: &[String],
    ctx: &ExprContext,
    simulate: bool,
) -> Result<(BTreeMap<String, TypedValue>, Vec<PendingFileWrite>), &'static str> {
    let mut outputs = BTreeMap::new();
    let mut changes = Vec::new();
    let (rel, _) = render_template(cfg.path.trim(), ctx, SinkKind::UrlOrPath)?;

    match cfg.op {
        FileOp::List => {
            if !rel.is_empty() {
                check_rel(&rel, denied_paths)?;
            }
            let dir = if rel.is_empty() {
                root.to_path_buf()
            } else {
                root.join(&rel)
            };
            if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err("unsafe_path");
            }
            let mut files = Vec::new();
            if let Ok(entries) = fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let child_rel = if rel.is_empty() {
                        name.clone()
                    } else {
                        format!("{rel}/{name}")
                    };
                    if name == project::DIR || is_denied_rel_path(&child_rel, denied_paths) {
                        continue;
                    }
                    if let Ok(meta) = entry.metadata()
                        && meta.is_file()
                    {
                        files.push(Value::String(child_rel));
                    }
                }
            }
            files.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            outputs.insert(
                "files".into(),
                TypedValue::new(ValueType::List, Value::Array(files), Taint::Trusted),
            );
        }
        FileOp::Read => {
            check_rel(&rel, denied_paths)?;
            let abs = root.join(&rel);
            let meta = fs::symlink_metadata(&abs).map_err(|_| "not_found")?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err("unsafe_path");
            }
            if meta.len() > MAX_FILE_READ_BYTES {
                return Err("workspace_too_large");
            }
            let text = fs::read_to_string(&abs).map_err(|_| "storage")?;
            let fmt = detect_format(&rel, cfg.format);
            let data = match fmt {
                FileFormat::Json => {
                    serde_json::from_str::<Value>(&text).map_err(|_| "transform_failed")?
                }
                FileFormat::Csv => Value::Array(csv::parse_records(&text, ',')),
                FileFormat::Tsv => Value::Array(csv::parse_records(&text, '\t')),
                FileFormat::Auto | FileFormat::Text | FileFormat::Markdown => {
                    Value::String(text.clone())
                }
            };
            outputs.insert(
                "text".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(text),
                    Taint::UntrustedExternal,
                ),
            );
            outputs.insert(
                "data".into(),
                TypedValue::new(ValueType::Json, data, Taint::UntrustedExternal),
            );
            outputs.insert(
                "path".into(),
                TypedValue::new(ValueType::File, Value::String(rel), Taint::Trusted),
            );
        }
        FileOp::Write => {
            check_rel(&rel, denied_paths)?;
            let (content, taint) = render_template(&cfg.content_template, ctx, SinkKind::Data)?;
            let bytes = content.as_bytes();
            let proposed_sha = sha256_hex(bytes);
            let dest = root.join(&rel);
            if fs::symlink_metadata(&dest).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err("unsafe_path");
            }
            let baseline_sha = fs::read(&dest).ok().map(|b| sha256_hex(&b));
            let status = if simulate || policy == FileOutputPolicy::RunOnly {
                FileWriteStatus::RunOnly
            } else if policy == FileOutputPolicy::AutoWrite {
                if let Some(parent) = dest.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&dest, bytes).map_err(|_| "storage")?;
                FileWriteStatus::Applied
            } else {
                FileWriteStatus::AwaitingReview
            };
            let artifact_rel_path = format!("artifacts/{node_id}/{rel}");
            if !simulate {
                let art_abs = root
                    .join(project::DIR)
                    .join("runs")
                    .join(run_id)
                    .join(&artifact_rel_path);
                if let Some(parent) = art_abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&art_abs, bytes);
            }
            changes.push(PendingFileWrite {
                node_id: node_id.to_owned(),
                rel_path: rel.clone(),
                baseline_sha256: baseline_sha,
                proposed_sha256: proposed_sha,
                artifact_rel_path,
                conflict_rel_path: None,
                diff: content.chars().take(2000).collect(),
                status,
            });
            outputs.insert(
                "text".into(),
                TypedValue::new(ValueType::Text, Value::String(content), taint),
            );
            outputs.insert(
                "path".into(),
                TypedValue::new(ValueType::File, Value::String(rel), Taint::Trusted),
            );
        }
    }
    Ok((outputs, changes))
}
