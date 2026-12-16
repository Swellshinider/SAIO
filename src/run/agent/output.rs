use super::*;

// ---- Output ----------------------------------------------------------------

/// Cuts a byte stream into lines, none longer than `MAX_LINE` unless another limit is
/// given. What is past the limit is thrown away and the line is flagged as cut.
#[derive(Default)]
pub struct Lines {
    buffer: Vec<u8>,
    cut: bool,
    max: Option<usize>,
}

impl Lines {
    pub fn up_to(max: usize) -> Self {
        Self {
            max: Some(max),
            ..Self::default()
        }
    }

    pub fn feed(&mut self, chunk: &[u8], line: &mut dyn FnMut(&[u8], bool)) {
        let mut rest = chunk;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            self.take(&rest[..end]);
            self.emit(line);
            rest = &rest[end + 1..];
        }
        self.take(rest);
    }

    /// The last line of a stream that does not end with a line break.
    pub fn finish(&mut self, line: &mut dyn FnMut(&[u8], bool)) {
        self.emit(line);
    }

    fn take(&mut self, bytes: &[u8]) {
        let room = self
            .max
            .unwrap_or(MAX_LINE)
            .saturating_sub(self.buffer.len());
        if bytes.len() > room {
            self.cut = true;
        }
        self.buffer
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    fn emit(&mut self, line: &mut dyn FnMut(&[u8], bool)) {
        if !self.buffer.is_empty() || self.cut {
            let mut bytes = self.buffer.as_slice();
            if bytes.last() == Some(&b'\r') {
                bytes = &bytes[..bytes.len() - 1];
            }
            line(bytes, self.cut);
        }
        self.buffer.clear();
        self.cut = false;
    }
}

/// The most message, tool-call and item ids kept to count each once. Past it every
/// one counts as new, which can only make a limit trip sooner.
const MAX_IDS: usize = 100_000;

fn count(value: &Value, key: &str) -> u64 {
    value[key].as_u64().unwrap_or(0)
}

impl Events {
    /// Reads one line. Anything that is not an event the client defines is ignored.
    pub fn line(&mut self, client: Client, line: &str) {
        if !line.starts_with('{') {
            return;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            return;
        };
        match client {
            Client::ClaudeCode => self.claude(&event),
            Client::Codex => self.codex(&event),
            Client::Antigravity => self.antigravity(&event),
        }
    }

    /// `true` the first time `key` is seen (and always once too many are kept).
    fn first(&mut self, key: String) -> bool {
        self.seen.len() >= MAX_IDS || self.seen.insert(key)
    }

    fn claude(&mut self, event: &Value) {
        match event["type"].as_str() {
            Some("system") if event["subtype"] == "init" => self.init(event),
            Some("assistant") => {
                let message = &event["message"];
                let id = message["id"].as_str();
                if id.is_none_or(|id| self.first(format!("m:{id}"))) {
                    self.turns += 1;
                }
                let blocks = message["content"].as_array().into_iter().flatten();
                for block in blocks.filter(|b| b["type"] == "tool_use") {
                    let key = block["id"].as_str().map(|id| format!("t:{id}"));
                    if key.is_none_or(|key| self.first(key)) {
                        self.tool_calls += 1;
                    }
                }
                let usage = &message["usage"];
                if let (Some(id), true) = (id, usage.is_object())
                    && (self.message_tokens.len() < MAX_IDS || self.message_tokens.contains_key(id))
                {
                    let used = count(usage, "input_tokens")
                        + count(usage, "output_tokens")
                        + count(usage, "cache_creation_input_tokens");
                    let seen = self.message_tokens.entry(id.to_owned()).or_insert(0);
                    *seen = (*seen).max(used);
                }
            }
            Some("result") => {
                let subtype = event["subtype"].as_str().unwrap_or("");
                self.done = true;
                // An error can come with the subtype `success`, `is_error` is what counts.
                self.failed =
                    event["is_error"].as_bool().unwrap_or(false) || subtype.starts_with("error");
                self.over_budget = subtype == "error_max_budget_usd";
                self.cost = event["total_cost_usd"]
                    .as_f64()
                    .filter(|c| c.is_finite() && *c >= 0.0);
                let usage = &event["usage"];
                if usage.is_object() {
                    self.tokens = Some(
                        count(usage, "input_tokens")
                            + count(usage, "output_tokens")
                            + count(usage, "cache_creation_input_tokens"),
                    );
                }
                self.text = match event.get("structured_output") {
                    Some(v) if !v.is_null() => Some(v.to_string()),
                    _ => event["result"].as_str().map(str::to_owned),
                };
            }
            _ => {}
        }
    }

