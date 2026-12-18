//! Local model servers (llama.cpp's `llama-server`, LM Studio). Claude Code talks to them through
//! their Anthropic Messages endpoint; SAIO itself only lists their models, over loopback.

use std::ffi::OsString;
use std::io::Read;
use std::time::Duration;

/// The most a model list may weigh.
const MAX_BODY: u64 = 1024 * 1024;
/// The most model ids kept from one list.
const MAX_MODELS: usize = 200;
/// What the client is given as its key. Local servers do not check it; Claude Code needs one so
/// it does not ask for its own sign-in.
const PLACEHOLDER_TOKEN: &str = "saio-local";

/// The endpoint in its stored form when it is `http://` on a loopback host with an optional port,
/// and nothing else: no user, path, query or fragment. A trailing `/` is dropped.
pub fn endpoint(raw: &str) -> Option<String> {
    let text = raw.trim();
    let text = text.strip_suffix('/').unwrap_or(text);
    let authority = text.strip_prefix("http://")?;
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && host != "[" && !port.contains(']') => {
            (host, Some(port))
        }
        _ => (authority, None),
    };
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    let port_ok = port.is_none_or(|p| {
        (1..=5).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u16>().is_ok_and(|n| n > 0)
    });
    (loopback && port_ok).then(|| text.to_owned())
}

/// The model ids the server at `endpoint` lists at `GET /v1/models`. No proxy, a short timeout
/// and a bounded body. The error is a code (`endpoint_invalid`, `server_unreachable`); the
/// provider check turns any of them into `Unavailable`.
pub fn list_models(endpoint: &str) -> Result<Vec<String>, &'static str> {
    let endpoint = self::endpoint(endpoint).ok_or("endpoint_invalid")?;
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let mut response = ureq::Agent::new_with_config(config)
        .get(format!("{endpoint}/v1/models"))
        .header("Accept", "application/json")
        .call()
        .map_err(|_| "server_unreachable")?;
    if !response.status().is_success() {
        return Err("server_unreachable");
    }
    let mut body = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|_| "server_unreachable")?;
    if body.len() as u64 > MAX_BODY {
        return Err("server_unreachable");
    }
    parse_models(&body).ok_or("server_unreachable")
}

/// The ids of an OpenAI-style model list, `{"data":[{"id":…}]}`. A file path (absolute, with a
/// drive or a backslash), as `llama-server` reports a model started without `--alias`, becomes its
/// file name without `.gguf`; an id such as `publisher/name.gguf` is kept as the server names it. Ids that are
/// not safe model names are dropped. `None` when the body is not such a list.
pub fn parse_models(body: &[u8]) -> Option<Vec<String>> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let mut ids = Vec::new();
    for item in value.get("data")?.as_array()? {
        let Some(id) = item.get("id").and_then(|id| id.as_str()) else {
            continue;
        };
        let id = id.trim();
        let path = id.contains('\\') || id.starts_with('/') || id.get(1..2) == Some(":");
        let id = if path {
            let name = id.rsplit(['/', '\\']).next().unwrap_or(id);
            name.get(..name.len().saturating_sub(5))
                .filter(|_| name.to_ascii_lowercase().ends_with(".gguf"))
                .unwrap_or(name)
        } else {
            id
        };
        if crate::run::agent::safe_model(id) && !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
        if ids.len() == MAX_MODELS {
            break;
        }
    }
    Some(ids)
}

/// Whether the client's environment loses `name` for a local server: the proxies, so the request
/// stays on loopback, and anything that would point Claude Code elsewhere (`ANTHROPIC_*`, and
/// `CLAUDE_CODE_USE_*`, which picks a cloud provider over the base URL).
pub fn replaces(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("ANTHROPIC_")
        || name.starts_with("CLAUDE_CODE_USE_")
        || matches!(
            name.as_str(),
            "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" | "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"
        )
}

