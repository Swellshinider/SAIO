use super::controls::agy;
use super::*;

// ---- Output --------------------------------------------------------------------------------

fn lines(chunks: &[&[u8]]) -> Vec<(String, bool)> {
    let mut seen = Vec::new();
    let mut lines = Lines::default();
    for chunk in chunks {
        lines.feed(chunk, &mut |bytes, cut| {
            seen.push((String::from_utf8_lossy(bytes).into_owned(), cut));
        });
    }
    lines.finish(&mut |bytes, cut| seen.push((String::from_utf8_lossy(bytes).into_owned(), cut)));
    seen
}

#[test]
fn lines_are_cut_where_the_stream_breaks_them() {
    let seen = lines(&[b"one\ntw", b"o\r\n\nthree", b"\nfour"]);
    let text: Vec<&str> = seen.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(text, ["one", "two", "three", "four"]);
    assert!(seen.iter().all(|(_, cut)| !cut));
    assert!(lines(&[b""]).is_empty());
    assert_eq!(lines(&[b"\xff\xfe\n"])[0].0, "\u{fffd}\u{fffd}");
}

#[test]
fn a_line_past_the_limit_is_cut_and_the_next_one_is_fine() {
    let long = vec![b'x'; MAX_LINE + 5000];
    let seen = lines(&[&long[..MAX_LINE / 2], &long[MAX_LINE / 2..], b"\nafter\n"]);
    assert_eq!(seen.len(), 2);
    assert!(seen[0].1 && seen[0].0.len() == MAX_LINE);
    assert_eq!(seen[1], ("after".to_owned(), false));
}

fn run(client: Client, text: &str, profile: &AgentProfile) -> Result<AgentResult, AgentFailure> {
    let mut events = Events::default();
    for line in text.lines() {
        events.line(client, line);
    }
    events.result(End::Exit(Some(0)), profile, &Redactor::new([]))
}

#[test]
fn claude_code_events_give_the_cost_the_tokens_and_the_report() {
    let log = [
        r#"{"type":"system","subtype":"init","tools":["Read"]}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"Read"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result"}]}}"#,
        "this is not an event",
        r#"{"broken":"#,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"done","total_cost_usd":0.5,"usage":{"input_tokens":100,"output_tokens":20,"cache_creation_input_tokens":3,"cache_read_input_tokens":99999}}"#,
    ]
    .join("\n");
    let result = run(Client::ClaudeCode, &log, &profile(|_| {})).unwrap();
    assert_eq!((result.cost_usd, result.tokens), (Some(0.5), Some(123)));
    assert_eq!(result.report.as_deref(), Some("done"));
    // A cost that is not a sane number is not a cost.
    for bad in ["-1", "-0.5"] {
        let log = format!(
            r#"{{"type":"result","subtype":"success","is_error":false,"result":"x","total_cost_usd":{bad}}}"#
        );
        let result = run(Client::ClaudeCode, &log, &profile(|_| {})).unwrap();
        assert_eq!(result.cost_usd, None, "{bad}");
    }
    // A client that does not say what it spent is counted by runs and time only.
    let log = r#"{"type":"result","subtype":"success","is_error":false,"result":"x"}"#;
    let result = run(Client::ClaudeCode, log, &profile(|_| {})).unwrap();
    assert_eq!((result.cost_usd, result.tokens), (None, None));
}

#[test]
fn claude_code_errors_are_errors_whatever_the_subtype_says() {
    for log in [
        r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}"#,
        r#"{"type":"result","subtype":"error_during_execution","is_error":false}"#,
        r#"{"type":"assistant","message":{"content":[]}}"#,
    ] {
        assert_eq!(
            run(Client::ClaudeCode, log, &profile(|_| {})).unwrap_err(),
            "client_failed"
        );
    }
}

