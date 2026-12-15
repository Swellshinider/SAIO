//! The command denylist of the tool policy.

/// Words that run another command without changing which one it is.
const WRAPPERS: [&str; 7] = ["env", "command", "exec", "nohup", "time", "nice", "builtin"];

/// Whether `command` runs something the tool policy denies.
///
/// The command is split at `;`, `&`, `|` and newlines. In each part, leading
/// `NAME=value` words and wrappers such as `env` are skipped, the program is
/// reduced to its file name, and quotes and extra spaces are removed. A part is
/// denied when it equals an entry, continues it after a space, or starts with an
/// entry that ends in `*` (`sudo *` matches `sudo ls` and `sudo`). Command or
/// process substitution hides what runs, so with a policy in force it is denied.
// ponytail: this is text matching, not a shell parser, and a determined author can
// still disguise a command (`su\do`, an alias, a script that calls it). Real
// isolation is the client's sandbox; this stops a workflow from asking
// for what the policy forbids in plain words.
pub(crate) fn is_denied(command: &str, denied: &[String]) -> bool {
    if denied.is_empty() {
        return false;
    }
    if ["$(", "`", "<(", ">("].iter().any(|s| command.contains(s)) {
        return true;
    }
    command
        .split([';', '&', '|', '\n', '\r'])
        .map(normalize)
        .filter(|part| !part.is_empty())
        .any(|part| {
            denied
                .iter()
                .any(|entry| matches_entry(&part, &entry_form(entry)))
        })
}

/// A policy entry the way `normalize` writes a command: the program by its plain name, and
/// everything lower case, with single spaces.
fn entry_form(entry: &str) -> String {
    let mut words = entry.split_whitespace();
    let mut out = words.next().map(file_name).unwrap_or_default();
    for word in words {
        out.push(' ');
        out.push_str(&word.to_lowercase());
    }
    out
}

pub(in crate::run) fn normalize(part: &str) -> String {
    let text: String = part.chars().filter(|c| !matches!(c, '\'' | '"')).collect();
    let mut words = text.split_whitespace().peekable();
    let mut wrapped = false;
    while let Some(word) = words.peek() {
        let assignment = word.contains('=') && !word.starts_with('-');
        let wrapper = WRAPPERS.contains(&file_name(word).as_str());
        if wrapper {
            wrapped = true;
        }
        if assignment || wrapper || (wrapped && word.starts_with('-')) {
            words.next();
        } else {
            break;
        }
    }
    let mut out = String::new();
    for (position, word) in words.enumerate() {
        if position == 0 {
            out.push_str(&file_name(word));
        } else {
            out.push(' ');
            out.push_str(&word.to_lowercase());
        }
    }
    out
}

/// The program a word names, as the policy compares it: the last path segment in lower
/// case, without trailing dots and spaces (Windows ignores them) and without `.exe`, `.cmd`,
/// `.bat` or `.com`, which it also runs without being asked for. This is done on every
/// platform, so a policy fails closed wherever it is read.
pub(in crate::run) fn file_name(word: &str) -> String {
    let lower = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .to_lowercase();
    // Sliced, not copied, at each step: an agent writes the command and its length.
    let mut name = lower.as_str();
    loop {
        let before = name.len();
        name = name.trim_end_matches(['.', ' ']);
        for extension in [".exe", ".cmd", ".bat", ".com"] {
            name = name.strip_suffix(extension).unwrap_or(name);
        }
        if name.len() == before {
            return name.to_owned();
        }
    }
}

fn matches_entry(command: &str, entry: &str) -> bool {
    match entry.strip_suffix('*') {
        Some(prefix) => command.starts_with(prefix) || command == prefix.trim_end(),
        None => {
            command == entry
                || command.strip_prefix(entry).is_some_and(|rest| {
                    // `rm -rf /` also forbids `rm -rf /*` and `rm -rf //`, not `rm -rf /tmp/x`.
                    rest.starts_with(' ') || (entry.ends_with('/') && rest.starts_with(['*', '/']))
                })
        }
    }
}