    /// The start-up event: the permission mode that SAIO's settings file gave, no tool the
    /// plan did not name (the structured output tool aside) and no MCP server (the memory
    /// tool's aside, when it is on), unless the operator's own configuration is loaded. A client that says otherwise did not apply what
    /// SAIO asked, and is stopped.
    fn init(&mut self, event: &Value) {
        self.init_seen = true;
        self.start_session(event["session_id"].as_str());
        let Some(expect) = &self.expect else {
            return;
        };
        let mode = event["permissionMode"].as_str() == Some(expect.mode);
        let tools = event["tools"].as_array().is_some_and(|tools| {
            tools.iter().all(|t| {
                t.as_str().is_some_and(|t| {
                    t == "StructuredOutput"
                        || expect.tools.iter().any(|e| e == t)
                        || (expect.memory && crate::memory::is_claude_tool(t))
                        || (expect.user_config && t.starts_with("mcp__"))
                })
            })
        });
        let mcp = expect.user_config
            || crate::memory::claude_servers_ok(&event["mcp_servers"], expect.memory);
        self.mismatch |= !(mode && tools && mcp);
    }

    fn start_session(&mut self, id: Option<&str>) {
        if self.native {
            let valid = id.is_some_and(session_uuid)
                && self
                    .expected_session
                    .as_deref()
                    .is_none_or(|expected| Some(expected) == id)
                && self
                    .session
                    .as_deref()
                    .is_none_or(|previous| Some(previous) == id);
            if !valid {
                self.mismatch = true;
                return;
            }
        }
        if let Some(id) = id.filter(|id| safe_session(id)) {
            self.session = Some(id.to_owned());
        }
    }

    pub fn native_session(&self) -> Option<&str> {
        if self.native && !self.mismatch {
            self.session.as_deref()
        } else {
            None
        }
    }

    pub fn mismatched(&self) -> bool {
        self.mismatch
    }

    fn codex(&mut self, event: &Value) {
        match event["type"].as_str() {
            // An item completes once, but one that is repeated is still one.
            Some("item.completed") => {
                let item = &event["item"];
                let new = item["id"]
                    .as_str()
                    .is_none_or(|id| self.first(format!("i:{id}")));
                if !new {
                    return;
                }
                match item["type"].as_str() {
                    Some("agent_message") => {
                        self.turns += 1;
                        self.text = item["text"].as_str().map(str::to_owned);
                    }
                    Some("command_execution" | "file_change" | "mcp_tool_call" | "web_search") => {
                        self.tool_calls += 1;
                    }
                    _ => {}
                }
            }
            Some("thread.started") => {
                self.start_session(event["thread_id"].as_str());
            }
            Some("turn.completed") => {
                self.done = true;
                let usage = &event["usage"];
                let used = count(usage, "input_tokens") + count(usage, "output_tokens");
                self.tokens = Some(self.tokens.unwrap_or(0) + used);
            }
            // `error` events are often a retry the client recovers from.
            Some("turn.failed") => self.failed = true,
            _ => {}
        }
    }

    fn antigravity(&mut self, event: &Value) {
        match event["event"].as_str().unwrap_or_default() {
            // The permission mode that SAIO's settings file gave, and no tool SAIO does not
            // know, or nothing says whether the profile allows it.
            "init" => {
                self.init_seen = true;
                self.start_session(event["conversation_id"].as_str());
                let Some(expect) = &self.expect else {
                    return;
                };
                let init = &event["init"];
                let mode = init["permission_mode"].as_str() == Some(expect.mode);
                let tools = init["tools"].as_array().is_some_and(|tools| {
                    tools
                        .iter()
                        .all(|t| expect.tools.iter().any(|e| t.as_str() == Some(e)))
                });
                self.mismatch |= !(mode && tools);
            }
            "step_update" => {
                let step = &event["step_update"];
                let index = step["step_index"].as_u64();
                let kind = step["step_type"].as_str().unwrap_or_default();
                let state = step["state"].as_str();
                // A refused tool call ends in `ERROR`, and is still a call.
                if !(state == Some("DONE") || state == Some("ERROR") && kind == "tool") {
                    return;
                }
                if index.is_some_and(|i| !self.first(format!("s:{i}"))) {
                    return;
                }
                match kind {
                    "agent_response" => self.turns += 1,
                    "tool" => self.tool_calls += 1,
                    _ => {}
                }
                if let (Some(index), Some(used)) = (index, step["usage"]["total_tokens"].as_u64())
                    && self.message_tokens.len() < MAX_IDS
                {
                    self.message_tokens.insert(index.to_string(), used);
                }
            }
            "result" => {
                let result = &event["result"];
                self.done = true;
                // A refused permission prompt ends the turn as a success with no answer.
                self.failed = result["status"] != "SUCCESS"
                    || result["denied_actions"]
                        .as_array()
                        .is_some_and(|denied| !denied.is_empty());
                // The result counts the whole conversation, earlier starts included, so what
                // the steps add up to is what this start used.
                if self.message_tokens.is_empty() {
                    self.tokens = result["usage"]["total_tokens"].as_u64();
                }
                // A resumed run without a schema repeats an earlier `structured_output`.
                let structured = result
                    .get("json_schema")
                    .and_then(|_| result.get("structured_output"))
                    .filter(|v| !v.is_null());
                self.text = match structured {
                    Some(v) => Some(v.to_string()),
                    None => result["response"].as_str().map(|t| t.trim().to_owned()),
                };
            }
            _ => {}
        }
    }