#[test]
fn codex_events_give_the_last_message_and_add_the_turns_up() {
    let log = [
        r#"{"type":"thread.started","thread_id":"t"}"#,
        r#"{"type":"turn.started"}"#,
        r#"{"type":"item.completed","item":{"type":"command_execution","command":"ls"}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"first"}}"#,
        r#"{"type":"item.completed","item":{"type":"agent_message","text":"last"}}"#,
        r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":80,"output_tokens":20}}"#,
    ]
    .join("\n");
    let result = run(Client::Codex, &log, &profile(|_| {})).unwrap();
    assert_eq!(result.report.as_deref(), Some("last"));
    assert_eq!((result.tokens, result.cost_usd), (Some(120), None));
    let failed = r#"{"type":"turn.failed","error":{"message":"x"}}"#;
    assert_eq!(
        run(Client::Codex, failed, &profile(|_| {})).unwrap_err(),
        "client_failed"
    );
}

#[test]
fn the_limits_count_turns_and_tool_calls() {
    let mut events = Events::default();
    let call =
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use"},{"type":"tool_use"}]}}"#;
    events.line(Client::ClaudeCode, call);
    assert!(!events.over_limit(Some(5), Some(2)));
    events.line(Client::ClaudeCode, call);
    assert!(events.over_limit(Some(5), Some(2)), "four tool calls");
    assert!(events.over_limit(Some(1), Some(100)), "two turns");
    assert!(!events.over_limit(None, None));
    assert!(events.over_limit(None, Some(2)));
    assert!(events.over_limit(Some(1), None));
    let mut events = Events::default();
    let shell = r#"{"type":"item.completed","item":{"type":"command_execution"}}"#;
    for _ in 0..3 {
        events.line(Client::Codex, shell);
    }
    assert!(events.over_limit(Some(10), Some(2)));
}

#[test]
fn how_a_run_ended_decides_what_it_is() {
    let events = Events::default();
    let p = profile(|_| {});
    let redactor = Redactor::new([]);
    assert_eq!(
        events.result(End::Timeout, &p, &redactor).unwrap_err(),
        "timeout"
    );
    assert_eq!(
        events
            .result(End::Stopped("cancelled"), &p, &redactor)
            .unwrap_err(),
        "cancelled"
    );
    assert_eq!(
        events
            .result(End::Stopped("limit_exceeded"), &p, &redactor)
            .unwrap_err(),
        "limit_exceeded"
    );
    assert_eq!(
        events.result(End::NotStarted, &p, &redactor).unwrap_err(),
        "client_failed"
    );
    assert_eq!(
        events
            .result(End::Exit(Some(1)), &p, &redactor)
            .unwrap_err(),
        "client_failed"
    );
    assert_eq!(
        events.result(End::Exit(None), &p, &redactor).unwrap_err(),
        "client_failed"
    );
}

