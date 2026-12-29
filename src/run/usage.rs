//! Subscription limits, asked of the native client itself. No model turn runs.
//!
//! The query is app-wide, so it starts the client outside a project's `Backend`, from a folder of
//! SAIO's own. Claude Code loads no settings, hooks, tools or MCP servers; the other clients are
//! isolated as far as they allow. See `docs/security/agent-processes.md`.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::agent::{self, Client};
use super::session::{default_redactor, sanitize_line};
use crate::model::{ProviderModel, UsageWindow};

/// Subscription limits and any models discovered during the same handshake.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageAnswer {
    pub windows: Vec<UsageWindow>,
    pub plan: Option<String>,
    pub models: Vec<ProviderModel>,
}

/// The windows, plan name, and optionally discovered models, or an error code.
pub type Query = Result<UsageAnswer, &'static str>;

/// The client answered, and has no subscription limits to tell (an API key, an old build).
pub const UNAVAILABLE: &str = "usage_unavailable";
/// The client could not be asked.
pub const FAILED: &str = "usage_failed";

/// Client start-up through npm shims takes seconds.
const TIMEOUT: Duration = Duration::from_secs(45);
const FIVE_HOURS: u32 = 300;
const WEEK: u32 = 10_080;
const MAX_WINDOWS: usize = 12;

/// Asks on a thread. The receiver yields one answer. No folder in `projects` supplies the client.
pub fn spawn_query(provider_id: &str, projects: &[PathBuf]) -> Receiver<Query> {
    let (sender, receiver) = mpsc::channel();
    // A local server has no subscription; its client would answer for Claude's.
    let client =
        Client::for_provider(provider_id).filter(|_| !crate::providers::is_local(provider_id));
    let projects = projects.to_vec();
    std::thread::spawn(move || {
        // No test ever starts a real client.
        let answer = match client {
            Some(client) if !cfg!(test) => query(client, projects),
            _ => Err(FAILED),
        };
        let _ = sender.send(answer);
    });
    receiver
}

fn args(client: Client) -> Vec<String> {
    let args: Vec<&str> = match client {
        // Empty values are spelled so each is one plain argument.
        Client::ClaudeCode => vec![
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
        ],
        Client::Codex => std::iter::once("app-server")
            .chain(agent::CODEX_OFF.iter().flat_map(|f| ["--disable", *f]))
            .collect(),
        Client::Antigravity => vec!["usage", "--json"],
    };
    args.into_iter().map(str::to_owned).collect()
}

