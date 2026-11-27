//! Takes secret-looking values out of text before it is written or stored.
//!
//! This is pattern matching, not a guarantee. What it knows: the exact values
//! it is given (the secret-looking variables SAIO passed to a program), keys
//! whose name says the value is secret (`token`, `secret`, `password`, `key`,
//! `authorization`, ...) followed by `:` or `=` and a value, `Bearer` and
//! `Basic` credentials, the user part of a URL, PEM blocks, and tokens that
//! start the way the common providers' keys do (`sk-`, `ghp_`, `github_pat_`,
//! `AKIA`, `eyJ` and a few more). A secret that a model writes into a sentence,
//! with none of those around it, is written as it is.

pub const REDACTED: &str = "[redacted]";

/// Values shorter than this are not worth matching exactly: they would mangle text.
const MIN_KNOWN: usize = 6;

pub struct Redactor {
    known: Vec<String>,
}

impl Redactor {
    /// `known` are values to remove wherever they appear.
    pub fn new(known: impl IntoIterator<Item = String>) -> Self {
        let mut known: Vec<String> = known.into_iter().filter(|v| v.len() >= MIN_KNOWN).collect();
        known.sort();
        known.dedup();
        // The longest first, so a value that holds another is removed whole.
        known.sort_by_key(|v| std::cmp::Reverse(v.len()));
        Self { known }
    }

    pub fn text(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for value in &self.known {
            out = out.replace(value.as_str(), REDACTED);
        }
        let out = pem(&out);
        let out = url_users(&out);
        let out = key_values(&out);
        let out = bearer(&out);
        tokens(&out)
    }
}

fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// A key whose name says that its value is secret.
fn secret_key(ident: &str) -> bool {
    let key = ident.to_ascii_lowercase();
    const WORDS: [&str; 10] = [
        "secret",
        "password",
        "passwd",
        "passphrase",
        "apikey",
        "api_key",
        "api-key",
        "authorization",
        "credential",
        "private_key",
    ];
    WORDS.iter().any(|w| key.contains(w))
        || key.contains("private-key")
        || key == "auth"
        // `max_tokens` and `input_tokens` are numbers, not secrets.
        || (key.contains("token") && !key.contains("tokens"))
        || key.ends_with("key")
}

/// Pieces of `text` between byte positions are copied; `replace` says what to
/// change. Every position used is next to an ASCII byte, so slices stay valid UTF-8.
struct Edits<'a> {
    text: &'a str,
    out: String,
    at: usize,
}

impl<'a> Edits<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            out: String::with_capacity(text.len()),
            at: 0,
        }
    }

    /// Replaces `start..end` (not before the last edit) with `REDACTED`.
    fn replace(&mut self, start: usize, end: usize) {
        if start < self.at || end <= start {
            return;
        }
        self.out.push_str(&self.text[self.at..start]);
        self.out.push_str(REDACTED);
        self.at = end;
    }

    fn done(mut self) -> String {
        self.out.push_str(&self.text[self.at..]);
        self.out
    }
}

/// `-----BEGIN ...-----` to the matching end, or the end of the text.
fn pem(text: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    let mut edits = Edits::new(text);
    let mut from = 0;
    while let Some(found) = text[from..].find(BEGIN) {
        let start = from + found;
        let end = match text[start..].find("-----END ") {
            Some(e) => {
                let after = start + e + "-----END ".len();
                text[after..]
                    .find("-----")
                    .map_or(text.len(), |close| after + close + 5)
            }
            None => text.len(),
        };
        edits.replace(start, end);
        from = end;
    }
    edits.done()
}

/// The user and password of `scheme://user:password@host`.
fn url_users(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut edits = Edits::new(text);
    let mut from = 0;
    while let Some(found) = text[from..].find("://") {
        let start = from + found + 3;
        let span = bytes[start..]
            .iter()
            .position(|b| matches!(b, b'/' | b'?' | b'#' | b' ' | b'"' | b'\'' | b'\\' | b'@'))
            .unwrap_or(bytes.len() - start);
        if bytes.get(start + span) == Some(&b'@') {
            edits.replace(start, start + span);
        }
        from = start;
    }
    edits.done()
}

