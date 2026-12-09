use super::*;

// ---- Sanitization & stateful streaming redaction ---------------------------

/// Strips terminal escape sequences (CSI/OSC/ESC), control characters (keeping `\n` when
/// `keep_newlines` is true), and invisible Unicode format/bidi characters WITHOUT trimming
/// leading/trailing spaces and WITHOUT truncating lines at `LINE_CHARS`.
fn strip_unsafe(text: &str, keep_newlines: bool, cap: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if count >= cap {
            break;
        }
        match c {
            '\u{1b}' | '\u{9b}' => {
                let csi = c == '\u{9b}' || chars.next_if_eq(&'[').is_some();
                if csi {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else if chars.next_if_eq(&']').is_some() {
                    while let Some(next) = chars.next() {
                        if next == '\u{7}'
                            || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some())
                        {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\r' => {
                if keep_newlines && chars.peek() == Some(&'\n') {
                    // Drop CR of CRLF; LF follows.
                } else if keep_newlines {
                    out.push('\n');
                    count += 1;
                } else {
                    out.push(' ');
                    count += 1;
                }
            }
            '\n' => {
                out.push(if keep_newlines { '\n' } else { ' ' });
                count += 1;
            }
            '\t' => {
                out.push(' ');
                count += 1;
            }
            '\u{2028}' | '\u{2029}' => {
                out.push(if keep_newlines { '\n' } else { ' ' });
                count += 1;
            }
            c if c.is_control() => {
                out.push(' ');
                count += 1;
            }
            c if is_format_char(c) => {}
            c => {
                out.push(c);
                count += 1;
            }
        }
    }
    out
}

pub(super) fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Sanitizes multi-line untrusted text while preserving spaces, newlines and honoring `cap`.
pub fn sanitize_multiline(redactor: &Redactor, text: &str, cap: usize) -> String {
    let cleaned = strip_unsafe(text, true, cap.saturating_mul(2).max(cap));
    let redacted = redactor.text(&cleaned);
    redacted.chars().take(cap).collect()
}

/// Single-line sanitized & redacted string bounded to `cap` characters.
pub fn sanitize_line(redactor: &Redactor, text: &str, cap: usize) -> String {
    let cleaned = strip_unsafe(text, false, cap.saturating_mul(2).max(cap));
    redactor.text(&cleaned).trim().chars().take(cap).collect()
}

/// Stateful redactor for one streaming text item (`AgentMessage` or `Reasoning`).
/// Tracks open multiline PEM blocks across chunks and re-redacts a rolling boundary window
/// so secrets split across deltas (including `-----BEGIN ...` and provider tokens) never leak,
/// while preserving whitespace between token chunks.
#[derive(Default, Debug)]
pub struct StreamRedactor {
    in_pem_block: bool,
    pem_bytes: usize,
    pem_tail: String,
}

impl StreamRedactor {
    pub fn push(&mut self, redactor: &Redactor, accumulated: &mut String, delta: &str, cap: usize) {
        if delta.is_empty() || accumulated.chars().count() >= cap {
            return;
        }
        let cleaned = strip_unsafe(delta, true, cap.saturating_mul(2).max(cap));
        if cleaned.is_empty() {
            return;
        }

        let mut slice = cleaned.as_str();
        if self.in_pem_block {
            // Keep a small tail across chunks in case `-----END ...-----` is split across deltas.
            let mut probe = std::mem::take(&mut self.pem_tail);
            probe.push_str(slice);
            if let Some(end_idx) = find_pem_close(&probe) {
                self.in_pem_block = false;
                self.pem_bytes = 0;
                let remainder = probe[end_idx..].to_owned();
                if !remainder.is_empty() {
                    self.push_non_pem(redactor, accumulated, &remainder, cap);
                }
                return;
            }
            self.pem_bytes = self.pem_bytes.saturating_add(slice.len());
            if self.pem_bytes > MAX_PEM_BLOCK_BYTES {
                self.in_pem_block = false;
                self.pem_bytes = 0;
            } else {
                // Retain last 64 chars to detect a split closing banner.
                let keep = probe.chars().count().saturating_sub(64);
                let byte = probe.char_indices().nth(keep).map_or(0, |(i, _)| i);
                self.pem_tail = probe[byte..].to_owned();
            }
            return;
        }

        // Handle normal text (which may open a new PEM block, possibly split with the tail).
        self.push_non_pem(redactor, accumulated, slice, cap);
        let _ = &mut slice;
    }

    fn push_non_pem(
        &mut self,
        redactor: &Redactor,
        accumulated: &mut String,
        cleaned_delta: &str,
        cap: usize,
    ) {
        let keep_prefix_chars = accumulated
            .chars()
            .count()
            .saturating_sub(STREAM_REDACT_WINDOW_CHARS);
        let split_byte = accumulated
            .char_indices()
            .nth(keep_prefix_chars)
            .map_or(accumulated.len(), |(idx, _)| idx);

        let mut window = accumulated[split_byte..].to_owned();
        window.push_str(cleaned_delta);

        // Detect an unclosed PEM block beginning inside `window` BEFORE `redactor.text` erases
        // the `-----BEGIN ` header. Preserve the trailing 64 chars so a closing `-----END ` banner
        // split across the opening chunk and the next chunk is still recognized.
        if let Some(begin_at) = window.rfind("-----BEGIN ")
            && find_pem_close(&window[begin_at..]).is_none()
        {
            self.in_pem_block = true;
            self.pem_bytes = window.len().saturating_sub(begin_at);
            self.pem_tail = window[begin_at..]
                .chars()
                .rev()
                .take(64)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
        }

        let redacted_window: String = redactor
            .text(&window)
            .chars()
            .take(cap.saturating_sub(keep_prefix_chars))
            .collect();
        accumulated.truncate(split_byte);
        accumulated.push_str(&redacted_window);
    }
}

fn find_pem_close(text: &str) -> Option<usize> {
    let at = text.find("-----END ")?;
    let after = at + "-----END ".len();
    let close = text[after..].find("-----")?;
    Some(after + close + 5)
}

/// Builds a `Redactor` seeded with secret-looking environment variables from the host process.
pub fn default_redactor() -> Redactor {
    let env: Vec<_> = std::env::vars_os()
        .filter_map(|(k, v)| {
            let name = k.to_string_lossy().to_ascii_lowercase();
            let value = v.to_string_lossy().into_owned();
            let named = ["token", "secret", "password", "key", "auth"]
                .iter()
                .any(|w| name.contains(w));
            let proxy = name.ends_with("_proxy") && value.contains('@');
            (named || proxy).then_some(value)
        })
        .collect();
    Redactor::new(env)
}
