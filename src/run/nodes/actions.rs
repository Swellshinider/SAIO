//! External action execution (`Command`, `HttpRequest`, `GitHub`, `DiscordWebhook`) performed
//! through the runner `Backend`.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{Value, json};

use crate::model::{
    DestinationKind, GitHubOp, HttpMethod, ProjectDestination, Taint, TypedValue, ValueType,
};
use crate::run::engine::is_denied;
use crate::run::session::default_redactor;
use crate::secrets::{OsSecrets, SecretBackend};

const MAX_HTTP_BYTES: usize = 2 * 1024 * 1024;
const MAX_DISCORD_CHARS: usize = 2000;

/// Request handed to `Backend::execute_action` for external side-effecting nodes.
#[derive(Clone, Debug)]
pub enum ActionJob {
    Command {
        #[cfg_attr(not(test), allow(dead_code))]
        node_id: String,
        program: String,
        args: Vec<String>,
        cwd: PathBuf,
        denied_commands: Vec<String>,
    },
    HttpRequest {
        #[cfg_attr(not(test), allow(dead_code))]
        node_id: String,
        destination: ProjectDestination,
        project_root: PathBuf,
        method: HttpMethod,
        path: String,
        headers: BTreeMap<String, String>,
        body: Option<String>,
    },
    GitHub {
        #[cfg_attr(not(test), allow(dead_code))]
        node_id: String,
        op: GitHubOp,
        workdir: PathBuf,
        number: Option<u64>,
        title: String,
        body: String,
        branch: String,
        labels: Vec<String>,
        state: String,
    },
    DiscordWebhook {
        #[cfg_attr(not(test), allow(dead_code))]
        node_id: String,
        secret_id: String,
        project_root: PathBuf,
        message: String,
    },
}

impl ActionJob {
    #[cfg(test)]
    pub fn node_id(&self) -> &str {
        match self {
            Self::Command { node_id, .. }
            | Self::HttpRequest { node_id, .. }
            | Self::GitHub { node_id, .. }
            | Self::DiscordWebhook { node_id, .. } => node_id,
        }
    }