/// What Claude Code needs to use the server at `endpoint` with `model`: the address, a placeholder
/// key, the model for every alias it uses internally, and no traffic to Anthropic.
pub fn env(endpoint: &str, model: &str) -> Vec<(OsString, OsString)> {
    [
        ("ANTHROPIC_BASE_URL", endpoint),
        ("ANTHROPIC_AUTH_TOKEN", PLACEHOLDER_TOKEN),
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", model),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", model),
        ("ANTHROPIC_DEFAULT_HAIKU_MODEL", model),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn only_a_plain_loopback_http_endpoint_is_accepted() {
        for (raw, stored) in [
            ("http://127.0.0.1:8080", "http://127.0.0.1:8080"),
            (" http://localhost:1234/ ", "http://localhost:1234"),
            ("http://[::1]:8080", "http://[::1]:8080"),
            ("http://localhost", "http://localhost"),
            ("http://[::1]", "http://[::1]"),
        ] {
            assert_eq!(endpoint(raw).as_deref(), Some(stored), "{raw}");
        }
        for raw in [
            "https://127.0.0.1:8080",
            "http://192.168.0.10:8080",
            "http://example.com",
            "http://user@127.0.0.1:8080",
            "http://127.0.0.1:8080/v1",
            "http://127.0.0.1:8080?x=1",
            "http://127.0.0.1:8080#x",
            "http://127.0.0.1:0",
            "http://127.0.0.1:99999",
            "http://127.0.0.1:",
            "http://127.0.0.1.evil.com",
            "",
        ] {
            assert_eq!(endpoint(raw), None, "{raw}");
        }
    }

    #[test]
    fn a_model_list_keeps_safe_ids() {
        let body = br#"{"object":"list","data":[
            {"id":"openai/gpt-oss-20b"},
            {"id":"qwen/qwen3-coder@q4_k_m"},
            {"id":"C:\\models\\Qwen3-8B-Q4_K_M.gguf"},
            {"id":"/home/me/models/gemma-3.GGUF"},
            {"id":"/srv/models/llama3"},
            {"id":"lmstudio-community/phi-4.gguf"},
            {"id":"@argfile"},
            {"id":"has space"},
            {"id":"openai/gpt-oss-20b"},
            {"name":"no id"}
        ]}"#;
        assert_eq!(
            parse_models(body).unwrap(),
            [
                "openai/gpt-oss-20b",
                "qwen/qwen3-coder@q4_k_m",
                "Qwen3-8B-Q4_K_M",
                "gemma-3",
                "llama3",
                "lmstudio-community/phi-4.gguf",
            ]
        );
        assert_eq!(parse_models(b"not json"), None);
        assert_eq!(parse_models(br#"{"models":[]}"#), None);
        let many: Vec<_> = (0..300).map(|n| format!(r#"{{"id":"m{n}"}}"#)).collect();
        let body = format!(r#"{{"data":[{}]}}"#, many.join(","));
        assert_eq!(parse_models(body.as_bytes()).unwrap().len(), MAX_MODELS);
    }

    #[test]
    fn the_client_env_points_at_the_server() {
        let env = env("http://127.0.0.1:8080", "qwen3");
        let get = |name: &str| {
            env.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.to_str().unwrap().to_owned())
        };
        assert_eq!(get("ANTHROPIC_BASE_URL").unwrap(), "http://127.0.0.1:8080");
        assert_eq!(get("ANTHROPIC_DEFAULT_HAIKU_MODEL").unwrap(), "qwen3");
        assert!(get("ANTHROPIC_AUTH_TOKEN").is_some());
        assert!(
            env.iter()
                .all(|(name, _)| replaces(&name.to_string_lossy()))
        );
        assert!(replaces("https_proxy") && replaces("ANTHROPIC_API_KEY"));
        assert!(replaces("CLAUDE_CODE_USE_BEDROCK") && replaces("claude_code_use_vertex"));
        assert!(!replaces("NO_PROXY") && !replaces("PATH"));
    }

    /// Serves one canned answer on loopback and returns its address.
    fn serve(answer: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(&answer);
            }
        });
        address
    }

    fn http(body: &[u8]) -> Vec<u8> {
        let mut answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(body);
        answer
    }

    #[test]
    fn the_models_are_read_from_a_loopback_server() {
        let address = serve(http(br#"{"data":[{"id":"qwen3"}]}"#));
        assert_eq!(list_models(&address).unwrap(), ["qwen3"]);
    }

    #[test]
    fn an_oversized_list_or_a_closed_port_is_unreachable() {
        let big = vec![b' '; MAX_BODY as usize + 10];
        let address = serve(http(&big));
        assert_eq!(list_models(&address), Err("server_unreachable"));
        let closed = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", listener.local_addr().unwrap())
        };
        assert_eq!(list_models(&closed), Err("server_unreachable"));
        assert_eq!(list_models("http://10.0.0.1:80"), Err("endpoint_invalid"));
    }
}