#[test]
fn the_log_stops_at_its_limit_and_the_stream_is_read_to_its_end() {
    let dir = Scratch::new("log-cap");
    let path = dir.0.join("log.jsonl");
    let file = fs::File::create(&path).unwrap();
    let over = Arc::new(AtomicBool::new(false));
    let mut stream = Stream::new(
        Client::ClaudeCode,
        Arc::new(Redactor::new([])),
        Some(file),
        (Some(100), Some(1)),
        over.clone(),
        (None, Arc::new(AtomicBool::new(false))),
    );
    stream.log_max = 300;
    let tool = r#"{"type":"assistant","message":{"content":[{"type":"tool_use"}]}}"#;
    for _ in 0..50 {
        stream.feed(format!("{tool}\n").as_bytes());
    }
    stream.feed(br#"{"type":"result","subtype":"success","is_error":false,"result":"end"}"#);
    let events = stream.close();
    // The events after the log was full were still read.
    assert!(events.done && events.text.as_deref() == Some("end"));
    assert!(over.load(Ordering::SeqCst));
    let log = fs::read_to_string(&path).unwrap();
    assert!(log.len() < 600, "{}", log.len());
    assert!(log.trim_end().ends_with(r#"{"saio":"log_full"}"#), "{log}");
    // After it was closed, a late write goes nowhere.
    stream.feed(b"more\n");
    assert_eq!(fs::read_to_string(&path).unwrap(), log);
}

#[test]
fn closing_a_stream_reserves_its_last_session_metadata_for_the_caller() {
    let id = "0b44c212-ef2b-4e6d-a1ea-818f86985d61";
    let mut stream = Stream::new(
        Client::Codex,
        Arc::new(Redactor::new([])),
        None,
        (Some(100), Some(1)),
        Arc::new(AtomicBool::new(false)),
        (None, Arc::new(AtomicBool::new(false))),
    )
    .native(None);
    let line = format!(r#"{{"type":"thread.started","thread_id":"{id}"}}"#);
    stream.feed(line.as_bytes());
    assert_eq!(stream.native_session(), None);
    assert_eq!(stream.close().native_session(), Some(id));
    assert_eq!(stream.native_session(), None);
}

/// Feeds the lines to a stream with a log and returns the log's lines.
fn logged(client: Client, lines: &[String]) -> Vec<String> {
    logged_with(client, Redactor::new([]), lines)
}

fn logged_with(client: Client, redactor: Redactor, lines: &[String]) -> Vec<String> {
    let dir = Scratch::new("log-long");
    let path = dir.0.join("log.jsonl");
    let mut stream = Stream::new(
        client,
        Arc::new(redactor),
        Some(fs::File::create(&path).unwrap()),
        (Some(100), Some(1)),
        Arc::new(AtomicBool::new(false)),
        (None, Arc::new(AtomicBool::new(false))),
    );
    for line in lines {
        stream.feed(format!("{line}\n").as_bytes());
    }
    stream.close();
    fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_long_json_line_keeps_its_structure_with_each_string_cut() {
    let big = "x".repeat(40 * 1024);
    let claude = vec![
        json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "a.rs"}}]}}).to_string(),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": big}]}, "tool_use_result": {"file": {"content": big}}}).to_string(),
    ];
    let log = logged(Client::ClaudeCode, &claude);
    assert_eq!(log.len(), 2);
    for line in &log {
        let event: Value = serde_json::from_str(line).unwrap();
        assert!(event.get("saio").is_none(), "{line}");
        assert!(line.len() <= LOG_LINE);
    }
    let result: Value = serde_json::from_str(&log[1]).unwrap();
    assert!(
        result["message"]["content"][0]["content"]
            .as_str()
            .unwrap()
            .ends_with('…')
    );
    let entries = crate::run::transcript::parse(&log);
    let Some(crate::run::transcript::Entry::Tool(tool)) = entries.first() else {
        panic!("{entries:?}");
    };
    assert_eq!(tool.state, crate::run::transcript::ToolState::Done);
    assert_eq!(entries.len(), 1);

    let codex = vec![
        json!({"type": "item.completed", "item": {"id": "i1", "type": "command_execution", "command": "ls", "aggregated_output": big, "exit_code": 0, "status": "completed"}}).to_string(),
    ];
    let log = logged(Client::Codex, &codex);
    let event: Value = serde_json::from_str(&log[0]).unwrap();
    assert!(event.get("saio").is_none(), "{}", log[0]);
    let entries = crate::run::transcript::parse(&log);
    let Some(crate::run::transcript::Entry::Tool(tool)) = entries.first() else {
        panic!("{entries:?}");
    };
    assert_eq!(tool.state, crate::run::transcript::ToolState::Done);
}

#[test]
fn shortening_keeps_every_line_under_the_limit_whatever_the_escapes_cost() {
    let none = Redactor::new([]);
    // Many big strings: 8 of 4 KiB are 32 KiB, so the limit has to come down.
    let many = json!({"type": "user", "parts": (0..8).map(|i| format!("{i}{}", "y".repeat(8000))).collect::<Vec<_>>()});
    let short = shorten(&many.to_string(), &none).unwrap();
    assert!(short.len() <= LOG_LINE);
    let value: Value = serde_json::from_str(&short).unwrap();
    assert_eq!(value["parts"].as_array().unwrap().len(), 8);
    assert!(value["parts"][7].as_str().unwrap().ends_with('…'));
    // Newlines, quotes and control characters cost 2 to 6 bytes each once encoded.
    for noise in ["\n", "\"", "\u{1}"] {
        let line = json!({"type": "user", "a": noise.repeat(20_000), "b": noise.repeat(20_000)});
        let short = shorten(&line.to_string(), &none).unwrap();
        assert!(short.len() <= LOG_LINE, "{noise:?}: {}", short.len());
        assert!(serde_json::from_str::<Value>(&short).is_ok());
    }
}