    pub fn kind_key(&self) -> &'static str {
        match self {
            Self::Command { .. } => "command",
            Self::HttpRequest { .. } => "http_request",
            Self::GitHub { .. } => "github",
            Self::DiscordWebhook { .. } => "discord_webhook",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::Command { program, args, .. } => {
                default_redactor().text(&format!("{program} {}", args.join(" ")))
            }
            Self::HttpRequest { method, path, .. } => {
                default_redactor().text(&format!("{} {path}", method.as_str()))
            }
            Self::GitHub { op, number, .. } => match number {
                Some(n) => format!("{} #{n}", op.key()),
                None => op.key().to_owned(),
            },
            Self::DiscordWebhook { message, .. } => {
                default_redactor().text(&message.chars().take(120).collect::<String>())
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ActionResult {
    pub outputs: BTreeMap<String, TypedValue>,
    pub external_ref: Option<String>,
    pub preview: String,
}

/// Validates that `url` is a real Discord webhook HTTPS endpoint.
pub fn is_valid_discord_webhook_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("https://discord.com/api/webhooks/")
        || trimmed.starts_with("https://discordapp.com/api/webhooks/")
}

/// Joins destination `base_url` with a relative `path`, refusing cross-origin escapes.
pub fn join_destination_url(base_url: &str, rel_path: &str) -> Result<String, &'static str> {
    let base = base_url.trim().trim_end_matches('/');
    if !base.starts_with("https://") && !base.starts_with("http://") {
        return Err("policy_denied");
    }
    let rel = rel_path.trim();
    if rel.starts_with("http://")
        || rel.starts_with("https://")
        || rel.starts_with("//")
        || rel.contains("..")
    {
        return Err("destination_not_allowed");
    }
    if rel.is_empty() {
        Ok(base.to_owned())
    } else if rel.starts_with('/') {
        Ok(format!("{base}{rel}"))
    } else {
        Ok(format!("{base}/{rel}"))
    }
}

/// Executes an `ActionJob` on the host using the supplied `SecretBackend`.
pub fn execute_real_action(
    job: &ActionJob,
    secrets: &dyn SecretBackend,
) -> Result<ActionResult, &'static str> {
    match job {
        ActionJob::Command {
            program,
            args,
            cwd,
            denied_commands,
            ..
        } => {
            let line = format!("{program} {}", args.join(" "));
            if program.trim().is_empty() {
                return Err("command_unsupported");
            }
            if is_denied(&line, denied_commands) {
                return Err("command_denied");
            }
            let output = Command::new(program)
                .args(args)
                .current_dir(cwd)
                .output()
                .map_err(|_| "command_missing")?;
            let redactor = default_redactor();
            let stdout = redactor.text(&String::from_utf8_lossy(&output.stdout));
            let stderr = redactor.text(&String::from_utf8_lossy(&output.stderr));
            let code = output.status.code().unwrap_or(-1);
            let mut outputs = BTreeMap::new();
            outputs.insert(
                "stdout".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(stdout.clone()),
                    Taint::UntrustedExternal,
                ),
            );
            outputs.insert(
                "stderr".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(stderr),
                    Taint::UntrustedExternal,
                ),
            );
            outputs.insert(
                "exit_code".into(),
                TypedValue::new(ValueType::Number, Value::from(code), Taint::Trusted),
            );
            if !output.status.success() {
                return Err("tests_failed");
            }
            Ok(ActionResult {
                outputs,
                external_ref: None,
                preview: stdout.chars().take(500).collect(),
            })
        }
        ActionJob::HttpRequest {
            destination,
            project_root,
            method,
            path,
            headers,
            body,
            ..
        } => {
            let DestinationKind::HttpApi {
                base_url,
                allowed_methods,
                secret_id,
                auth_header,
            } = &destination.kind
            else {
                return Err("destination_not_allowed");
            };
            if !destination.enabled
                || (!allowed_methods.is_empty() && !allowed_methods.contains(method))
            {
                return Err("destination_not_allowed");
            }
            let url = join_destination_url(base_url, path)?;
            let agent = ureq::Agent::config_builder()
                .max_redirects(0)
                .build()
                .new_agent();
            let secret_val = match secret_id {
                Some(id) if !id.is_empty() => {
                    Some(secrets.get(project_root, id).map_err(|e| match e.code() {
                        "secret_not_found" => "secret_not_found",
                        _ => "secrets_unavailable",
                    })?)
                }
                _ => None,
            };
            let resp = match method {
                HttpMethod::Get => {
                    let mut r = agent.get(&url);
                    for (k, v) in headers {
                        r = r.header(k, v);
                    }
                    if let (Some(val), header) = (&secret_val, auth_header.trim()) {
                        let name = if header.is_empty() {
                            "Authorization"
                        } else {
                            header
                        };
                        r = r.header(name, val);
                    }
                    r.call()
                }
                HttpMethod::Delete => {
                    let mut r = agent.delete(&url);
                    for (k, v) in headers {
                        r = r.header(k, v);
                    }
                    if let (Some(val), header) = (&secret_val, auth_header.trim()) {
                        let name = if header.is_empty() {
                            "Authorization"
                        } else {
                            header
                        };
                        r = r.header(name, val);
                    }
                    r.call()
                }
                HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch => {
                    let mut r = match method {
                        HttpMethod::Post => agent.post(&url),
                        HttpMethod::Put => agent.put(&url),
                        _ => agent.patch(&url),
                    };
                    for (k, v) in headers {
                        r = r.header(k, v);
                    }
                    if let (Some(val), header) = (&secret_val, auth_header.trim()) {
                        let name = if header.is_empty() {
                            "Authorization"
                        } else {
                            header
                        };
                        r = r.header(name, val);
                    }
                    let payload = body.as_deref().unwrap_or("");
                    r.send(payload)
                }
            }
            .map_err(|_| "http_failed")?;
            let status = resp.status().as_u16();
            let mut raw = Vec::new();
            resp.into_body()
                .into_reader()
                .take((MAX_HTTP_BYTES + 1) as u64)
                .read_to_end(&mut raw)
                .map_err(|_| "http_failed")?;
            if raw.len() > MAX_HTTP_BYTES {
                return Err("response_too_large");
            }
            let text = default_redactor().text(&String::from_utf8_lossy(&raw));
            let parsed_json = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
            let ok = (200..300).contains(&status);
            let mut outputs = BTreeMap::new();
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(status), Taint::Trusted),
            );
            outputs.insert(
                "ok".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(ok), Taint::Trusted),
            );
            outputs.insert(
                "body".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(text.clone()),
                    Taint::UntrustedExternal,
                ),
            );
            outputs.insert(
                "json".into(),
                TypedValue::new(ValueType::Json, parsed_json, Taint::UntrustedExternal),
            );
            Ok(ActionResult {
                outputs,
                external_ref: Some(format!("{status} {}", method.as_str())),
                preview: text.chars().take(500).collect(),
            })
        }
        ActionJob::GitHub {
            op,
            workdir,
            number,
            title,
            body,
            branch,
            labels,
            state,
            ..
        } => {
            let mut args: Vec<String> = Vec::new();
            match op {
                GitHubOp::GetIssue => {
                    let n = number.ok_or("flow_invalid")?;
                    args.extend([
                        "issue".into(),
                        "view".into(),
                        n.to_string(),
                        "--json".into(),
                        "number,title,url,state,body".into(),
                    ]);
                }
                GitHubOp::CreateIssue => {
                    args.extend([
                        "issue".into(),
                        "create".into(),
                        "--title".into(),
                        title.clone(),
                        "--body".into(),
                        body.clone(),
                    ]);
                    for lbl in labels {
                        if !lbl.trim().is_empty() {
                            args.push("--label".into());
                            args.push(lbl.trim().to_owned());
                        }
                    }
                }
                GitHubOp::UpdateIssue => {
                    let n = number.ok_or("flow_invalid")?;
                    args.extend(["issue".into(), "edit".into(), n.to_string()]);
                    if !title.is_empty() {
                        args.push("--title".into());
                        args.push(title.clone());
                    }
                    if !body.is_empty() {
                        args.push("--body".into());
                        args.push(body.clone());
                    }
                    if state == "closed" {
                        args = vec!["issue".into(), "close".into(), n.to_string()];
                    }
                }
                GitHubOp::AddComment => {
                    let n = number.ok_or("flow_invalid")?;
                    args.extend([
                        "issue".into(),
                        "comment".into(),
                        n.to_string(),
                        "--body".into(),
                        body.clone(),
                    ]);
                }
                GitHubOp::CreateBranch => {
                    if branch.trim().is_empty() {
                        return Err("flow_invalid");
                    }
                    let out = Command::new("git")
                        .args(["checkout", "-b", branch.trim()])
                        .current_dir(workdir)
                        .output()
                        .map_err(|_| "git_missing")?;
                    if !out.status.success() {
                        return Err("git_failed");
                    }
                    let mut outputs = BTreeMap::new();
                    outputs.insert(
                        "json".into(),
                        TypedValue::new(
                            ValueType::Json,
                            json!({ "branch": branch.trim() }),
                            Taint::Trusted,
                        ),
                    );
                    return Ok(ActionResult {
                        outputs,
                        external_ref: Some(branch.trim().to_owned()),
                        preview: format!("created branch {}", branch.trim()),
                    });
                }
                GitHubOp::OpenPr => {
                    args.extend([
                        "pr".into(),
                        "create".into(),
                        "--title".into(),
                        title.clone(),
                        "--body".into(),
                        body.clone(),
                    ]);
                }
                GitHubOp::GetPrChecks => {
                    let target = number
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| branch.clone());
                    args.extend([
                        "pr".into(),
                        "checks".into(),
                        target,
                        "--json".into(),
                        "name,state".into(),
                    ]);
                }
                GitHubOp::MergePr => {
                    let n = number.ok_or("flow_invalid")?;
                    args.extend(["pr".into(), "merge".into(), n.to_string(), "--merge".into()]);
                }
            }
            let output = Command::new("gh")
                .args(&args)
                .current_dir(workdir)
                .output()
                .map_err(|_| "gh_missing")?;
            if !output.status.success() {
                return Err("pr_failed");
            }
            let stdout = default_redactor().text(&String::from_utf8_lossy(&output.stdout));
            let parsed = serde_json::from_str::<Value>(&stdout).unwrap_or(Value::Null);
            let mut outputs = BTreeMap::new();
            outputs.insert(
                "json".into(),
                TypedValue::new(ValueType::Json, parsed.clone(), Taint::UntrustedExternal),
            );
            let trimmed = stdout.trim();
            if let Some(url) = parsed
                .get("url")
                .and_then(Value::as_str)
                .or_else(|| trimmed.starts_with("https://").then_some(trimmed))
            {
                let key = if matches!(op, GitHubOp::OpenPr | GitHubOp::MergePr) {
                    "pr_url"
                } else {
                    "issue_url"
                };
                outputs.insert(
                    key.into(),
                    TypedValue::new(
                        ValueType::Text,
                        Value::String(url.to_owned()),
                        Taint::UntrustedExternal,
                    ),
                );
            }
            if let Some(n) = parsed.get("number").and_then(Value::as_u64).or(*number) {
                let key = if matches!(
                    op,
                    GitHubOp::OpenPr | GitHubOp::GetPrChecks | GitHubOp::MergePr
                ) {
                    "pr_number"
                } else {
                    "issue_number"
                };
                outputs.insert(
                    key.into(),
                    TypedValue::new(ValueType::Number, Value::from(n), Taint::Trusted),
                );
            }
            if matches!(op, GitHubOp::MergePr) {
                outputs.insert(
                    "merged".into(),
                    TypedValue::new(ValueType::Boolean, Value::Bool(true), Taint::Trusted),
                );
            }
            Ok(ActionResult {
                outputs,
                external_ref: Some(trimmed.chars().take(120).collect()),
                preview: stdout.chars().take(500).collect(),
            })
        }
        ActionJob::DiscordWebhook {
            secret_id,
            project_root,
            message,
            ..
        } => {
            let webhook = secrets
                .get(project_root, secret_id)
                .map_err(|e| match e.code() {
                    "secret_not_found" => "secret_not_found",
                    _ => "secrets_unavailable",
                })?;
            if !is_valid_discord_webhook_url(&webhook) {
                return Err("invalid_webhook_url");
            }
            let safe_msg: String = default_redactor()
                .text(message)
                .chars()
                .take(MAX_DISCORD_CHARS)
                .collect();
            let payload = json!({ "content": safe_msg }).to_string();
            let agent = ureq::Agent::config_builder()
                .max_redirects(0)
                .build()
                .new_agent();
            let resp = agent
                .post(webhook.trim())
                .header("Content-Type", "application/json")
                .send(payload.as_str())
                .map_err(|_| "http_failed")?;
            let status = resp.status().as_u16();
            let sent = (200..300).contains(&status);
            let mut outputs = BTreeMap::new();
            outputs.insert(
                "sent".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(sent), Taint::Trusted),
            );
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(status), Taint::Trusted),
            );
            outputs.insert(
                "preview".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(safe_msg.clone()),
                    Taint::Trusted,
                ),
            );
            Ok(ActionResult {
                outputs,
                external_ref: Some(format!("discord:{status}")),
                preview: safe_msg,
            })
        }
    }
}

