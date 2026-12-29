//! Dynamic model and per-model reasoning effort discovery for native clients.
//!
//! No model turn ever runs. Each client is started in a neutral SAIO-owned folder with
//! maximum isolation (matching `src/run/usage.rs` and `docs/security/agent-processes.md`),
//! queried for its available models, and immediately stopped. All text returned by the
//! client is treated as untrusted, sanitized, validated with `agent::safe_model`, and bounded.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::agent::{self, Client, antigravity};
use super::session::{default_redactor, sanitize_line};
use crate::model::{EffortModelVariant, ProviderModel, ReasoningEffort};

/// Maximum number of models accepted from a single client response.
pub const MAX_MODELS: usize = 64;
const MAX_DISPLAY_CHARS: usize = 60;
/// Client start-up through npm shims or `agy` token renewal can take several seconds.
const TIMEOUT: Duration = Duration::from_secs(45);

/// Runs model discovery on a background thread. Returns an empty list on failure or in tests.
pub fn spawn_discover(provider_id: &str, projects: &[PathBuf]) -> Receiver<Vec<ProviderModel>> {
    let (sender, receiver) = mpsc::channel();
    let client =
        Client::for_provider(provider_id).filter(|_| !crate::providers::is_local(provider_id));
    let projects = projects.to_vec();
    std::thread::spawn(move || {
        // No test ever starts a real client.
        let models = match client {
            Some(client) if !cfg!(test) => discover(client, &projects),
            _ => Vec::new(),
        };
        let _ = sender.send(models);
    });
    receiver
}

/// Synchronously discovers models from a native client. Never runs in `cfg!(test)`.
pub(crate) fn discover(client: Client, projects: &[PathBuf]) -> Vec<ProviderModel> {
    if cfg!(test) {
        return Vec::new();
    }
    let Some(dir) = folder() else {
        return Vec::new();
    };
    let mut excluded = projects.to_vec();
    excluded.push(dir.clone());
    let Some((program, env)) = super::backend::app_client(client, &excluded) else {
        return Vec::new();
    };
    let Some(args) = args(client, &dir) else {
        return Vec::new();
    };
    if program.shim && !args.iter().all(|a| agent::shim_safe(a)) {
        return Vec::new();
    }
    let args: Vec<_> = args.into_iter().map(Into::into).collect();
    let Ok((wire, output)) = super::session_wire::spawn(&program.path, &args, &dir, &env) else {
        return Vec::new();
    };
    let (lines, replies) = mpsc::channel();
    super::session_wire::read(
        output,
        wire.clone(),
        move |value| {
            let _ = lines.send(value);
        },
        |_, _| {},
    );
    let until = Instant::now() + TIMEOUT;
    let wait = |wanted: &dyn Fn(&Value) -> bool| loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break None;
        }
        match replies.recv_timeout(left) {
            Ok(value) if wanted(&value) => break Some(value),
            Ok(_) => {}
            Err(_) => break None,
        }
    };
    let models = match client {
        Client::ClaudeCode => {
            let init = json!({
                "type": "control_request",
                "request_id": "saio-init",
                "request": {"subtype": "initialize"}
            });
            if wire.send(&init).is_ok() {
                wait(&|v| {
                    v["type"] == "control_response" && v["response"]["request_id"] == "saio-init"
                })
                .map(|v| parse_claude_init(&v))
                .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
        Client::Codex => (|| -> Option<Vec<ProviderModel>> {
            let replied = |v: &Value, id: u64| v["id"] == id && v.get("method").is_none();
            wire.send(&json!({
                "id": 1,
                "method": "initialize",
                "params": {"clientInfo": {"name": "saio", "version": env!("CARGO_PKG_VERSION")}}
            }))
            .ok()?;
            wait(&|v| replied(v, 1))?;
            wire.send(&json!({"method": "initialized"})).ok()?;
            wire.send(&json!({"id": 2, "method": "model/list", "params": {}}))
                .ok()?;
            let reply = wait(&|v| replied(v, 2))?;
            Some(parse_codex_list(&reply))
        })()
        .unwrap_or_default(),
        Client::Antigravity => (|| -> Option<Vec<ProviderModel>> {
            let replied = |v: &Value, id: u64| v["id"] == id && v.get("method").is_none();
            wire.send(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false,
                    }
                }
            }))
            .ok()?;
            let init = wait(&|v| replied(v, 1))?;
            if init["result"]["protocolVersion"] != 1 {
                return None;
            }
            wire.send(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "session/new",
                "params": {"cwd": dir.to_string_lossy(), "mcpServers": []}
            }))
            .ok()?;
            let started = wait(&|v| replied(v, 2))?;
            let result = started.get("result")?;
            Some(parse_antigravity_session(result))
        })()
        .unwrap_or_default(),
    };
    wire.kill();
    models
}