#[test]
fn a_string_is_cut_on_a_character_boundary_and_never_grows() {
    let none = Redactor::new([]);
    // A multibyte character across the cut, and strings just over the cut size.
    let line = json!({"a": format!("{}é😀{}", "x".repeat(LOG_STRING - 4), "z".repeat(20_000)), "b": "w".repeat(LOG_STRING + 1)});
    let short = shorten(&line.to_string(), &none).unwrap();
    let value: Value = serde_json::from_str(&short).unwrap();
    for key in ["a", "b"] {
        let text = value[key].as_str().unwrap();
        assert!(text.len() <= LOG_STRING && text.ends_with('…'), "{key}");
    }
    let small = json!({"a": "w".repeat(LOG_STRING), "pad": "p".repeat(LOG_LINE)});
    let value: Value = serde_json::from_str(&shorten(&small.to_string(), &none).unwrap()).unwrap();
    assert_eq!(
        value["a"].as_str().unwrap().len(),
        LOG_STRING,
        "a string that fits is kept"
    );
    // Not an object, or a line that no cut makes fit.
    assert!(shorten(&json!(["x".repeat(40_000)]).to_string(), &none).is_none());
    assert!(shorten("not json", &none).is_none());
    assert!(shorten(&wide_keys(), &none).is_none());
}

/// An object whose keys alone are over the log's line limit.
fn wide_keys() -> String {
    let keys: serde_json::Map<String, Value> = (0..2000)
        .map(|i| (format!("{i:0>20}"), Value::Null))
        .collect();
    Value::Object(keys).to_string()
}

#[test]
fn a_line_that_cannot_be_shortened_is_wrapped_as_a_cut_text() {
    let log = logged(Client::ClaudeCode, &[wide_keys()]);
    let event: Value = serde_json::from_str(&log[0]).unwrap();
    assert_eq!(event["saio"], "text");
    assert_eq!(event["cut"], true);
}

#[test]
fn shortening_redacts_what_the_escapes_hid_and_what_the_cut_would_split() {
    let secret = "s3cr3t-value-ABCDEF".to_owned();
    let redactor = || Redactor::new([secret.clone()]);
    // The secret straddles the 4 KiB cut, and another is written with \u escapes.
    let straddle = format!(
        "{}{secret}{}",
        "a".repeat(LOG_STRING - 8),
        "b".repeat(10_000)
    );
    let escaped: String = secret
        .chars()
        .map(|c| format!("\\u{:04x}", c as u32))
        .collect();
    let line = format!(
        r#"{{"type":"user","a":{},"b":"x {escaped} x","pad":"{}"}}"#,
        json!(straddle),
        "p".repeat(LOG_LINE)
    );
    let log = logged_with(Client::ClaudeCode, redactor(), &[line]);
    assert_eq!(log.len(), 1);
    assert!(
        serde_json::from_str::<Value>(&log[0])
            .unwrap()
            .get("saio")
            .is_none()
    );
    assert!(!log[0].contains("s3cr3t"), "{}", log[0]);
    assert!(!log[0].contains("-value-"), "{}", log[0]);
    assert!(!log[0].contains("ABCDEF"), "{}", log[0]);
}

#[test]
fn feedback_is_a_delimited_section_newest_first_and_bounded() {
    let p = profile(|_| {});
    let feedback = vec![
        ("review".to_owned(), 2, "NEWEST finding".to_owned()),
        ("review".to_owned(), 1, "OLDEST finding".to_owned()),
    ];
    let text = prompt(&task(), &p, &[], &feedback, &Dynamic::default());
    let section = text.find("# Review feedback to address").unwrap();
    assert!(section < text.find("# What to return").unwrap());
    assert!(text.find("NEWEST").unwrap() < text.find("OLDEST").unwrap());
    assert!(text.contains("## Round 2, from review"));
    // Too much of it: the newest is kept and a note says that older ones were left out.
    let big: Vec<(String, u32, String)> = (1..=20)
        .rev()
        .map(|n| {
            (
                "review".to_owned(),
                n,
                format!("round {n}: {}", "f".repeat(5000)),
            )
        })
        .collect();
    let text = prompt(&task(), &p, &[], &big, &Dynamic::default());
    assert!(text.contains("round 20:") && !text.contains("round 1:"));
    assert!(text.contains("older feedback was left out"));
    assert!(text.len() < MAX_FEEDBACK + 8 * 1024);
}