/// The value after a key that names a secret.
fn key_values(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut edits = Edits::new(text);
    let mut i = 0;
    while i < bytes.len() {
        if !is_ident(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_ident(bytes[i]) {
            i += 1;
        }
        if !secret_key(&text[start..i]) {
            continue;
        }
        let skip = |mut j: usize, set: &[u8]| {
            while j < bytes.len() && set.contains(&bytes[j]) {
                j += 1;
            }
            j
        };
        // The key's closing quote (possibly escaped), then `:` or `=`.
        let mut j = skip(i, b"\"'\\ \t");
        if !matches!(bytes.get(j), Some(b':' | b'=')) {
            continue;
        }
        j = skip(j + 1, b"\"'\\ \t");
        let value_end = |from: usize| {
            bytes[from..]
                .iter()
                .position(|b| {
                    b.is_ascii_whitespace()
                        || matches!(
                            b,
                            b'"' | b'\'' | b'\\' | b',' | b';' | b'}' | b']' | b')' | b'&'
                        )
                })
                .map_or(bytes.len(), |p| from + p)
        };
        let mut end = value_end(j);
        // `Authorization: Bearer <credential>`: the scheme is not the secret.
        let scheme = ["bearer", "basic", "token", "digest"]
            .iter()
            .any(|s| text[j..end].eq_ignore_ascii_case(s));
        if scheme && bytes.get(end) == Some(&b' ') {
            end = value_end(end + 1);
        }
        if !text[j..].starts_with("[redacted") {
            edits.replace(j, end);
        }
        i = i.max(end);
    }
    edits.done()
}

/// The credential after `Bearer` or `Basic`.
fn bearer(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut edits = Edits::new(text);
    for word in ["bearer ", "basic "] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(word) {
            let start = from + found + word.len();
            let end = bytes[start..]
                .iter()
                .position(|b| !(b.is_ascii_alphanumeric() || b"-._~+/=".contains(b)))
                .map_or(bytes.len(), |p| start + p);
            if end - start >= 8 && !text[start..].starts_with("[redacted") {
                edits.replace(start, end);
            }
            from = start;
        }
    }
    edits.done()
}

/// Tokens that start the way a provider's keys do.
fn tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut edits = Edits::new(text);
    let mut i = 0;
    while i < bytes.len() {
        let token_byte = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
        if !token_byte(bytes[i]) || (i > 0 && token_byte(bytes[i - 1])) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && token_byte(bytes[i]) {
            i += 1;
        }
        if looks_like_key(&text[start..i]) {
            edits.replace(start, i);
        }
    }
    edits.done()
}

