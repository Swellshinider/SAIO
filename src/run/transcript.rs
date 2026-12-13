//! The chat of one step, read back from its redacted event log. A client prints one JSON event
//! per line; this turns the lines into what a person follows: what the agent said, what it
//! thought, and one row per tool call with its input and output. Pure: no files, no clock.
//!
//! The text is an agent's, so it is data and never interpreted. Every string is cleaned after
//! the JSON is decoded (an escape such as `\u001b` becomes a control character only then), cut
//! to a bound, and never read as a path, a link or Markdown.

use std::collections::HashMap;

use serde_json::Value;

use super::logs::plain;

/// The most characters kept of what an agent said or thought, of a tool's input and output, of
/// a name and of the one-line summary of a call.
const TEXT_CAP: usize = 8000;
const IO_CAP: usize = 4000;
const NAME_CAP: usize = 80;
const SUMMARY_CAP: usize = 160;
/// The input fields that say best what a call does, in the order they are tried.
const SUMMARY_KEYS: [&str; 7] = [
    "command",
    "file_path",
    "path",
    "pattern",
    "url",
    "query",
    "description",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolState {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub summary: String,
    pub input: String,
    pub output: Option<String>,
    pub state: ToolState,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Text(String),
    Thinking(String),
    Tool(Tool),
    Started {
        model: String,
    },
    Finished {
        failed: bool,
        turns: Option<u64>,
        cost: Option<f64>,
        /// Why a failed run said it failed, when the client said.
        message: Option<String>,
    },
    /// A line that is not an event, or one SAIO cut because it was too long.
    Raw(String),
    /// The log reached its size limit, so what follows was not kept.
    Full,
    /// An event too long to keep whole, cut in the log. Its text is not shown.
    Cut,
}

/// The entries the lines say, oldest first. Lines this does not know are left out.
pub fn parse(lines: &[String]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut tools: HashMap<String, usize> = HashMap::new();
    // Antigravity's answers come in pieces: where each step's row is, and its text so far.
    let mut said: HashMap<u64, (Option<usize>, String)> = HashMap::new();
    for line in lines {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            out.push(Entry::Raw(clean(line, TEXT_CAP)));
            continue;
        };
        if let Some(kind) = event["saio"].as_str() {
            match kind {
                "text" => {
                    let text = event["text"].as_str().unwrap_or("");
                    let half = [r#"{"type":""#, r#"{"event":""#]
                        .iter()
                        .any(|start| text.starts_with(start));
                    if event["cut"] == true && half {
                        // Half an event: never shown as text, and a tool it answers is done.
                        finish_cut(text, &mut out, &tools);
                        if !matches!(out.last(), Some(Entry::Cut)) {
                            out.push(Entry::Cut);
                        }
                    } else {
                        out.push(Entry::Raw(clean(text, TEXT_CAP)));
                    }
                }
                "log_full" => out.push(Entry::Full),
                _ => {}
            }
            continue;
        }
        if let Some(kind) = event["event"].as_str() {
            antigravity(kind, &event, &mut out, &mut tools, &mut said);
            continue;
        }
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => out.push(Entry::Started {
                model: clean(event["model"].as_str().unwrap_or(""), NAME_CAP),
            }),
            Some("assistant") => {
                for block in blocks(&event) {
                    match block["type"].as_str() {
                        Some("text") => speak(&mut out, block["text"].as_str(), false),
                        Some("thinking") => speak(&mut out, block["thinking"].as_str(), true),
                        Some("tool_use") => {
                            let id = block["id"].as_str().unwrap_or("");
                            if !tools.contains_key(id) {
                                tools.insert(id.to_owned(), out.len());
                                out.push(Entry::Tool(claude_tool(block)));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("user") => {
                for block in blocks(&event).filter(|b| b["type"] == "tool_result") {
                    let found = block["tool_use_id"].as_str().and_then(|id| tools.get(id));
                    if let Some(Entry::Tool(tool)) = found.and_then(|i| out.get_mut(*i)) {
                        let text = result_text(&block["content"]);
                        tool.output = Some(clean(&text, IO_CAP)).filter(|t| !t.is_empty());
                        tool.state = if block["is_error"].as_bool().unwrap_or(false) {
                            ToolState::Failed
                        } else {
                            ToolState::Done
                        };
                    }
                }
            }
            Some("result") => {
                let failed = event["is_error"].as_bool().unwrap_or(false)
                    || event["subtype"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("error"));
                out.push(Entry::Finished {
                    failed,
                    turns: event["num_turns"].as_u64(),
                    cost: event["total_cost_usd"]
                        .as_f64()
                        .filter(|c| c.is_finite() && *c >= 0.0),
                    message: failure_message(failed, event["result"].as_str()),
                });
            }
            Some("item.started" | "item.completed") => codex(&event, &mut out, &mut tools),
            Some("turn.completed") => out.push(finished(false, None)),
            Some("turn.failed") => out.push(finished(
                true,
                failure_message(true, event["error"]["message"].as_str()),
            )),
            _ => {}
        }
    }
    out
}

/// Where `"key"` is a key in raw JSON text: its place and what follows its colon. A string
/// value in the text has its quotes escaped, so a key cannot be spoofed from inside one.
fn keys<'a>(text: &'a str, key: &str) -> Vec<(usize, &'a str)> {
    let pattern = format!("\"{key}\"");
    text.match_indices(&pattern)
        .filter_map(|(at, _)| {
            let rest = text[at + pattern.len()..].trim_start();
            Some((at, rest.strip_prefix(':')?.trim_start()))
        })
        .collect()
}

/// A tool whose result was in a cut event is done, or failed when the part of the event that is
/// left says so. Its output is lost. Claude names the tool in `tool_use_id`, and Codex in the
/// `id` of an `item.completed`.
fn finish_cut(text: &str, out: &mut [Entry], tools: &HashMap<String, usize>) {
    let mut close = |id: &str, failed: bool| {
        if let Some(Entry::Tool(tool)) = tools.get(id).and_then(|i| out.get_mut(*i))
            && tool.state == ToolState::Running
        {
            tool.state = if failed {
                ToolState::Failed
            } else {
                ToolState::Done
            };
        }
    };
    let id_of = |rest: &str| {
        rest.strip_prefix('"')
            .and_then(|r| r.split('"').next())
            .unwrap_or("")
            .to_owned()
    };
    let results = keys(text, "tool_use_id");
    for (n, (at, rest)) in results.iter().enumerate() {
        let end = results.get(n + 1).map_or(text.len(), |(next, _)| *next);
        let failed = keys(&text[*at..end], "is_error")
            .iter()
            .any(|(_, value)| value.starts_with("true"));
        close(&id_of(rest), failed);
    }
    if text.starts_with(r#"{"type":"item.completed""#)
        && let Some((_, rest)) = keys(text, "id").first()
    {
        close(&id_of(rest), false);
    }
}

fn finished(failed: bool, message: Option<String>) -> Entry {
    Entry::Finished {
        failed,
        turns: None,
        cost: None,
        message,
    }
}

/// What a client said about a failure, cleaned. Nothing when the run did not fail.
fn failure_message(failed: bool, text: Option<&str>) -> Option<String> {
    text.filter(|_| failed)
        .map(|t| clean(t, TEXT_CAP))
        .filter(|t| !t.trim().is_empty())
}

/// The content blocks of a Claude message event.
fn blocks(event: &Value) -> impl Iterator<Item = &Value> {
    event["message"]["content"].as_array().into_iter().flatten()
}

fn speak(out: &mut Vec<Entry>, text: Option<&str>, thinking: bool) {
    let text = clean(text.unwrap_or(""), TEXT_CAP);
    if text.trim().is_empty() {
        return;
    }
    out.push(if thinking {
        Entry::Thinking(text)
    } else {
        Entry::Text(text)
    });
}

fn claude_tool(block: &Value) -> Tool {
    let input = &block["input"];
    Tool {
        name: clean(block["name"].as_str().unwrap_or(""), NAME_CAP),
        summary: SUMMARY_KEYS
            .iter()
            .find_map(|key| input[*key].as_str())
            .map(summary)
            .unwrap_or_default(),
        input: clean(&show(input), IO_CAP),
        output: None,
        state: ToolState::Running,
    }
}

/// A tool result is a string or a list of blocks with text.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The items of a Codex event are matched on their id, so one that starts and then completes
/// is one row that changes.
fn codex(event: &Value, out: &mut Vec<Entry>, tools: &mut HashMap<String, usize>) {
    let item = &event["item"];
    let done = event["type"] == "item.completed";
    let kind = item["type"].as_str().unwrap_or("");
    match kind {
        "agent_message" if done => speak(out, item["text"].as_str(), false),
        "reasoning" if done => speak(out, item["text"].as_str(), true),
        "command_execution" | "file_change" | "mcp_tool_call" | "web_search" | "todo_list" => {
            let entry = Entry::Tool(codex_tool(kind, item));
            let id = item["id"].as_str().unwrap_or("");
            match tools.get(id).and_then(|i| out.get_mut(*i)) {
                Some(slot) => *slot = entry,
                None => {
                    tools.insert(id.to_owned(), out.len());
                    out.push(entry);
                }
            }
        }
        _ => {}
    }
}

fn codex_tool(kind: &str, item: &Value) -> Tool {
    let text = |key: &str| item[key].as_str().unwrap_or("");
    let (name, summary_text, input, output) = match kind {
        "command_execution" => (
            "command".to_owned(),
            text("command").to_owned(),
            text("command").to_owned(),
            Some(text("aggregated_output").to_owned()),
        ),
        "file_change" => {
            let changes = item["changes"].as_array().map_or(&[][..], Vec::as_slice);
            let lines: Vec<String> = changes
                .iter()
                .map(|c| {
                    format!(
                        "{} {}",
                        c["kind"].as_str().unwrap_or(""),
                        c["path"].as_str().unwrap_or("")
                    )
                })
                .collect();
            let first = changes
                .first()
                .and_then(|c| c["path"].as_str())
                .unwrap_or("");
            let more = if changes.len() > 1 {
                format!(" (+{})", changes.len() - 1)
            } else {
                String::new()
            };
            (
                "file_change".to_owned(),
                format!("{first}{more}"),
                lines.join("\n"),
                None,
            )
        }
        "mcp_tool_call" => (
            format!("{}.{}", text("server"), text("tool")),
            String::new(),
            show(&item["arguments"]),
            Some(match &item["result"] {
                Value::Null => item["error"]["message"].as_str().unwrap_or("").to_owned(),
                result => match result_text(&result["content"]) {
                    text if text.is_empty() => show(result),
                    text => text,
                },
            }),
        ),
        "web_search" => (
            "web_search".to_owned(),
            text("query").to_owned(),
            text("query").to_owned(),
            None,
        ),
        _ => (
            "todo_list".to_owned(),
            String::new(),
            item["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|i| {
                    let mark = if i["completed"].as_bool().unwrap_or(false) {
                        "x"
                    } else {
                        " "
                    };
                    format!("[{mark}] {}", i["text"].as_str().unwrap_or(""))
                })
                .collect::<Vec<_>>()
                .join("\n"),
            None,
        ),
    };
    let failed = item["status"] == "failed" || item["exit_code"].as_i64().is_some_and(|c| c != 0);
    Tool {
        name: clean(&name, NAME_CAP),
        summary: summary(&summary_text),
        input: clean(&input, IO_CAP),
        output: output.map(|o| clean(&o, IO_CAP)).filter(|o| !o.is_empty()),
        state: if item["status"] == "in_progress" {
            ToolState::Running
        } else if failed {
            ToolState::Failed
        } else {
            ToolState::Done
        },
    }
}

/// The events of Antigravity. A step is matched on its index: the pieces of an answer add up
/// to one row, and a tool that starts and then ends is one row that changes.
fn antigravity(
    kind: &str,
    event: &Value,
    out: &mut Vec<Entry>,
    tools: &mut HashMap<String, usize>,
    said: &mut HashMap<u64, (Option<usize>, String)>,
) {
    match kind {
        "init" => out.push(Entry::Started {
            model: clean(event["init"]["model"].as_str().unwrap_or(""), NAME_CAP),
        }),
        "step_update" => {
            let step = &event["step_update"];
            let Some(index) = step["step_index"].as_u64() else {
                return;
            };
            match step["step_type"].as_str().unwrap_or("") {
                "agent_response" => {
                    let (row, text) = said.entry(index).or_default();
                    // Past what is shown, more pieces change nothing.
                    if text.len() <= 4 * TEXT_CAP {
                        text.push_str(step["text_delta"].as_str().unwrap_or(""));
                    }
                    let shown = clean(text, TEXT_CAP);
                    if shown.trim().is_empty() {
                        return;
                    }
                    match row.and_then(|i| out.get_mut(i)) {
                        Some(slot) => *slot = Entry::Text(shown),
                        None => {
                            *row = Some(out.len());
                            out.push(Entry::Text(shown));
                        }
                    }
                }
                "tool" => {
                    let entry = Entry::Tool(antigravity_tool(step));
                    let id = format!("step:{index}");
                    match tools.get(&id).and_then(|i| out.get_mut(*i)) {
                        Some(slot) => *slot = entry,
                        None => {
                            tools.insert(id, out.len());
                            out.push(entry);
                        }
                    }
                }
                _ => {}
            }
        }
        "result" => {
            let result = &event["result"];
            // A refused permission prompt ends the turn as a success with no answer.
            let denied: Vec<&str> = result["denied_actions"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| d["action"].as_str().unwrap_or(""))
                .collect();
            let failed = result["status"] != "SUCCESS" || !denied.is_empty();
            let refused =
                (!denied.is_empty()).then(|| format!("denied_actions: {}", denied.join(", ")));
            out.push(Entry::Finished {
                failed,
                turns: result["num_turns"].as_u64(),
                cost: None,
                message: failure_message(failed, result["error"].as_str().or(refused.as_deref())),
            });
        }
        _ => {}
    }
}

fn antigravity_tool(step: &Value) -> Tool {
    let info = &step["tool_info"];
    let input = &info["parameters"];
    // Its parameters are capitalised (`Path`, `CommandLine`).
    let first = SUMMARY_KEYS.iter().chain(&["commandline"]).find_map(|key| {
        let (_, value) = input
            .as_object()?
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))?;
        value.as_str()
    });
    let output = info["error"]["message"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| show(&info["output"]));
    Tool {
        name: clean(step["tool_name"].as_str().unwrap_or(""), NAME_CAP),
        summary: first.map(summary).unwrap_or_default(),
        input: clean(&show(input), IO_CAP),
        output: Some(clean(&output, IO_CAP)).filter(|o| !o.is_empty()),
        state: match step["state"].as_str() {
            Some("DONE") => ToolState::Done,
            Some("ERROR") => ToolState::Failed,
            _ => ToolState::Running,
        },
    }
}

/// An input as readable text: one `key: value` line per field, strings as they are written so
/// a command or a patch keeps its line breaks.
fn show(input: &Value) -> String {
    match input {
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) => format!("{key}: {text}"),
                other => format!("{key}: {other}"),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn summary(text: &str) -> String {
    clean(text.lines().next().unwrap_or(""), SUMMARY_CAP)
}

/// `text` as visible text with its line breaks, at most `cap` characters, ending in `…` when cut.
fn clean(text: &str, cap: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
            count += 1;
        }
        let line = plain(line);
        count += line.chars().count();
        out.push_str(&line);
        if count > cap {
            let mut cut: String = out.chars().take(cap).collect();
            cut.push('…');
            return cut;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_all(lines: &[&str]) -> Vec<Entry> {
        let lines: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
        parse(&lines)
    }

    fn tool(entry: &Entry) -> &Tool {
        match entry {
            Entry::Tool(tool) => tool,
            other => panic!("not a tool: {other:?}"),
        }
    }

    #[test]
    fn a_claude_stream_becomes_text_thinking_and_a_tool_with_its_result() {
        let entries = parse_all(&[
            r#"{"type":"system","subtype":"init","model":"m-1"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hmm"},{"type":"text","text":"Looking."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test\nsecond","description":"run"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"ok"}]}]}}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"num_turns":2,"total_cost_usd":0.5}"#,
        ]);
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries[0],
            Entry::Started {
                model: "m-1".into()
            }
        );
        assert_eq!(entries[1], Entry::Thinking("hmm".into()));
        assert_eq!(entries[2], Entry::Text("Looking.".into()));
        let call = tool(&entries[3]);
        assert_eq!(call.name, "Bash");
        assert_eq!(call.summary, "cargo test");
        assert!(call.input.contains("command: cargo test\nsecond"));
        assert_eq!(call.output.as_deref(), Some("ok"));
        assert_eq!(call.state, ToolState::Done);
        assert_eq!(
            entries[4],
            Entry::Finished {
                failed: false,
                turns: Some(2),
                cost: Some(0.5),
                message: None
            }
        );
    }

    #[test]
    fn a_failed_result_fails_the_tool_and_a_call_without_one_keeps_running() {
        let entries = parse_all(&[
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":"x.rs"}},{"type":"tool_use","id":"b","name":"Read","input":{"file_path":"y.rs"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"a","content":"nope","is_error":true}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"unknown","content":"x"}]}}"#,
            r#"{"type":"result","subtype":"error_max_turns"}"#,
        ]);
        assert_eq!(tool(&entries[0]).state, ToolState::Failed);
        assert_eq!(tool(&entries[0]).summary, "x.rs");
        assert_eq!(tool(&entries[1]).state, ToolState::Running);
        assert!(tool(&entries[1]).output.is_none());
        assert!(matches!(entries[2], Entry::Finished { failed: true, .. }));
        assert_eq!(entries.len(), 3);
    }

    #[test]
    fn a_failed_result_keeps_the_message_of_the_client_cleaned() {
        let claude = parse_all(&[
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Credit balance is too low \u001b[31mred"}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"all fine"}"#,
        ]);
        let Entry::Finished { message, .. } = &claude[0] else {
            panic!("not finished");
        };
        let message = message.as_deref().unwrap();
        assert!(message.starts_with("Credit balance is too low"));
        assert!(!message.contains('\u{1b}'));
        assert!(matches!(claude[1], Entry::Finished { message: None, .. }));
        let codex = parse_all(&[
            r#"{"type":"error","message":"reconnecting"}"#,
            r#"{"type":"turn.failed","error":{"message":"usage limit reached"}}"#,
        ]);
        assert_eq!(codex.len(), 1);
        assert!(matches!(
            &codex[0],
            Entry::Finished { failed: true, message: Some(m), .. } if m == "usage limit reached"
        ));
    }

    #[test]
    fn a_codex_item_that_starts_and_completes_is_one_row_that_changes() {
        let entries = parse_all(&[
            r#"{"type":"thread.started","thread_id":"x"}"#,
            r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls","status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"i0","type":"reasoning","text":"plan"}}"#,
            r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","aggregated_output":"a\nb","exit_code":2,"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"i2","type":"file_change","changes":[{"path":"a.rs","kind":"add"},{"path":"b.rs","kind":"update"}],"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"i3","type":"agent_message","text":"done"}}"#,
            r#"{"type":"turn.completed","usage":{}}"#,
        ]);
        assert_eq!(entries.len(), 5);
        let command = tool(&entries[0]);
        assert_eq!(command.state, ToolState::Failed, "a non-zero exit fails");
        assert_eq!(command.output.as_deref(), Some("a\nb"));
        assert_eq!(entries[1], Entry::Thinking("plan".into()));
        assert_eq!(tool(&entries[2]).summary, "a.rs (+1)");
        assert_eq!(tool(&entries[2]).state, ToolState::Done);
        assert_eq!(entries[3], Entry::Text("done".into()));
        assert!(matches!(entries[4], Entry::Finished { failed: false, .. }));
        let running = parse_all(&[
            r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls","status":"in_progress"}}"#,
        ]);
        assert_eq!(tool(&running[0]).state, ToolState::Running);
    }

    #[test]
    fn lines_that_are_not_events_are_kept_as_text() {
        let entries = parse_all(&[
            "not json at all",
            r#"{"saio":"text","cut":true,"text":"a long line"}"#,
            r#"{"saio":"log_full"}"#,
            "42",
            r#"{"type":"something_new"}"#,
        ]);
        assert_eq!(
            entries,
            [
                Entry::Raw("not json at all".into()),
                Entry::Raw("a long line".into()),
                Entry::Full
            ]
        );
    }

    const USE: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_01X","name":"Read","input":{"file_path":"a.rs"}}]}}"#;

    #[test]
    fn a_big_tool_result_is_the_output_of_its_tool_and_never_raw() {
        let result = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_01X","type":"tool_result","content":"280\t Self::Created => ..."}]}}"#;
        let entries = parse_all(&[USE, result]);
        assert_eq!(entries.len(), 1);
        assert_eq!(tool(&entries[0]).state, ToolState::Done);
        assert!(
            tool(&entries[0])
                .output
                .as_ref()
                .unwrap()
                .contains("Self::Created")
        );
    }

    #[test]
    fn a_cut_event_is_one_note_and_finishes_the_tool_it_answers() {
        let cut = serde_json::json!({"saio": "text", "cut": true, "text":
            r#"{"type":"user","message":{"content":[{"tool_use_id":"toolu_01X","type":"tool_result","content":"280\t Self::Cre"#})
        .to_string();
        let entries = parse_all(&[USE, &cut, &cut]);
        assert_eq!(entries.len(), 2, "consecutive cut lines merge");
        assert_eq!(tool(&entries[0]).state, ToolState::Done);
        assert_eq!(entries[1], Entry::Cut);
    }

    #[test]
    fn a_codex_mcp_result_shows_its_text_blocks() {
        let entries = parse_all(&[
            r#"{"type":"item.completed","item":{"id":"m","type":"mcp_tool_call","server":"s","tool":"t","arguments":{},"result":{"content":[{"type":"text","text":"hi"}]},"status":"completed"}}"#,
        ]);
        assert_eq!(tool(&entries[0]).output.as_deref(), Some("hi"));
    }

    fn cut_line(text: &str) -> String {
        serde_json::json!({"saio": "text", "cut": true, "text": text}).to_string()
    }

    #[test]
    fn a_cut_result_that_says_it_failed_fails_the_tool_and_spacing_does_not_matter() {
        let line = cut_line(
            r#"{"type":"user","message":{"content":[{"tool_use_id" : "toolu_01X","type":"tool_result","is_error": true,"content":"no"#,
        );
        let entries = parse_all(&[USE, &line]);
        assert_eq!(tool(&entries[0]).state, ToolState::Failed);
    }

    #[test]
    fn a_tool_id_inside_a_string_does_not_close_another_tool() {
        // The id is in the escaped content of the result of another tool, never a key.
        let line = cut_line(
            r#"{"type":"user","message":{"content":[{"tool_use_id":"other","type":"tool_result","content":"\"tool_use_id\":\"toolu_01X\" and \"is_error\":true"#,
        );
        let entries = parse_all(&[USE, &line]);
        assert_eq!(tool(&entries[0]).state, ToolState::Running);
        assert_eq!(entries[1], Entry::Cut);
    }

    #[test]
    fn a_cut_codex_item_finishes_its_tool() {
        let started = r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls","status":"in_progress"}}"#;
        let line = cut_line(
            r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","aggregated_output":"abc"#,
        );
        let entries = parse_all(&[started, &line]);
        assert_eq!(tool(&entries[0]).state, ToolState::Done);
        assert_eq!(entries[1], Entry::Cut);
    }

    #[test]
    fn a_cut_line_that_is_not_an_event_stays_text() {
        let entries = parse_all(&[&cut_line("{\n    field: 1,\n    other: \"x\"")]);
        assert!(matches!(&entries[0], Entry::Raw(t) if t.contains("field: 1")));
    }

    #[test]
    fn an_mcp_result_without_text_blocks_still_shows_something() {
        let entries = parse_all(&[
            r#"{"type":"item.completed","item":{"id":"a","type":"mcp_tool_call","server":"s","tool":"t","result":{"content":[{"type":"image","data":"zz"}]},"status":"completed"}}"#,
            r#"{"type":"item.completed","item":{"id":"b","type":"mcp_tool_call","server":"s","tool":"t","result":"plain","status":"completed"}}"#,
        ]);
        assert!(tool(&entries[0]).output.as_ref().unwrap().contains("image"));
        assert_eq!(tool(&entries[1]).output.as_deref(), Some("plain"));
    }

    #[test]
    fn decoded_escapes_and_long_output_never_reach_the_screen_raw() {
        let long = "zzzzzzzzz\n".repeat(IO_CAP);
        let line = serde_json::json!({"type": "assistant", "message": {"content": [
            {"type": "text", "text": "a\u{1b}[31mred\u{202e}b\nline two"},
            {"type": "tool_use", "id": "t", "name": "X\u{7}", "input": {"command": long}},
        ]}})
        .to_string();
        let entries = parse(&[line]);
        assert_eq!(entries[0], Entry::Text("aredb\nline two".into()));
        let call = tool(&entries[1]);
        assert_eq!(call.name, "X");
        assert_eq!(call.input.chars().count(), IO_CAP + 1);
        assert!(call.input.ends_with('…'));
        assert_eq!(call.summary, "zzzzzzzzz");
    }

    #[test]
    fn an_antigravity_stream_becomes_text_and_one_row_per_tool() {
        let entries = parse_all(&[
            r#"{"event":"init","conversation_id":"c","init":{"model":"gemini-4-carbon-low","tools":[],"permission_mode":"request-review"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"user_input"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"agent_response","usage":{"total_tokens":5}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"git status --short"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","tool_info":{"name":"run_command","parameters":{"CommandLine":"git status --short"},"output":"?? note.txt\n"}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"write_file","tool_info":{"name":"write_file","parameters":{"Path":"made.txt"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"ERROR","step_type":"tool","tool_name":"write_file","tool_info":{"name":"write_file","parameters":{"Path":"made.txt"},"error":{"type":"TOOL_ERROR","message":"Permission denied"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":5,"state":"ACTIVE","step_type":"agent_response","text_delta":"hello\n"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":5,"state":"ACTIVE","step_type":"agent_response","text_delta":"pro"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":5,"state":"DONE","step_type":"agent_response","text_delta":"be\n"}}"#,
            r#"{"event":"result","result":{"status":"SUCCESS","response":"hello\nprobe\n","num_turns":1}}"#,
        ]);
        assert_eq!(entries.len(), 5);
        assert_eq!(
            entries[0],
            Entry::Started {
                model: "gemini-4-carbon-low".into()
            }
        );
        let ran = tool(&entries[1]);
        assert_eq!(ran.summary, "git status --short");
        assert_eq!(ran.output.as_deref(), Some("?? note.txt"));
        assert_eq!(ran.state, ToolState::Done);
        let refused = tool(&entries[2]);
        assert_eq!(
            (refused.name.as_str(), refused.summary.as_str()),
            ("write_file", "made.txt")
        );
        assert_eq!(refused.output.as_deref(), Some("Permission denied"));
        assert_eq!(refused.state, ToolState::Failed);
        assert_eq!(entries[3], Entry::Text("hello\nprobe".into()));
        assert_eq!(
            entries[4],
            Entry::Finished {
                failed: false,
                turns: Some(1),
                cost: None,
                message: None
            }
        );
    }

    #[test]
    fn an_antigravity_refusal_or_error_is_a_failure_and_half_an_event_is_hidden() {
        let cut = cut_line(r#"{"event":"result","result":{"response":"abc"#);
        let entries = parse_all(&[
            r#"{"event":"result","result":{"status":"SUCCESS","response":"","denied_actions":[{"action":"command","display_name":"Bash"}]}}"#,
            r#"{"event":"result","result":{"status":"ERROR","error":"quota"}}"#,
            &cut,
        ]);
        let message = |entry: &Entry| match entry {
            Entry::Finished {
                failed: true,
                message,
                ..
            } => message.clone(),
            other => panic!("not a failure: {other:?}"),
        };
        assert_eq!(
            message(&entries[0]).as_deref(),
            Some("denied_actions: command")
        );
        assert_eq!(message(&entries[1]).as_deref(), Some("quota"));
        assert_eq!(entries[2], Entry::Cut);
    }
}