#[test]
fn the_report_section_stops_once_and_a_later_small_report_does_not_get_in() {
    let p = profile(|_| {});
    let big = "r".repeat(60 * 1024);
    let mut upstream: Vec<(String, Vec<String>)> = (0..6)
        .map(|i| (format!("n{i}"), vec![big.clone()]))
        .collect();
    upstream.push(("late".into(), vec!["SMALL-LATE-REPORT".into()]));
    let text = prompt(&task(), &p, &upstream, &[], &Dynamic::default());
    assert_eq!(
        text.matches("more earlier reports were left out").count(),
        1
    );
    assert!(!text.contains("SMALL-LATE-REPORT"));
    assert!(text.len() <= MAX_PROMPT);
}

#[test]
fn claude_code_lines_that_share_a_message_id_are_one_turn() {
    let line = |block: &str| {
        format!(
            r#"{{"type":"assistant","message":{{"id":"msg_1","content":[{block}],"usage":{{"input_tokens":10,"output_tokens":4}}}}}}"#
        )
    };
    let mut events = Events::default();
    events.line(Client::ClaudeCode, &line(r#"{"type":"thinking"}"#));
    events.line(Client::ClaudeCode, &line(r#"{"type":"text","text":"x"}"#));
    events.line(
        Client::ClaudeCode,
        &line(r#"{"type":"tool_use","id":"tu_1"}"#),
    );
    assert!(
        !events.over_limit(Some(1), Some(1)),
        "one message, one tool call"
    );
    assert!(events.over_limit(Some(0), Some(5)), "and it is a turn");
    // The same tool use repeated is still one call, a new message is a new turn.
    events.line(
        Client::ClaudeCode,
        &line(r#"{"type":"tool_use","id":"tu_1"}"#),
    );
    assert!(!events.over_limit(Some(1), Some(1)));
    let next = line(r#"{"type":"tool_use","id":"tu_2"}"#).replace("msg_1", "msg_2");
    events.line(Client::ClaudeCode, &next);
    assert!(events.over_limit(Some(1), Some(5)));
    assert!(events.over_limit(Some(5), Some(1)));
    // What the messages used adds up, for a run that never got to its result.
    assert_eq!(events.used_tokens(), Some(28));
}

#[test]
fn codex_items_count_once_each() {
    let mut events = Events::default();
    let call = r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution"}}"#;
    events.line(Client::Codex, call);
    events.line(Client::Codex, call);
    assert!(!events.over_limit(Some(10), Some(1)));
    events.line(
        Client::Codex,
        r#"{"type":"item.completed","item":{"id":"item_2","type":"command_execution"}}"#,
    );
    assert!(events.over_limit(Some(10), Some(1)));
}

#[test]
fn a_failure_carries_what_was_spent_whatever_ended_it() {
    let p = profile(|i| i.output_schema = "WorkerReport.v1".into());
    let redactor = Redactor::new([]);
    // A result that is not a report: the money is spent all the same.
    let mut events = Events::default();
    events.line(
        Client::ClaudeCode,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"nope","total_cost_usd":3.0,"usage":{"input_tokens":5,"output_tokens":6}}"#,
    );
    let failure = events
        .result(End::Exit(Some(0)), &p, &redactor)
        .unwrap_err();
    assert_eq!(
        failure,
        AgentFailure {
            code: "invalid_report",
            cost_usd: Some(3.0),
            tokens: Some(11),
            usage: Default::default(),
            checkpoint: None,
            session: None,
            reported_session_cost_usd: None,
        }
    );
    // A run stopped before its result has the tokens its messages used, and no cost.
    let mut events = Events::default();
    events.line(
        Client::ClaudeCode,
        r#"{"type":"assistant","message":{"id":"m","content":[],"usage":{"input_tokens":7,"output_tokens":1}}}"#,
    );
    for end in [
        End::Timeout,
        End::Stopped("cancelled"),
        End::Stopped("limit_exceeded"),
        End::Exit(Some(1)),
    ] {
        let failure = events.result(end, &p, &redactor).unwrap_err();
        assert_eq!(
            (failure.cost_usd, failure.tokens),
            (None, Some(8)),
            "{end:?}"
        );
    }
}

#[test]
fn redacting_a_report_cannot_break_its_json() {
    let p = profile(|i| i.output_schema = "WorkerReport.v1".into());
    // An unterminated PEM block swallows what follows it in a string, and in JSON text
    // that would be the closing quote.
    let report = serde_json::json!({
        "version": "WorkerReport.v1",
        "summary": "key -----BEGIN PRIVATE KEY----- MIIEvQ and password=hunter2hunter2 \"quoted words\"",
        "changed_paths": ["a.txt"],
        "notes": "token: abcdef123456"
    });
    let event = serde_json::json!({
        "type": "result", "subtype": "success", "is_error": false, "result": report.to_string()
    });
    let result = run(Client::ClaudeCode, &event.to_string(), &p).unwrap();
    let stored = result.report.unwrap();
    assert!(!stored.contains("MIIEvQ") && !stored.contains("hunter2hunter2"));
    assert!(!stored.contains("abcdef123456"));
    // Still a report: it parses and fits its type.
    assert!(
        report::validate("WorkerReport.v1", &stored).is_ok(),
        "{stored}"
    );
}

#[test]
fn codex_has_no_feature_on_that_the_profile_does_not_name() {
    let p = args(Client::Codex, &codex(|_| {}), &open(), true);
    let off = disabled(&p.args);
    for feature in [
        "apps",
        "browser_use",
        "browser_use_external",
        "browser_use_full_cdp_access",
        "computer_use",
        "in_app_browser",
        "plugins",
        "hooks",
        "multi_agent",
        "image_generation",
        "daemon_auto_start",
    ] {
        assert!(off.contains(&feature), "{feature}");
    }
    // None twice, and every one is a plain name.
    let mut sorted = off.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), off.len());
    assert!(
        off.iter()
            .all(|f| f.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
    );
    // A feature the policy keeps on is not turned off, and the others still are.
    let keeping = open().tap(|p| p.codex_features = vec!["hooks".into()]);
    let kept = disabled(&args(Client::Codex, &codex(|_| {}), &keeping, true).args)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert!(!kept.contains(&"hooks".to_owned()));
    assert_eq!(kept.len(), off.len() - 1);
}

#[test]
fn git_permissions_are_enforced_where_they_can_be_and_refused_where_they_cannot() {
    let git = |read: bool, commit: bool| {
        shell_profile_with(|p| {
            p.git.read = read;
            p.git.commit = commit;
        })
    };
    // Claude Code without a shell has no way to run Git at all, so there is nothing to hold.
    let no_shell = profile(|i| {
        i.permissions.git.read = false;
        i.permissions.git.commit = false;
    });
    let c = controls(Client::ClaudeCode, &no_shell, &open()).unwrap();
    assert!(c.deny.iter().all(|r| !r.contains("git")));
    // With one, the rules are text rules, as the denied commands are.
    let c = controls(Client::ClaudeCode, &git(true, true), &open()).unwrap();
    assert!(
        !c.deny
            .iter()
            .any(|r| r.contains("git commit") || r == "Bash(git *)")
    );
    assert!(c.deny.contains(&"Bash(git push *)".to_owned()));
    let c = controls(Client::ClaudeCode, &git(true, false), &open()).unwrap();
    assert!(c.deny.contains(&"Bash(git commit)".to_owned()));
    assert!(c.deny.contains(&"Bash(git commit *)".to_owned()));
    assert!(!c.deny.contains(&"Bash(git *)".to_owned()));
    let c = controls(Client::ClaudeCode, &git(false, false), &open()).unwrap();
    assert!(c.deny.contains(&"Bash(git)".to_owned()) && c.deny.contains(&"Bash(git *)".to_owned()));
    // Codex has no Git rule, and its commands run whatever `shell_execute` says: a profile
    // that may not read Git is refused, and commit is bounded by the worktree, not the client.
    let codex_git = |read: bool, commit: bool| {
        codex(|i| {
            i.permissions.git.read = read;
            i.permissions.git.commit = commit;
        })
    };
    assert_eq!(
        refused(Client::Codex, &codex_git(false, false), &open()),
        "git_read"
    );
    assert!(controls(Client::Codex, &codex_git(true, false), &open()).is_ok());
    assert!(controls(Client::Codex, &codex_git(true, true), &open()).is_ok());
    // A profile that may push is not held from it, on either client.
    let c = controls(
        Client::ClaudeCode,
        &shell_profile_with(|p| p.git.push = true),
        &open(),
    )
    .unwrap();
    assert!(!c.deny.iter().any(|r| r.contains("git push")));
    let pusher = codex(|i| i.permissions.git.push = true);
    assert!(controls(Client::Codex, &pusher, &open()).is_ok());
}

fn shell_profile_with(edit: impl FnOnce(&mut crate::model::AgentPermissions)) -> AgentProfile {
    let mut p = shell_profile();
    edit(&mut p.permissions);
    p
}

#[test]
fn a_model_name_cannot_start_with_a_dash() {
    for bad in ["-", "-p", "--model", "-x"] {
        assert!(!safe_model(bad), "{bad}");
    }
    assert!(safe_model("a-b") && safe_model("o3:high"));
    let flag = profile(|_| {});
    let mut flag = flag;
    flag.model_policy.model = "--dangerous".into();
    assert_eq!(
        runnable(Client::ClaudeCode, &flag, &ToolPolicy::default()),
        Err("node_not_runnable")
    );
    // A reviewer that is not asked for a review report cannot run.
    let mut reviewer = profile(|_| {});
    reviewer.role = "reviewer".into();
    assert_eq!(
        runnable(Client::ClaudeCode, &reviewer, &ToolPolicy::default()),
        Err("node_not_runnable")
    );
    reviewer.output_schema = "ReviewReport.v1".into();
    assert_eq!(
        runnable(Client::ClaudeCode, &reviewer, &ToolPolicy::default()),
        Ok(())
    );
}

#[test]
fn the_operators_mcp_servers_are_expected_only_with_their_configuration() {
    let init = r#"{"type":"system","subtype":"init","permissionMode":"dontAsk","tools":["Read","mcp__x__y"],"mcp_servers":[{"name":"x"}]}"#;
    let read = |user_config| {
        let mut events = Events {
            expect: Some(Expect {
                mode: "dontAsk",
                tools: vec!["Read".into()],
                user_config,
                memory: false,
            }),
            ..Events::default()
        };
        events.line(Client::ClaudeCode, init);
        events.mismatched()
    };
    assert!(read(false));
    assert!(!read(true));
}

#[test]
fn only_the_memory_server_and_its_tools_are_expected_when_memory_is_on() {
    let init = |servers: &str, tools: &str| {
        format!(
            r#"{{"type":"system","subtype":"init","permissionMode":"dontAsk","tools":[{tools}],"mcp_servers":{servers}}}"#
        )
    };
    let mismatched = |memory: bool, line: &str| {
        let mut events = Events {
            expect: Some(Expect {
                mode: "dontAsk",
                tools: vec!["Read".into()],
                user_config: false,
                memory,
            }),
            ..Events::default()
        };
        events.line(Client::ClaudeCode, line);
        events.mismatched()
    };
    let ok = init(
        r#"[{"name":"saio_memory","status":"connected"}]"#,
        r#""Read","mcp__saio_memory__memory_list","mcp__saio_memory__memory_write""#,
    );
    assert!(!mismatched(true, &ok));
    // Off, the same start-up is a mismatch, and without a server the tools are not expected.
    assert!(mismatched(false, &ok));
    assert!(!mismatched(true, &init("[]", r#""Read""#)));
    assert!(!mismatched(false, &init("[]", r#""Read""#)));
    for bad in [
        init(r#"[{"name":"saio_memory"},{"name":"x"}]"#, r#""Read""#),
        init(r#"[{"name":"x"}]"#, r#""Read""#),
        init(
            r#"[{"name":"saio_memory"}]"#,
            r#""Read","mcp__x__memory_list""#,
        ),
        init(
            r#"[{"name":"saio_memory"}]"#,
            r#""Read","mcp__saio_memory__run""#,
        ),
    ] {
        assert!(mismatched(true, &bad), "{bad}");
    }
}

/// The events of `agy` 1.5 as it writes them: a read, then the answer.
fn agy_log(result: &str) -> String {
    [
        r#"{"event":"init","conversation_id":"c-1","init":{"tools":["view_file","run_command"],"permission_mode":"request-review"}}"#,
        r#"{"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"user_input"}}"#,
        r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":100,"output_tokens":5,"cache_read_tokens":999,"total_tokens":105}}}"#,
        r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"view_file"}}"#,
        r#"{"event":"step_update","step_update":{"step_index":2,"state":"ERROR","step_type":"tool","tool_name":"view_file"}}"#,
        r#"{"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"agent_response","text_delta":"hi"}}"#,
        r#"{"event":"step_update","step_update":{"step_index":3,"state":"DONE","step_type":"agent_response","usage":{"total_tokens":10}}}"#,
        result,
    ]
    .join("\n")
}

#[test]
fn antigravity_events_give_the_answer_the_tokens_and_the_counts() {
    let log = agy_log(
        r#"{"event":"result","result":{"status":"SUCCESS","response":"hello\n","usage":{"total_tokens":5000}}}"#,
    );
    let got = run(Client::Antigravity, &log, &agy(|_| {})).unwrap();
    assert_eq!(got.report.as_deref(), Some("hello"));
    // The result counts the whole conversation, so the steps are what is added up.
    assert_eq!((got.cost_usd, got.tokens), (None, Some(115)));
    assert_eq!((got.usage.turns, got.usage.tool_calls), (2, 1));
}

#[test]
fn antigravity_takes_structured_output_only_with_its_schema() {
    let worker = agy(|i| i.output_schema = "WorkerReport.v1".into());
    let report =
        json!({"version": "WorkerReport.v1", "summary": "new", "changed_paths": [], "notes": ""});
    let stale =
        json!({"version": "WorkerReport.v1", "summary": "old", "changed_paths": [], "notes": ""});
    let with = json!({"event": "result", "result": {"status": "SUCCESS", "response": "x",
        "structured_output": report, "json_schema": {}}});
    let got = run(Client::Antigravity, &agy_log(&with.to_string()), &worker).unwrap();
    assert!(got.report.unwrap().contains("new"));
    let without = json!({"event": "result", "result": {"status": "SUCCESS",
        "response": report.to_string(), "structured_output": stale}});
    let got = run(Client::Antigravity, &agy_log(&without.to_string()), &worker).unwrap();
    assert!(got.report.unwrap().contains("new"));
}

#[test]
fn antigravity_refused_or_unfinished_turns_are_not_answers() {
    for result in [
        r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command"}]}}"#,
        r#"{"event":"result","result":{"status":"ERROR","response":"x","error":"quota"}}"#,
        r#"{"event":"step_update","step_update":{}}"#,
    ] {
        let failed = run(Client::Antigravity, &agy_log(result), &agy(|_| {})).unwrap_err();
        assert_eq!(failed.code, "client_failed", "{result}");
    }
}

#[test]
fn antigravity_has_to_start_in_the_mode_and_with_the_tools_asked_for() {
    let start = |first: Option<&str>| {
        let expect = Expect {
            mode: "request-review",
            tools: antigravity::known_tools(),
            user_config: false,
            memory: false,
        };
        let mismatch = Arc::new(AtomicBool::new(false));
        let mut stream = Stream::new(
            Client::Antigravity,
            Arc::new(Redactor::new([])),
            None,
            (Some(10), Some(10)),
            Arc::new(AtomicBool::new(false)),
            (Some(expect), mismatch),
        );
        if let Some(first) = first {
            stream.feed(format!("{first}\n").as_bytes());
        }
        stream.feed(br#"{"event":"result","result":{"status":"SUCCESS","response":"ok"}}"#);
        stream
            .close()
            .result(End::Exit(Some(0)), &agy(|_| {}), &Redactor::new([]))
            .map(|r| r.report)
            .map_err(|e| e.code)
    };
    let init = |mode: &str, tool: &str| {
        json!({"event": "init", "conversation_id": "c-1",
            "init": {"permission_mode": mode, "tools": [tool]}})
        .to_string()
    };
    assert_eq!(
        start(Some(&init("request-review", "view_file"))),
        Ok(Some("ok".into()))
    );
    for first in [
        Some(init("always-proceed", "view_file")),
        Some(init("request-review", "brand_new_tool")),
        None,
    ] {
        assert_eq!(start(first.as_deref()), Err("client_mismatch"), "{first:?}");
    }
}