fn looks_like_key(token: &str) -> bool {
    const PREFIXES: [(&str, usize); 14] = [
        ("sk-", 20),
        ("sk_live_", 20),
        ("rk_live_", 20),
        ("ghp_", 20),
        ("gho_", 20),
        ("ghu_", 20),
        ("ghs_", 20),
        ("ghr_", 20),
        ("github_pat_", 30),
        ("glpat-", 20),
        ("npm_", 30),
        ("AIza", 30),
        ("ya29.", 30),
        ("xox", 20),
    ];
    let aws = ["AKIA", "ASIA"].iter().any(|p| token.starts_with(p)) && token.len() >= 20;
    let jwt = token.starts_with("eyJ") && token.len() >= 30 && token.matches('.').count() >= 2;
    aws || jwt
        || PREFIXES
            .iter()
            .any(|(prefix, min)| token.starts_with(prefix) && token.len() >= *min)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact(text: &str) -> String {
        Redactor::new([]).text(text)
    }

    #[test]
    fn keys_with_a_secret_name_lose_their_value() {
        for (text, kept) in [
            (
                r#"{"api_key":"abcd1234efgh"}"#,
                r#"{"api_key":"[redacted]"}"#,
            ),
            (
                r#"{"password": "hunter2hunter2"}"#,
                r#"{"password": "[redacted]"}"#,
            ),
            ("TOKEN=abc123def456", "TOKEN=[redacted]"),
            (
                "export SAIO_CANARY_SECRET=zzz999yyy",
                "export SAIO_CANARY_SECRET=[redacted]",
            ),
            (
                "client_secret: 'shh-shh-shh'",
                "client_secret: '[redacted]'",
            ),
            (
                r#"x {\"access_token\":\"abc123\"} y"#,
                r#"x {\"access_token\":\"[redacted]\"} y"#,
            ),
            ("ssh_key = ABCDEF", "ssh_key = [redacted]"),
        ] {
            assert_eq!(redact(text), kept);
        }
        // The key rule takes the scheme word, the Basic rule takes the credential.
        let out = redact("Authorization: Basic dXNlcjpwYXNz");
        assert!(!out.contains("dXNlcjpwYXNz"), "{out}");
    }

    #[test]
    fn numbers_and_other_keys_are_left_alone() {
        for text in [
            r#"{"input_tokens":1200,"max_tokens":4096}"#,
            r#"{"type":"result","total_cost_usd":0.12}"#,
            "monkeys: 3",
            "plain text without anything",
            "commit 4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn bearer_credentials_and_provider_keys_are_removed_wherever_they_stand() {
        for secret in [
            "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUv",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz",
            "AKIAIOSFODNN7EXAMPLE",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dBjftJeZ4CVPmB92K27uhbUJU1p1r",
            "xoxb-123456789012-abcdefghijkl",
        ] {
            let line = format!("the key is {secret} ok");
            let out = redact(&line);
            assert!(!out.contains(secret), "{out}");
            assert!(out.contains("the key is [redacted] ok"), "{out}");
        }
        let out = redact("Authorization: Bearer abcdef0123456789");
        assert!(!out.contains("abcdef0123456789"), "{out}");
        let out = redact("curl -H 'bearer ABCDEFGHIJKL' x");
        assert!(!out.contains("ABCDEFGHIJKL"), "{out}");
    }

    #[test]
    fn short_look_alikes_are_kept() {
        assert_eq!(redact("sk-learn is a library"), "sk-learn is a library");
        assert_eq!(redact("Bearer short"), "Bearer short");
    }

    #[test]
    fn a_url_loses_its_user_and_password() {
        let out = redact("git clone https://alice:s3cretpw@example.com/x.git now");
        assert_eq!(out, "git clone https://[redacted]@example.com/x.git now");
        let out = redact("see https://example.com/a@b and http://host:8080/path");
        assert_eq!(out, "see https://example.com/a@b and http://host:8080/path");
    }

    #[test]
    fn a_pem_block_goes_whole() {
        let text =
            "before -----BEGIN PRIVATE KEY-----\\nMIIEvQIBADANBg\\n-----END PRIVATE KEY----- after";
        assert_eq!(redact(text), "before [redacted] after");
        let cut = "x -----BEGIN RSA PRIVATE KEY-----\\nMIIE";
        assert_eq!(redact(cut), "x [redacted]");
    }

    #[test]
    fn known_values_go_everywhere_and_short_ones_are_ignored() {
        let redactor = Redactor::new(["canary-value-123".to_owned(), "ab".to_owned()]);
        let out = redactor.text("a canary-value-123 b canary-value-123 ab");
        assert_eq!(out, "a [redacted] b [redacted] ab");
        // The longer value is taken whole even when a shorter one is part of it.
        let both = Redactor::new(["secret1".to_owned(), "secret1-long".to_owned()]);
        assert_eq!(both.text("x secret1-long y"), "x [redacted] y");
    }

    #[test]
    fn non_ascii_text_survives() {
        let text = "señal ünï \u{1F600} password=abc123 fin";
        assert_eq!(redact(text), "señal ünï \u{1F600} password=[redacted] fin");
    }

    #[test]
    fn output_never_grows_without_bound() {
        let text = "api_key=x ".repeat(10_000);
        let out = redact(&text);
        assert!(out.len() < text.len() * 2);
        assert!(!out.contains("=x"));
    }
}