/// An empty SAIO-owned folder so no user or repository hooks are loaded.
fn folder() -> Option<PathBuf> {
    let dir = crate::project::app_db_path()?.parent()?.join("model-query");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn args(client: Client, dir: &std::path::Path) -> Option<Vec<String>> {
    match client {
        Client::ClaudeCode => Some(
            [
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--restricted",
                "--setting-sources=",
                "--strict-mcp-config",
                "--disable-slash-commands",
                "--no-session-persistence",
                "--tools=",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
        Client::Codex => Some(
            std::iter::once("app-server")
                .chain(agent::CODEX_OFF.iter().flat_map(|f| ["--disable", *f]))
                .map(str::to_owned)
                .collect(),
        ),
        Client::Antigravity => {
            let home = dir.join("agy");
            let denied = antigravity::denied_tools(false, false, false, false, false);
            antigravity::write_home(
                &home,
                &antigravity::settings("strict", &[], &[]),
                Some(&antigravity::hooks(&denied)),
                None,
            )
            .ok()?;
            // Relative to `dir` (the spawned process's working directory), so it stays shim-safe
            // even when the app config directory contains spaces or backslashes.
            Some(vec!["acp".into(), "--gemini-dir=agy".into()])
        }
    }
}

// ---- Parsers ---------------------------------------------------------------

fn clean_display(raw: Option<&str>, fallback: &str) -> String {
    let redactor = default_redactor();
    raw.map(|text| sanitize_line(&redactor, text, MAX_DISPLAY_CHARS))
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| sanitize_line(&redactor, fallback, MAX_DISPLAY_CHARS))
}

fn choose_default_effort(
    preferred: Option<ReasoningEffort>,
    supported: &[ReasoningEffort],
) -> Option<ReasoningEffort> {
    if supported.is_empty() {
        return None;
    }
    if let Some(level) = preferred.filter(|e| supported.contains(e)) {
        return Some(level);
    }
    for candidate in [ReasoningEffort::Medium, ReasoningEffort::High] {
        if supported.contains(&candidate) {
            return Some(candidate);
        }
    }
    supported.first().copied()
}

fn dedup_efforts(iter: impl IntoIterator<Item = ReasoningEffort>) -> Vec<ReasoningEffort> {
    let mut out = Vec::new();
    for level in iter {
        if level != ReasoningEffort::Default && !out.contains(&level) {
            out.push(level);
        }
    }
    out.sort_by_key(|e| e.order());
    out
}

/// Parses Claude Code's `initialize` `control_response` (`.response.response.models[]`).
pub(crate) fn parse_claude_init(reply: &Value) -> Vec<ProviderModel> {
    let Some(entries) = reply["response"]["response"]["models"].as_array() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        if models.len() >= MAX_MODELS {
            break;
        }
        let value = entry["value"].as_str().map(str::trim).unwrap_or("");
        let resolved = entry["resolvedModel"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && agent::safe_model(s));
        let id = if value.eq_ignore_ascii_case("default") {
            match resolved {
                Some(r) => r,
                None => continue,
            }
        } else if let Some(r) = resolved {
            r
        } else if !value.is_empty() && agent::safe_model(value) {
            value
        } else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let display_name = clean_display(entry["displayName"].as_str(), id);
        let supported_efforts = if entry["supportsEffort"].as_bool() == Some(false) {
            Vec::new()
        } else {
            dedup_efforts(
                entry["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter_map(ReasoningEffort::from_wire),
            )
        };
        let raw_default = entry["defaultEffortLevel"]
            .as_str()
            .or_else(|| entry["defaultEffort"].as_str())
            .and_then(ReasoningEffort::from_wire);
        let default_effort = choose_default_effort(raw_default, &supported_efforts);
        models.push(ProviderModel {
            id: id.to_owned(),
            display_name,
            supported_efforts,
            default_effort,
            effort_models: Vec::new(),
        });
    }
    models
}

/// Parses Codex `app-server` `model/list` response (`result.data[]`).
pub(crate) fn parse_codex_list(reply: &Value) -> Vec<ProviderModel> {
    let Some(entries) = reply["result"]["data"].as_array() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        if models.len() >= MAX_MODELS {
            break;
        }
        if entry["hidden"].as_bool() == Some(true) {
            continue;
        }
        let Some(id) = entry["id"]
            .as_str()
            .or_else(|| entry["model"].as_str())
            .map(str::trim)
            .filter(|s| {
                !s.is_empty() && !s.eq_ignore_ascii_case("default") && agent::safe_model(s)
            })
        else {
            continue;
        };
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let display_name = clean_display(
            entry["displayName"]
                .as_str()
                .or_else(|| entry["name"].as_str()),
            id,
        );
        let supported_efforts = dedup_efforts(
            entry["supportedReasoningEfforts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| {
                    item["reasoningEffort"]
                        .as_str()
                        .or_else(|| item.as_str())
                        .and_then(ReasoningEffort::from_wire)
                }),
        );
        let raw_default = entry["defaultReasoningEffort"]
            .as_str()
            .and_then(ReasoningEffort::from_wire);
        let default_effort = choose_default_effort(raw_default, &supported_efforts);
        models.push(ProviderModel {
            id: id.to_owned(),
            display_name,
            supported_efforts,
            default_effort,
            effort_models: Vec::new(),
        });
    }
    models
}

