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
use crate::run::git::step_name;
use crate::run::session::default_redactor;
use crate::run::workspace::{
    atomic_write_bytes, check_existing_path_no_symlinks, ensure_safe_dest, is_denied_rel_path,
    is_safe_rel_path,
};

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
) -> Result<(BTreeMap<String, TypedValue>, Vec<PendingFileWrite>), &'static str> {
    let mut outputs = BTreeMap::new();
    let mut changes = Vec::new();
    // The path handed on is as trusted as what it was made of.
    let (rel, rel_taint) = render_template(cfg.path.trim(), ctx, SinkKind::UrlOrPath)?;

    match cfg.op {
        FileOp::List => {
            let dir = if rel.is_empty() {
                if fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err("unsafe_path");
                }
                root.to_path_buf()
            } else {
                check_rel(&rel, denied_paths)?;
                check_existing_path_no_symlinks(root, &rel)?
            };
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
                    if entry.file_type().is_ok_and(|t| t.is_file()) {
                        files.push(Value::String(child_rel));
                    }
                }
            }
            files.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
            outputs.insert(
                "files".into(),
                TypedValue::new(ValueType::List, Value::Array(files), Taint::Listed),
            );
        }
        FileOp::Read => {
            check_rel(&rel, denied_paths)?;
            let abs = check_existing_path_no_symlinks(root, &rel)?;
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
                TypedValue::new(ValueType::File, Value::String(rel), rel_taint),
            );
        }
        FileOp::Write => {
            check_rel(&rel, denied_paths)?;
            let (content, taint) =
                render_template(&cfg.content_template, ctx, SinkKind::FileOrBody)?;
            let bytes = content.as_bytes();
            let proposed_sha = sha256_hex(bytes);
            let checked = check_existing_path_no_symlinks(root, &rel)?;
            let baseline_sha = fs::read(&checked).ok().map(|b| sha256_hex(&b));
            let status = if policy == FileOutputPolicy::RunOnly {
                FileWriteStatus::RunOnly
            } else if policy == FileOutputPolicy::AutoWrite {
                let dest = ensure_safe_dest(root, &rel)?;
                atomic_write_bytes(&dest, bytes)?;
                FileWriteStatus::Applied
            } else {
                FileWriteStatus::AwaitingReview
            };
            let artifact_rel_path = format!("artifacts/{}/{rel}", step_name(node_id));
            let art_base = format!("{}/runs/{run_id}/{artifact_rel_path}", project::DIR);
            let art_abs = ensure_safe_dest(root, &art_base)?;
            atomic_write_bytes(&art_abs, bytes)?;
            let diff: String = default_redactor()
                .text(&content)
                .chars()
                .take(2000)
                .collect();
            changes.push(PendingFileWrite {
                node_id: node_id.to_owned(),
                rel_path: rel.clone(),
                baseline_sha256: baseline_sha,
                proposed_sha256: proposed_sha,
                artifact_rel_path,
                conflict_rel_path: None,
                diff,
                status,
            });
            outputs.insert(
                "text".into(),
                TypedValue::new(ValueType::Text, Value::String(content), taint),
            );
            outputs.insert(
                "path".into(),
                TypedValue::new(ValueType::File, Value::String(rel), rel_taint),
            );
        }
    }
    Ok((outputs, changes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    #[test]
    fn a_listed_file_name_is_never_read_as_an_option() {
        let dir = Scratch::new("listed");
        for name in ["--delete", "notes.txt"] {
            fs::write(dir.0.join(name), "x").unwrap();
        }
        let cfg = FileNodeConfig {
            op: FileOp::List,
            ..FileNodeConfig::default()
        };
        let none = ExprContext::default();
        let (outputs, _) = execute_file_node(
            &dir.0,
            "run",
            "list",
            &cfg,
            FileOutputPolicy::default(),
            &[],
            &none,
        )
        .unwrap();
        let ctx = ExprContext::from_maps([("list".to_owned(), outputs)].into(), BTreeMap::new());
        let arg = |template| render_template(template, &ctx, SinkKind::CommandArg).map(|r| r.0);
        assert_eq!(arg("{{list.files[0]}}"), Err("untrusted_input"));
        assert_eq!(arg("{{list.files}}"), Err("untrusted_input"));
        assert_eq!(arg("{{list.files[1]}}"), Ok("notes.txt".into()));
        assert_eq!(
            arg("--file={{list.files[0]}}"),
            Ok("--file=--delete".into())
        );
    }
}