/// Convenience wrapper using the OS secret store.
pub fn execute_action_os(job: &ActionJob) -> Result<ActionResult, &'static str> {
    execute_real_action(job, &OsSecrets)
}

/// Produces deterministic fake outputs when debugging with `simulate_external = true`.
pub fn simulate_action(job: &ActionJob) -> ActionResult {
    let mut outputs = BTreeMap::new();
    let preview = match job {
        ActionJob::Command { program, args, .. } => {
            let p = format!("[simulated] {program} {}", args.join(" "));
            outputs.insert(
                "stdout".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            outputs.insert(
                "stderr".into(),
                TypedValue::new(
                    ValueType::Text,
                    Value::String(String::new()),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "exit_code".into(),
                TypedValue::new(ValueType::Number, Value::from(0), Taint::Trusted),
            );
            p
        }
        ActionJob::HttpRequest { method, path, .. } => {
            let p = format!("[simulated] {} {path}", method.as_str());
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(200), Taint::Trusted),
            );
            outputs.insert(
                "ok".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(true), Taint::Trusted),
            );
            outputs.insert(
                "body".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            outputs.insert(
                "json".into(),
                TypedValue::new(
                    ValueType::Json,
                    json!({ "simulated": true }),
                    Taint::Trusted,
                ),
            );
            p
        }
        ActionJob::GitHub { op, number, .. } => {
            let p = format!("[simulated] github {}", op.key());
            let n = number.unwrap_or(42);
            outputs.insert(
                "issue_number".into(),
                TypedValue::new(ValueType::Number, Value::from(n), Taint::Trusted),
            );
            outputs.insert(
                "pr_number".into(),
                TypedValue::new(ValueType::Number, Value::from(n), Taint::Trusted),
            );
            outputs.insert(
                "pr_url".into(),
                TypedValue::new(
                    ValueType::Pr,
                    Value::String(format!("https://github.com/example/repo/pull/{n}")),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "ci_status".into(),
                TypedValue::new(
                    ValueType::CiStatus,
                    Value::String("passed".into()),
                    Taint::Trusted,
                ),
            );
            outputs.insert(
                "merged".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(false), Taint::Trusted),
            );
            p
        }
        ActionJob::DiscordWebhook { message, .. } => {
            let p = format!("[simulated] discord: {message}");
            outputs.insert(
                "sent".into(),
                TypedValue::new(ValueType::Boolean, Value::Bool(true), Taint::Trusted),
            );
            outputs.insert(
                "status".into(),
                TypedValue::new(ValueType::Number, Value::from(204), Taint::Trusted),
            );
            outputs.insert(
                "preview".into(),
                TypedValue::new(ValueType::Text, Value::String(p.clone()), Taint::Trusted),
            );
            p
        }
    };
    ActionResult {
        outputs,
        external_ref: Some("simulated".into()),
        preview,
    }
}
