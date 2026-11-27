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
    pub fn new(values: impl IntoIterator<Item = String>) -> Self {
        let mut known: Vec<String> = Vec::new();
        for value in values.into_iter().filter(|v| v.len() >= MIN_KNOWN) {
            // A value that was encoded to be sent is as secret as the value.
            known.extend([
                base64(value.as_bytes(), false, true),
                base64(value.as_bytes(), false, false),
                base64(value.as_bytes(), true, true),
                base64(value.as_bytes(), true, false),
            ]);
            known.push(value);
        }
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
        let out = flags(&out);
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
    const WORDS: [&str; 11] = [
        "cookie",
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

/// The user and password of `scheme://user:password@host`. The user part ends at the
/// last `@` before the host, because a password may hold an `@` itself.
fn url_users(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut edits = Edits::new(text);
    let mut from = 0;
    while let Some(found) = text[from..].find("://") {
        let start = from + found + 3;
        let span = bytes[start..]
            .iter()
            .position(|b| matches!(b, b'/' | b'?' | b'#' | b' ' | b'"' | b'\'' | b'\\'))
            .unwrap_or(bytes.len() - start);
        if let Some(last) = bytes[start..start + span].iter().rposition(|b| *b == b'@') {
            edits.replace(start, start + last);
        }
        from = start;
    }
    edits.done()
}

/// Where a value that opened with quotes ends: at the closing quote, or at the end of the
/// text when there is none. `escaped` says the quotes were written `\"`, as inside a JSON
/// string, so that is how they close.
fn quoted_end(bytes: &[u8], from: usize, quote: u8, escaped: bool) -> usize {
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b if b == quote => return i,
            b'\\' if escaped && bytes.get(i + 1) == Some(&quote) => return i,
            b'\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    bytes.len()
}

/// Where a value of one word ends: at a space or a character that closes a value.
fn word_end(bytes: &[u8], from: usize) -> usize {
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
}

/// The value after a key that names a secret.
fn key_values(text: &str) -> String {
    let bytes = text.as_bytes();
    let json = text.trim_start().starts_with(['{', '[']);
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
        let key = text[start..i].to_ascii_lowercase();
        if !secret_key(&key) {
            continue;
        }
        let skip = |mut j: usize, set: &[u8]| {
            while j < bytes.len() && set.contains(&bytes[j]) {
                j += 1;
            }
            j
        };
        // The key's closing quote (possibly escaped), then `:` or `=`.
        let sep = skip(i, b"\"'\\ \t");
        if !matches!(bytes.get(sep), Some(b':' | b'=')) {
            continue;
        }
        // Then the value, which may open with quotes (escaped ones inside JSON text).
        let opening = skip(sep + 1, b" \t");
        let value = skip(opening, b"\"'\\");
        let quote = bytes[opening..value]
            .iter()
            .rev()
            .find(|b| matches!(b, b'"' | b'\''))
            .copied();
        let escaped = quote.is_some() && value - opening >= 2 && bytes[value - 2] == b'\\';
        let end = if key.contains("cookie") || key.contains("authorization") {
            // A header's value is the rest of the line, spaces, commas and all: in JSON text up
            // to the quote that closes the string it is in.
            if json {
                quoted_end(bytes, value, b'"', escaped)
            } else {
                bytes.len()
            }
        } else if let Some(quote) = quote {
            quoted_end(bytes, value, quote, escaped)
        } else {
            let mut end = word_end(bytes, value);
            // `Authorization: Bearer <credential>`: the scheme is not the secret.
            let scheme = ["bearer", "basic", "token", "digest"]
                .iter()
                .any(|s| text[value..end].eq_ignore_ascii_case(s));
            if scheme && bytes.get(end) == Some(&b' ') {
                end = word_end(bytes, end + 1);
            }
            end
        };
        if !text[value..].starts_with("[redacted") {
            edits.replace(value, end);
        }
        i = i.max(end);
    }
    edits.done()
}

/// Programs that take a password after `-p`.
const DATABASE_CLIENTS: [&str; 5] = [
    "mysql",
    "mysqldump",
    "mysqladmin",
    "mariadb",
    "mariadb-dump",
];

/// A secret given as a flag: `--token abc`, `--password 'two words'`, and `-p abc` or
/// `-pabc` after a database client. A flag with `=` is the key rule's.
fn flags(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut words: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        words.push((start, i));
    }
    let mut edits = Edits::new(text);
    let mut database = false;
    let mut w = 0;
    while w < words.len() {
        let (start, end) = words[w];
        let word = &text[start..end];
        let program = word
            .rsplit(['"', '\'', '\\', ':', '/', '='])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let program = program.strip_suffix(".exe").unwrap_or(&program).to_owned();
        if DATABASE_CLIENTS.contains(&program.as_str()) {
            database = true;
        } else if matches!(word, "|" | ";" | "&&" | "||" | "&") {
            database = false;
        }
        let flag = word.trim_start_matches('-');
        let dashes = word.len() - flag.len();
        let secret_flag = dashes >= 1 && !flag.contains('=') && secret_key(flag);
        let password = database && word == "-p";
        if (secret_flag || password) && w + 1 < words.len() {
            let (next, next_end) = words[w + 1];
            if !text[next..next_end].starts_with('-') {
                // A quoted value runs to its closing quote, over spaces.
                let opens = matches!(bytes[next], b'"' | b'\'');
                let from = if opens { next + 1 } else { next };
                let value_end = if opens {
                    quoted_end(bytes, from, bytes[next], false)
                } else {
                    word_end(bytes, from)
                };
                if !text[from..].starts_with("[redacted") {
                    edits.replace(from, value_end);
                }
                while w + 1 < words.len() && words[w + 1].0 < value_end {
                    w += 1;
                }
            }
        } else if database && dashes == 1 && word.len() > 2 && word.starts_with("-p") {
            edits.replace(start + 2, end);
        }
        w += 1;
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

/// `bytes` in base64, with the standard or the URL-safe alphabet, with or without padding.
fn base64(bytes: &[u8], url: bool, pad: bool) -> String {
    let table: &[u8; 64] = if url {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"
    } else {
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
    };
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for k in 0..=chunk.len() {
            out.push(table[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
        if pad {
            out.extend(std::iter::repeat_n('=', 2 - (chunk.len() - 1)));
        }
    }
    out
}

/// The most of one PEM block that is taken out when its end is not in sight.
const MAX_BLOCK_LINES: usize = 1000;
const MAX_BLOCK_BYTES: usize = 128 * 1024;

/// Redacts a stream of lines, one after the other. It carries one thing from line to line:
/// a PEM block that began and did not end on its line (as in plain text, where a key
/// has a line for each of its rows) is taken out whole, up to its end or a limit.
#[derive(Default)]
pub struct Scrub {
    in_block: bool,
    lines: usize,
    bytes: usize,
}

impl Scrub {
    pub fn line(&mut self, redactor: &Redactor, text: &str) -> String {
        const BEGIN: &str = "-----BEGIN ";
        const END: &str = "-----END ";
        if self.in_block {
            self.lines += 1;
            self.bytes += text.len();
            let closes = text.find(END).map(|at| {
                let after = at + END.len();
                text[after..]
                    .find("-----")
                    .map_or(text.len(), |close| after + close + 5)
            });
            if let Some(end) = closes {
                self.in_block = false;
                return format!("{REDACTED}{}", redactor.text(&text[end..]));
            }
            if self.lines > MAX_BLOCK_LINES || self.bytes > MAX_BLOCK_BYTES {
                self.in_block = false;
            }
            return REDACTED.to_owned();
        }
        let out = redactor.text(text);
        // A block that began on this line and has no end on it.
        if let Some(at) = text.rfind(BEGIN)
            && !text[at..].contains(END)
        {
            *self = Self {
                in_block: true,
                ..Self::default()
            };
        }
        out
    }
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

    #[test]
    fn a_quoted_value_goes_to_its_closing_quote() {
        for (text, kept) in [
            (
                r#"{"password":"two words here","x":1}"#,
                r#"{"password":"[redacted]","x":1}"#,
            ),
            (
                "password = 'two words here' next",
                "password = '[redacted]' next",
            ),
            (
                r#"x {\"password\":\"two words, here\"} y"#,
                r#"x {\"password\":\"[redacted]\"} y"#,
            ),
            // An escaped quote inside the value does not end it.
            (
                r#"{"secret":"a \"quoted\" word and more","y":2}"#,
                r#"{"secret":"[redacted]","y":2}"#,
            ),
        ] {
            assert_eq!(redact(text), kept);
        }
        // Without a closing quote the rest of the text goes.
        assert_eq!(
            redact(r#"token: "never closed and more"#),
            r#"token: "[redacted]"#
        );
    }

    #[test]
    fn flags_that_carry_a_secret_lose_their_value() {
        for (text, kept) in [
            (
                "cli --token abc123def456ghi run",
                "cli --token [redacted] run",
            ),
            (
                "cli --api-key 'two words' run",
                "cli --api-key '[redacted]' run",
            ),
            ("cli -password hunter2hunter2", "cli -password [redacted]"),
            ("mysql -p hunter2hunter2 db", "mysql -p [redacted] db"),
            (
                "mysql -u root -phunter2hunter2 db",
                "mysql -u root -p[redacted] db",
            ),
            (
                r#"{"command":"mysqldump -p hunter2hunter2 db"}"#,
                r#"{"command":"mysqldump -p [redacted] db"}"#,
            ),
            (
                r"C:\bin\MySQL.exe -p hunter2hunter2",
                r"C:\bin\MySQL.exe -p [redacted]",
            ),
        ] {
            assert_eq!(redact(text), kept);
        }
        // `-p` is not a password for everything else, and a flag followed by a flag has no value.
        for text in [
            "mkdir -p out/dir",
            "cp -p a b",
            "cli --token --verbose",
            "mysql | sort -p x",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn a_url_user_ends_at_the_last_at_sign_before_the_host() {
        assert_eq!(
            redact("postgres://user:p@ss@host:5432/db"),
            "postgres://[redacted]@host:5432/db"
        );
        assert_eq!(
            redact("redis://:p@ss:w@rd@cache/0 ok"),
            "redis://[redacted]@cache/0 ok"
        );
        assert_eq!(redact("https://host/p@th"), "https://host/p@th");
    }

    #[test]
    fn cookie_headers_go_to_the_end_of_the_line() {
        assert_eq!(
            redact("Cookie: sid=abc123; theme=dark; other=1"),
            "Cookie: [redacted]"
        );
        assert_eq!(
            redact("Set-Cookie: sid=abc123; Path=/; HttpOnly"),
            "Set-Cookie: [redacted]"
        );
        assert_eq!(
            redact(r#"{"headers":"Cookie: a=b; c=d","n":1}"#),
            r#"{"headers":"Cookie: [redacted]","n":1}"#
        );
        assert_eq!(
            redact("Authorization: Digest username=\"bob\", nonce=\"xyz\""),
            "Authorization: [redacted]"
        );
    }

    #[test]
    fn a_pem_block_that_runs_over_lines_is_taken_out_whole() {
        let redactor = Redactor::new([]);
        let mut scrub = Scrub::default();
        let lines = [
            "before",
            "key: -----BEGIN RSA PRIVATE KEY-----",
            "MIIEpAIBAAKCAQEA",
            "more+base64/rows==",
            "-----END RSA PRIVATE KEY----- and after",
            "plain again",
        ];
        let out: Vec<String> = lines.iter().map(|l| scrub.line(&redactor, l)).collect();
        assert_eq!(out[0], "before");
        assert!(out[1].starts_with("key: "));
        assert!(!out[1].contains("BEGIN"));
        assert_eq!(out[2], "[redacted]");
        assert_eq!(out[3], "[redacted]");
        assert_eq!(out[4], "[redacted] and after");
        assert_eq!(out[5], "plain again");
        // A block that never ends is cut off at the limit, and the text after it is plain.
        let mut scrub = Scrub::default();
        scrub.line(&redactor, "-----BEGIN PRIVATE KEY-----");
        for _ in 0..MAX_BLOCK_LINES {
            assert_eq!(scrub.line(&redactor, "row"), "[redacted]");
        }
        assert_eq!(scrub.line(&redactor, "row"), "[redacted]");
        assert_eq!(scrub.line(&redactor, "after the limit"), "after the limit");
    }

    #[test]
    fn a_known_value_is_taken_out_in_its_base64_forms_too() {
        let secret = "s3cr3t-value/with+chars";
        let redactor = Redactor::new([secret.to_owned()]);
        for encoded in [
            base64(secret.as_bytes(), false, true),
            base64(secret.as_bytes(), false, false),
            base64(secret.as_bytes(), true, true),
            base64(secret.as_bytes(), true, false),
        ] {
            let out = redactor.text(&format!("Authorization header was {encoded} ok"));
            assert!(!out.contains(&encoded), "{out}");
        }
        assert_eq!(base64(b"Man", false, true), "TWFu");
        assert_eq!(base64(b"Ma", false, true), "TWE=");
        assert_eq!(base64(b"M", false, true), "TQ==");
        assert_eq!(base64(b"M", false, false), "TQ");
        assert_eq!(base64(&[0xfb, 0xff], false, true), "+/8=");
        assert_eq!(base64(&[0xfb, 0xff], true, true), "-_8=");
    }
}