/// Splits an effort-suffixed model ID like `gemini-4-neon-high` into `("gemini-4-neon", High)`.
pub(crate) fn split_effort_suffix(model_id: &str) -> Option<(&str, ReasoningEffort)> {
    // Check `-xhigh` before `-high`.
    const SUFFIXES: [(&str, ReasoningEffort); 5] = [
        ("-xhigh", ReasoningEffort::XHigh),
        ("-high", ReasoningEffort::High),
        ("-medium", ReasoningEffort::Medium),
        ("-low", ReasoningEffort::Low),
        ("-max", ReasoningEffort::Max),
    ];
    let lower = model_id.to_ascii_lowercase();
    for (suffix, effort) in SUFFIXES {
        if lower.ends_with(suffix) && model_id.len() > suffix.len() {
            let base = &model_id[..model_id.len() - suffix.len()];
            if !base.is_empty() && agent::safe_model(base) {
                return Some((base, effort));
            }
        }
    }
    None
}

/// True when `model_id` already encodes a reasoning effort suffix (e.g. `gemini-4-neon-high`).
pub(crate) fn has_effort_suffix(model_id: &str) -> bool {
    split_effort_suffix(model_id).is_some()
}

/// Strips a trailing effort qualifier such as `" (High)"` or `" - Medium"` from a display name.
fn strip_effort_from_display(name: &str) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_ascii_lowercase();
    for suffix in [
        " (extra high)",
        " (xhigh)",
        " (high)",
        " (medium)",
        " (low)",
        " (max)",
        " - extra high",
        " - xhigh",
        " - high",
        " - medium",
        " - low",
        " - max",
        " extra high",
        " xhigh",
        " high",
        " medium",
        " low",
        " max",
    ] {
        if lower.ends_with(suffix) && trimmed.len() > suffix.len() {
            return trimmed[..trimmed.len() - suffix.len()].trim().to_owned();
        }
    }
    trimmed.to_owned()
}