    /// The profile's limits on turns and tool calls, which neither client takes.
    pub fn over_limit(&self, max_turns: Option<u32>, max_tool_calls: Option<u32>) -> bool {
        max_turns.is_some_and(|max| self.turns > max)
            || max_tool_calls.is_some_and(|max| self.tool_calls > max)
    }

    /// What was used so far: the result's own count, or what the messages add up to.
    pub(super) fn used_tokens(&self) -> Option<u64> {
        self.tokens.or_else(|| {
            let sum: u64 = self.message_tokens.values().sum();
            (sum > 0).then_some(sum)
        })
    }

    fn fail(&self, code: Failure) -> AgentFailure {
        AgentFailure {
            code,
            cost_usd: self.cost,
            tokens: self.used_tokens(),
            usage: self.usage(),
            checkpoint: None,
            session: None,
            reported_session_cost_usd: None,
        }
    }

    fn usage(&self) -> crate::model::AgentUsage {
        crate::model::AgentUsage {
            turns: self.turns,
            tool_calls: self.tool_calls,
            seconds: 0,
        }
    }

    /// How the run ended, as the backend's answer. A failure carries what the
    /// client was seen to spend, a cost only when it got as far as reporting one.
    pub fn result(
        &self,
        end: End,
        profile: &AgentProfile,
        redactor: &Redactor,
    ) -> Result<AgentResult, AgentFailure> {
        match end {
            End::NotStarted => return Err(self.fail("client_failed")),
            End::Timeout => return Err(self.fail("timeout")),
            End::Stopped(reason) => return Err(self.fail(reason)),
            End::Exit(code) => {
                // A client that never said what it was, or said it was not as asked.
                if self.mismatch || (self.expect.is_some() && !self.init_seen) {
                    return Err(self.fail("client_mismatch"));
                }
                if self.native && self.session.is_none() && code == Some(0) && self.done {
                    return Err(self.fail("client_mismatch"));
                }
                if self.over_limit(profile.limits.max_turns, profile.limits.max_tool_calls) {
                    return Err(self.fail("limit_exceeded"));
                }
                if self.over_budget {
                    return Err(self.fail("budget_exceeded"));
                }
                if code != Some(0) || self.failed || !self.done {
                    return Err(self.fail("client_failed"));
                }
            }
        }
        let name = profile.output_schema.trim();
        let text = if self.asking {
            let text = self
                .text
                .as_deref()
                .ok_or_else(|| self.fail("invalid_report"))?;
            match report::read_asking(name, text).map_err(|code| self.fail(code))? {
                report::Asked::Report(text) => Some(text),
                report::Asked::Question(question) => {
                    return Ok(AgentResult {
                        cost_usd: self.cost,
                        tokens: self.used_tokens(),
                        question: Some(
                            redactor
                                .text(&question)
                                .chars()
                                .take(report::MAX_QUESTION)
                                .collect(),
                        ),
                        session: self.session.clone(),
                        usage: self.usage(),
                        ..AgentResult::default()
                    });
                }
            }
        } else {
            self.text.clone()
        };
        let (verdict, report) = if report::known(name) {
            let text = text.as_deref().ok_or_else(|| self.fail("invalid_report"))?;
            let parsed = report::validate(name, text).map_err(|code| self.fail(code))?;
            // Strings are redacted before the report is written out, so what is taken
            // out can never leave the JSON broken.
            let parsed = parsed.redacted(&|s| redactor.text(s));
            (parsed.verdict(), Some(parsed.to_json()))
        } else {
            let text = text.as_deref();
            (None, text.map(|t| redactor.text(&report::free_text(t))))
        };
        Ok(AgentResult {
            verdict,
            cost_usd: self.cost,
            tokens: self.used_tokens(),
            report,
            usage: self.usage(),
            ..AgentResult::default()
        })
    }
}