/// An empty folder of SAIO's own: a shared temporary folder could hold another user's hooks.
fn folder() -> Option<PathBuf> {
    let dir = crate::project::app_db_path()?.parent()?.join("usage-query");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn query(client: Client, mut projects: Vec<PathBuf>) -> Query {
    let dir = folder().ok_or(FAILED)?;
    projects.push(dir.clone());
    let (program, env) = super::backend::app_client(client, &projects).ok_or("client_missing")?;
    let args = args(client);
    if program.shim && !args.iter().all(|a| agent::shim_safe(a)) {
        return Err(FAILED);
    }
    let args: Vec<_> = args.into_iter().map(Into::into).collect();
    let (wire, output) = super::session_wire::spawn(&program.path, &args, &dir, &env)?;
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
    // The first line that `wanted` accepts.
    let wait = |wanted: &dyn Fn(&Value) -> bool| loop {
        let left = until.saturating_duration_since(Instant::now());
        match replies.recv_timeout(left) {
            Ok(value) if wanted(&value) => break Ok(value),
            Ok(_) => {}
            Err(_) => break Err(FAILED),
        }
    };
    let answer = match client {
        Client::ClaudeCode => (|| {
            let control = |id: &str, request: Value| json!({"type": "control_request", "request_id": id, "request": request});
            let replied = |v: &Value, id: &str| {
                v["type"] == "control_response" && v["response"]["request_id"] == id
            };
            wire.send(&control("saio-init", json!({"subtype": "initialize"})))?;
            let init_reply = wait(&|v| replied(v, "saio-init"))?;
            let discovered = super::models::parse_claude_init(&init_reply);
            wire.send(&control(
                "saio-usage",
                json!({"subtype": "get_usage", "skip_behaviors": true}),
            ))?;
            let mut ans = claude(&wait(&|v| replied(v, "saio-usage"))?)?;
            ans.models = discovered;
            Ok(ans)
        })(),
        Client::Codex => (|| {
            // A request from the server has a `method`, a response to ours does not.
            let replied = |v: &Value, id: u64| v["id"] == id && v.get("method").is_none();
            wire.send(&json!({"id": 1, "method": "initialize",
                "params": {"clientInfo": {"name": "saio", "version": env!("CARGO_PKG_VERSION")}}}))?;
            wait(&|v| replied(v, 1))?;
            wire.send(&json!({"method": "initialized"}))?;
            wire.send(&json!({"id": 2, "method": "account/rateLimits/read"}))?;
            let mut ans = codex(&wait(&|v| replied(v, 2))?)?;
            if wire
                .send(&json!({"id": 3, "method": "model/list", "params": {}}))
                .is_ok()
                && let Ok(reply) = wait(&|v| replied(v, 3))
            {
                ans.models = super::models::parse_codex_list(&reply);
            }
            Ok(ans)
        })(),
        Client::Antigravity => wait(&|v| v.get("status").is_some()).and_then(|v| antigravity(&v)),
    };
    wire.kill();
    // `session_closed` from a send is the same thing to the operator.
    answer.map_err(|code| if code == UNAVAILABLE { code } else { FAILED })
}

// ---- Answers ---------------------------------------------------------------
// The client's text is untrusted: only numbers and short sanitized names are kept.

fn name(value: &Value) -> Option<String> {
    let text = sanitize_line(&default_redactor(), value.as_str()?, 40);
    (!text.is_empty()).then_some(text)
}

fn percent(value: f64) -> u8 {
    // `as` saturates, and takes NaN to 0.
    value.round().clamp(0.0, 100.0) as u8
}

fn answer(windows: Vec<UsageWindow>, plan: &Value) -> Query {
    if windows.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(UsageAnswer {
        windows: windows.into_iter().take(MAX_WINDOWS).collect(),
        plan: name(plan),
        models: Vec::new(),
    })
}

/// The `control_response` to `get_usage`.
fn claude(reply: &Value) -> Query {
    let usage = &reply["response"]["response"];
    if usage["rate_limits_available"] != true {
        return Err(UNAVAILABLE);
    }
    // The client has a subscription but could not fetch its limits this time.
    if !usage["rate_limits"].is_object() {
        return Err(FAILED);
    }
    let windows = [
        ("five_hour", None, FIVE_HOURS),
        ("seven_day", None, WEEK),
        ("seven_day_opus", Some("Opus"), WEEK),
        ("seven_day_sonnet", Some("Sonnet"), WEEK),
    ]
    .into_iter()
    .filter_map(|(key, scope, minutes)| {
        let window = &usage["rate_limits"][key];
        Some(UsageWindow {
            scope: scope.map(str::to_owned),
            minutes,
            used_percent: percent(window["utilization"].as_f64()?),
            resets_at: window["resets_at"].as_str().and_then(epoch),
        })
    })
    .collect();
    answer(windows, &usage["subscription_type"])
}

/// The response to `account/rateLimits/read`.
fn codex(reply: &Value) -> Query {
    let limits = &reply["result"]["rateLimits"];
    let windows = ["primary", "secondary"]
        .into_iter()
        .filter_map(|key| {
            let window = &limits[key];
            Some(UsageWindow {
                scope: None,
                minutes: u32::try_from(window["windowDurationMins"].as_u64()?).ok()?,
                used_percent: percent(window["usedPercent"].as_f64()?),
                resets_at: window["resetsAt"].as_i64(),
            })
        })
        .collect();
    answer(windows, &limits["planType"])
}

/// The output of `agy usage --json`.
fn antigravity(reply: &Value) -> Query {
    let groups = reply["command"]["data"]["groups"].as_array();
    let windows = groups
        .into_iter()
        .flatten()
        .flat_map(|group| {
            let scope = name(&group["name"]);
            let buckets = group["buckets"].as_array().into_iter().flatten();
            buckets.filter_map(move |bucket| {
                Some(UsageWindow {
                    scope: scope.clone(),
                    minutes: match bucket["window"].as_str()? {
                        "5h" => FIVE_HOURS,
                        "weekly" => WEEK,
                        _ => return None,
                    },
                    used_percent: percent((1.0 - bucket["remaining_fraction"].as_f64()?) * 100.0),
                    resets_at: bucket["reset_time"].as_str().and_then(epoch),
                })
            })
        })
        .collect();
    answer(windows, &Value::Null)
}

/// Unix seconds of a UTC time such as `2026-05-01T12:30:45Z`, `…45.5+00:00`.
fn epoch(iso: &str) -> Option<i64> {
    if !(iso.ends_with('Z') || iso.ends_with("+00:00")) {
        return None;
    }
    let part = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (part(0..4)?, part(5..7)?, part(8..10)?);
    let (hour, minute, second) = (part(11..13)?, part(14..16)?, part(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since 1970-01-01, counting years from March so the leap day is last.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(scope: Option<&str>, minutes: u32, used: u8, resets: Option<i64>) -> UsageWindow {
        UsageWindow {
            scope: scope.map(str::to_owned),
            minutes,
            used_percent: used,
            resets_at: resets,
        }
    }

    #[test]
    fn reads_claude_limits() {
        let reply = json!({"type": "control_response", "response": {"subtype": "success", "response": {
            "subscription_type": "pro", "rate_limits_available": true, "rate_limits": {
                "five_hour": {"utilization": 9, "resets_at": "2026-12-14T21:30:00.352093+00:00"},
                "seven_day": {"utilization": 35, "resets_at": null},
                "seven_day_opus": null,
                "seven_day_sonnet": {"utilization": null}}}}});
        assert_eq!(
            claude(&reply),
            Ok(UsageAnswer {
                windows: vec![
                    window(None, 300, 9, Some(1_797_283_800)),
                    window(None, WEEK, 35, None)
                ],
                plan: Some("pro".into()),
                models: Vec::new(),
            })
        );
    }

    #[test]
    fn reads_codex_limits() {
        let reply = json!({"id": 2, "result": {"accountId": "a", "rateLimits": {
            "primary": {"usedPercent": 63, "windowDurationMins": 300, "resetsAt": 1_797_282_027},
            "secondary": null, "planType": "plus"}}});
        assert_eq!(
            codex(&reply),
            Ok(UsageAnswer {
                windows: vec![window(None, 300, 63, Some(1_797_282_027))],
                plan: Some("plus".into()),
                models: Vec::new(),
            })
        );
    }

    #[test]
    fn reads_antigravity_limits() {
        let reply = json!({"status": "SUCCESS", "command": {"data": {"groups": [{
            "name": "Gemini Models", "buckets": [
                {"window": "weekly", "remaining_fraction": 0.48, "reset_time": "2026-12-14T21:30:00Z"},
                {"window": "5h", "remaining_fraction": 1},
                {"window": "monthly", "remaining_fraction": 1}]}]}}});
        assert_eq!(
            antigravity(&reply),
            Ok(UsageAnswer {
                windows: vec![
                    window(Some("Gemini Models"), WEEK, 52, Some(1_797_283_800)),
                    window(Some("Gemini Models"), 300, 0, None)
                ],
                plan: None,
                models: Vec::new(),
            })
        );
    }

    #[test]
    fn an_answer_without_limits_is_unavailable() {
        let api_key = json!({"response": {"response": {"rate_limits_available": false}}});
        assert_eq!(claude(&api_key), Err(UNAVAILABLE));
        let not_fetched = json!({"response": {"response":
            {"rate_limits_available": true, "rate_limits": null}}});
        assert_eq!(claude(&not_fetched), Err(FAILED));
        let unsupported = json!({"response": {"subtype": "error", "error": "unknown"}});
        assert_eq!(claude(&unsupported), Err(UNAVAILABLE));
        let error = json!({"id": 2, "error": {"code": -32600}});
        assert_eq!(codex(&error), Err(UNAVAILABLE));
        assert_eq!(antigravity(&json!({"status": "ERROR"})), Err(UNAVAILABLE));
        assert_eq!(antigravity(&json!("junk")), Err(UNAVAILABLE));
    }

    #[test]
    fn times_and_percentages_are_bounded() {
        assert_eq!(epoch("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(epoch("2024-02-29T12:00:00Z"), Some(1_709_208_000));
        assert_eq!(epoch("2026-12-14T21:30:00-03:00"), None);
        assert_eq!(epoch("soon"), None);
        assert_eq!(
            (percent(-1.0), percent(250.0), percent(f64::NAN)),
            (0, 100, 0)
        );
    }

    #[test]
    fn the_query_is_isolated_and_passes_a_shim() {
        for client in [Client::ClaudeCode, Client::Codex, Client::Antigravity] {
            assert!(args(client).iter().all(|a| agent::shim_safe(a)));
        }
        let claude = args(Client::ClaudeCode);
        for flag in [
            "--restricted",
            "--setting-sources=",
            "--strict-mcp-config",
            "--tools=",
        ] {
            assert!(claude.iter().any(|a| a == flag), "{flag}");
        }
    }
}