/// Parses ACP `configOptions` for a `thought_level` / `reasoning_effort` option.
fn parse_acp_thought_option(result: &Value) -> (Vec<ReasoningEffort>, Option<ReasoningEffort>) {
    let Some(options) = result["configOptions"].as_array() else {
        return (Vec::new(), None);
    };
    let Some(opt) = options.iter().find(|o| {
        o["category"].as_str() == Some("thought_level")
            || matches!(
                o["id"].as_str(),
                Some("thought_level" | "reasoning_effort" | "effort")
            )
    }) else {
        return (Vec::new(), None);
    };
    let supported = dedup_efforts(
        opt["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["value"].as_str().or_else(|| c["id"].as_str()))
            .filter_map(ReasoningEffort::from_wire),
    );
    let current = opt["currentValue"]
        .as_str()
        .and_then(ReasoningEffort::from_wire);
    let default_effort = choose_default_effort(current, &supported);
    (supported, default_effort)
}

/// Parses Antigravity ACP `session/new` result (`models.availableModels` and `configOptions`),
/// grouping effort-suffixed variants (e.g. `gemini-4-neon-{low,medium,high,xhigh}`) under
/// their base model ID (`gemini-4-neon`) with exact variant mappings.
pub(crate) fn parse_antigravity_session(result: &Value) -> Vec<ProviderModel> {
    let Some(entries) = result["models"]["availableModels"].as_array() else {
        return Vec::new();
    };
    let current_model_id = result["models"]["currentModelId"]
        .as_str()
        .map(str::trim)
        .unwrap_or("");
    let (config_efforts, config_default) = parse_acp_thought_option(result);

    let mut order: Vec<String> = Vec::new();
    let mut models: std::collections::HashMap<String, ProviderModel> =
        std::collections::HashMap::new();

    for entry in entries {
        let Some(raw_id) = entry["modelId"]
            .as_str()
            .or_else(|| entry["id"].as_str())
            .map(str::trim)
            .filter(|s| {
                !s.is_empty() && !s.eq_ignore_ascii_case("default") && agent::safe_model(s)
            })
        else {
            continue;
        };
        let raw_name = entry["name"]
            .as_str()
            .or_else(|| entry["displayName"].as_str());

        if let Some((base_id, effort)) = split_effort_suffix(raw_id) {
            if !models.contains_key(base_id) {
                if order.len() >= MAX_MODELS {
                    continue;
                }
                let cleaned_name = raw_name
                    .map(strip_effort_from_display)
                    .filter(|s| !s.is_empty());
                let display_name = clean_display(cleaned_name.as_deref(), base_id);
                order.push(base_id.to_owned());
                models.insert(
                    base_id.to_owned(),
                    ProviderModel {
                        id: base_id.to_owned(),
                        display_name,
                        supported_efforts: Vec::new(),
                        default_effort: None,
                        effort_models: Vec::new(),
                    },
                );
            }
            if let Some(group) = models.get_mut(base_id) {
                if !group.supported_efforts.contains(&effort) {
                    group.supported_efforts.push(effort);
                }
                if !group.effort_models.iter().any(|v| v.effort == effort) {
                    group.effort_models.push(EffortModelVariant {
                        effort,
                        model_id: raw_id.to_owned(),
                    });
                }
                if raw_id == current_model_id {
                    group.default_effort = Some(effort);
                }
            }
        } else {
            if models.contains_key(raw_id) || order.len() >= MAX_MODELS {
                continue;
            }
            let display_name = clean_display(raw_name, raw_id);
            order.push(raw_id.to_owned());
            models.insert(
                raw_id.to_owned(),
                ProviderModel {
                    id: raw_id.to_owned(),
                    display_name,
                    supported_efforts: config_efforts.clone(),
                    default_effort: config_default,
                    effort_models: Vec::new(),
                },
            );
        }
    }

    order
        .into_iter()
        .filter_map(|id| {
            let mut model = models.remove(&id)?;
            if !model.effort_models.is_empty() {
                model.supported_efforts.sort_by_key(|e| e.order());
                model.effort_models.sort_by_key(|v| v.effort.order());
                model.default_effort =
                    choose_default_effort(model.default_effort, &model.supported_efforts);
            }
            Some(model)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_claude_init_models_and_efforts() {
        let reply = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": "saio-init",
                "response": {
                    "models": [
                        {
                            "value": "default",
                            "displayName": "Default (recommended)",
                            "supportedEffortLevels": ["low", "medium", "high"]
                        },
                        {
                            "value": "opus",
                            "resolvedModel": "claude-opus-4-6",
                            "displayName": "Claude Opus 4.6",
                            "supportsEffort": true,
                            "supportedEffortLevels": ["low", "medium", "high", "max"],
                            "defaultEffortLevel": "high"
                        },
                        {
                            "value": "claude-sonnet-4-6",
                            "displayName": "Claude Sonnet 4.6",
                            "supportsEffort": true,
                            "supportedEffortLevels": ["low", "medium", "high"],
                            "defaultEffort": "medium"
                        },
                        {
                            "value": "claude-haiku-4-5",
                            "displayName": "Claude Haiku 4.5",
                            "supportsEffort": false,
                            "supportedEffortLevels": ["low"]
                        },
                        {
                            "value": "bad model with spaces",
                            "displayName": "Unsafe"
                        }
                    ]
                }
            }
        });
        let models = parse_claude_init(&reply);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "claude-opus-4-6");
        assert_eq!(models[0].display_name, "Claude Opus 4.6");
        assert_eq!(
            models[0].supported_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::Max
            ]
        );
        assert_eq!(models[0].default_effort, Some(ReasoningEffort::High));

        assert_eq!(models[1].id, "claude-sonnet-4-6");
        assert_eq!(
            models[1].supported_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High
            ]
        );
        assert_eq!(models[1].default_effort, Some(ReasoningEffort::Medium));

        assert_eq!(models[2].id, "claude-haiku-4-5");
        assert!(models[2].supported_efforts.is_empty());
        assert_eq!(models[2].default_effort, None);
    }

    #[test]
    fn parses_codex_model_list_ignoring_hidden_and_default() {
        let reply = json!({
            "id": 2,
            "result": {
                "data": [
                    {
                        "id": "gpt-5.4",
                        "displayName": "GPT-5.4",
                        "hidden": false,
                        "defaultReasoningEffort": "medium",
                        "supportedReasoningEfforts": [
                            {"reasoningEffort": "low", "description": "Fast"},
                            {"reasoningEffort": "medium", "description": "Balanced"},
                            {"reasoningEffort": "high", "description": "Deep"},
                            {"reasoningEffort": "xhigh", "description": "Extra deep"}
                        ]
                    },
                    {
                        "id": "gpt-5.4-mini",
                        "name": "GPT-5.4 Mini",
                        "hidden": false,
                        "supportedReasoningEfforts": []
                    },
                    {
                        "id": "internal-hidden",
                        "displayName": "Hidden",
                        "hidden": true
                    },
                    {
                        "id": "default",
                        "displayName": "Default",
                        "hidden": false
                    }
                ]
            }
        });
        let models = parse_codex_list(&reply);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-5.4");
        assert_eq!(models[0].display_name, "GPT-5.4");
        assert_eq!(
            models[0].supported_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::XHigh
            ]
        );
        assert_eq!(models[0].default_effort, Some(ReasoningEffort::Medium));

        assert_eq!(models[1].id, "gpt-5.4-mini");
        assert_eq!(models[1].display_name, "GPT-5.4 Mini");
        assert!(models[1].supported_efforts.is_empty());
        assert_eq!(models[1].default_effort, None);
    }

    #[test]
    fn groups_antigravity_effort_suffixed_models_and_resolves_variants() {
        let result = json!({
            "sessionId": "s-1",
            "models": {
                "currentModelId": "gemini-4-neon-high",
                "availableModels": [
                    {"modelId": "gemini-4-neon-xhigh", "name": "Gemini 4 Neon (XHigh)"},
                    {"modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)"},
                    {"modelId": "gemini-4-neon-medium", "name": "Gemini 4 Neon (Medium)"},
                    {"modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)"},
                    {"modelId": "gemini-4-carbon-medium", "name": "Gemini 4 Carbon (Medium)"},
                    {"modelId": "gemini-4-carbon-high", "name": "Gemini 4 Carbon (High)"},
                    {"modelId": "gemini-3-flash", "name": "Gemini 3 Flash"},
                    {"modelId": "default", "name": "Default"}
                ]
            }
        });
        let models = parse_antigravity_session(&result);
        assert_eq!(models.len(), 3);

        let neon = &models[0];
        assert_eq!(neon.id, "gemini-4-neon");
        assert_eq!(neon.display_name, "Gemini 4 Neon");
        assert_eq!(
            neon.supported_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::XHigh
            ]
        );
        assert_eq!(neon.default_effort, Some(ReasoningEffort::High));
        assert_eq!(
            neon.resolve_model_id(ReasoningEffort::Low),
            "gemini-4-neon-low"
        );
        assert_eq!(
            neon.resolve_model_id(ReasoningEffort::High),
            "gemini-4-neon-high"
        );
        assert_eq!(
            neon.resolve_model_id(ReasoningEffort::XHigh),
            "gemini-4-neon-xhigh"
        );
        assert_eq!(
            neon.resolve_model_id(ReasoningEffort::Max),
            "gemini-4-neon-xhigh"
        );
        assert!(neon.matches_model_id("gemini-4-neon"));
        assert!(neon.matches_model_id("gemini-4-neon-medium"));

        let carbon = &models[1];
        assert_eq!(carbon.id, "gemini-4-carbon");
        assert_eq!(carbon.display_name, "Gemini 4 Carbon");
        assert_eq!(
            carbon.supported_efforts,
            vec![ReasoningEffort::Medium, ReasoningEffort::High]
        );
        assert_eq!(carbon.default_effort, Some(ReasoningEffort::Medium));
        assert_eq!(
            carbon.resolve_model_id(ReasoningEffort::Low),
            "gemini-4-carbon-medium"
        );

        let flash = &models[2];
        assert_eq!(flash.id, "gemini-3-flash");
        assert!(flash.supported_efforts.is_empty());
        assert!(flash.effort_models.is_empty());
    }

    #[test]
    fn antigravity_unsuffixed_models_inherit_acp_thought_level_option() {
        let result = json!({
            "sessionId": "s-2",
            "models": {
                "availableModels": [
                    {"modelId": "gemini-4-pro", "name": "Gemini 4 Pro"}
                ]
            },
            "configOptions": [{
                "id": "thought_level",
                "category": "thought_level",
                "currentValue": "high",
                "options": [
                    {"value": "low"},
                    {"value": "medium"},
                    {"value": "high"}
                ]
            }]
        });
        let models = parse_antigravity_session(&result);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gemini-4-pro");
        assert_eq!(
            models[0].supported_efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High
            ]
        );
        assert_eq!(models[0].default_effort, Some(ReasoningEffort::High));
        assert!(models[0].effort_models.is_empty());
    }

    #[test]
    fn discovery_args_are_isolated_and_shim_safe() {
        let dir = crate::project::tests::Scratch::new("model-discover-args");
        for client in [Client::ClaudeCode, Client::Codex, Client::Antigravity] {
            let list = args(client, &dir.0).expect("args");
            assert!(
                list.iter().all(|a| agent::shim_safe(a)),
                "{client:?}: {list:?}"
            );
        }
    }
}