impl Stream {
    pub fn new(
        client: Client,
        redactor: Arc<Redactor>,
        log: Option<std::fs::File>,
        limits: (Option<u32>, Option<u32>),
        over_limit: Arc<AtomicBool>,
        (expect, mismatch): (Option<Expect>, Arc<AtomicBool>),
    ) -> Self {
        Self {
            client,
            lines: Lines::default(),
            events: Events {
                expect,
                ..Events::default()
            },
            redactor,
            scrub: Scrub::default(),
            log,
            log_bytes: 0,
            log_max: LOG_MAX,
            limits,
            over_limit,
            mismatch,
            closed: false,
        }
    }

    /// Reads the final message as a question or a report, for an agent that may ask.
    /// `resume` is the session being continued: it stays the session if the client does not name
    /// one again.
    pub fn asking(mut self, asking: bool, resume: Option<&str>) -> Self {
        self.events.asking = asking;
        self.events.session = resume.map(str::to_owned);
        self
    }

    pub fn native(mut self, expected_session: Option<&str>) -> Self {
        self.events.native = true;
        self.events.session = None;
        self.events.expected_session = expected_session.map(str::to_owned);
        self
    }

    pub fn native_session(&self) -> Option<&str> {
        if self.closed {
            return None;
        }
        self.events.native_session()
    }

    pub fn feed(&mut self, chunk: &[u8]) {
        if self.closed {
            return;
        }
        let mut lines = std::mem::take(&mut self.lines);
        lines.feed(chunk, &mut |bytes, cut| self.line(bytes, cut));
        self.lines = lines;
    }

    /// Reads what is left, and stops taking more: a program that is still
    /// writing after this returns is ignored.
    pub fn close(&mut self) -> &Events {
        if !self.closed {
            let mut lines = std::mem::take(&mut self.lines);
            lines.finish(&mut |bytes, cut| self.line(bytes, cut));
            self.closed = true;
            self.log = None;
        }
        &self.events
    }

    fn line(&mut self, bytes: &[u8], was_cut: bool) {
        let text = String::from_utf8_lossy(bytes);
        if !was_cut {
            self.events.line(self.client, &text);
            if self.events.over_limit(self.limits.0, self.limits.1) {
                self.over_limit.store(true, Ordering::SeqCst);
            }
            if self.events.mismatch {
                self.mismatch.store(true, Ordering::SeqCst);
            }
        }
        if self.log.is_none() {
            return;
        }
        // Redacted before it is cut, so a secret is never left half there.
        let redacted = self.scrub.line(&self.redactor, &text);
        // A JSON line over the limit is shortened first: that is also redacted, string by string.
        let short = (!was_cut && redacted.len() > LOG_LINE)
            .then(|| shorten(&redacted, &self.redactor))
            .flatten();
        let shortened = short.is_some();
        let redacted = short.unwrap_or(redacted);
        let kept = cut(&redacted, LOG_LINE);
        let json = shortened
            || (!was_cut
                && kept.len() == redacted.len()
                && redacted.starts_with('{')
                && serde_json::from_str::<serde::de::IgnoredAny>(&redacted).is_ok());
        // A line that is not JSON, or was cut, is wrapped, so the log stays JSON lines.
        let entry = if json {
            redacted.clone()
        } else {
            json!({"saio": "text", "cut": was_cut || kept.len() < redacted.len(), "text": kept})
                .to_string()
        };
        self.write(&entry);
    }

    fn write(&mut self, entry: &str) {
        use std::io::Write;
        let Some(file) = self.log.as_mut() else {
            return;
        };
        let size = entry.len() as u64 + 1;
        let full = self.log_bytes + size > self.log_max;
        let note = r#"{"saio":"log_full"}"#;
        let text = if full { note } else { entry };
        let written = writeln!(file, "{text}").is_ok() && file.flush().is_ok();
        self.log_bytes += size;
        if full || !written {
            // Past the limit, or the disk refused: stop logging, keep reading.
            self.log = None;
        }
    }
}
