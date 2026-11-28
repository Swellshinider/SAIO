//! Reading a run's logs back for the Runs screen. The files are the ones the backend
//! wrote to `.saio/runs/<run>/<node>-<instance>-<round>.jsonl`, already redacted.
//! Nothing here follows a link or reads more than a bounded tail, and a log is
//! plain text to the caller, never something to interpret.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::backend::real_dir;
use super::git::is_safe_name;

/// The most bytes read from the end of a log.
pub const TAIL_BYTES: u64 = 512 * 1024;
/// The most lines of a tail, and the most characters kept of one line.
pub const TAIL_LINES: usize = 1000;
pub const LINE_CHARS: usize = 2000;
/// The most directory entries looked at, so a folder full of files cannot stall a frame.
const MAX_ENTRIES: usize = 1024;

/// One log of a node: which instance and which start of the node wrote it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LogFile {
    pub round: u32,
    pub instance: u32,
}

impl LogFile {
    fn name(&self, node_id: &str) -> String {
        format!("{node_id}-{}-{}.jsonl", self.instance, self.round)
    }

    /// `<instance>-<round>` out of `<instance>-<round>.jsonl`.
    fn parse(rest: &str) -> Option<Self> {
        let (instance, round) = rest.strip_suffix(".jsonl")?.split_once('-')?;
        let number = |text: &str| {
            let plain =
                !text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit());
            plain.then(|| text.parse().ok()).flatten()
        };
        Some(Self {
            instance: number(instance)?,
            round: number(round)?,
        })
    }
}

/// What was read from the end of a log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tail {
    /// The last complete lines, oldest first. Control characters are replaced.
    pub lines: Vec<String>,
    /// The same lines as the client wrote them (decoded, not cleaned), for the chat to parse.
    pub raw: Vec<String>,
    /// Earlier lines exist that are not shown.
    pub cut: bool,
}

/// `.saio/runs/<run>` when the run and node are plain names and no part of the way is a link.
fn run_dir(root: &Path, run_id: &str, node_id: &str) -> Option<PathBuf> {
    if !is_safe_name(run_id) || !is_safe_name(node_id) {
        return None;
    }
    let saio = root.join(crate::project::DIR);
    let runs = saio.join("runs");
    let dir = runs.join(run_id);
    [&saio, &runs, &dir]
        .iter()
        .all(|path| real_dir(path))
        .then_some(dir)
}

/// The logs a node has, oldest start first. Empty for a name that is not safe, a missing
/// folder or a link.
pub fn files(root: &Path, run_id: &str, node_id: &str) -> Vec<LogFile> {
    let Some(dir) = run_dir(root, run_id, node_id) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let prefix = format!("{node_id}-");
    let mut found: Vec<LogFile> = entries
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(|entry| {
            let name = entry.file_name();
            let rest = name.to_str()?.strip_prefix(&prefix)?.to_owned();
            let is_file = entry.file_type().is_ok_and(|t| t.is_file());
            is_file.then(|| LogFile::parse(&rest)).flatten()
        })
        .collect();
    found.sort();
    found
}

/// The end of one log. `None` when it cannot be read: missing, a link, or not a file.
/// A last line that has no line break yet is still being written and is left out.
pub fn tail(root: &Path, run_id: &str, node_id: &str, file: &LogFile) -> Option<Tail> {
    let path = run_dir(root, run_id, node_id)?.join(file.name(node_id));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let mut handle = File::open(&path).ok()?;
    let len = handle.metadata().ok()?.len();
    let start = len.saturating_sub(TAIL_BYTES);
    handle.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::new();
    handle.take(TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    Some(lines_of(&bytes, start > 0))
}

/// The complete lines of `bytes`. `from_middle` says the first line may have lost its start.
fn lines_of(bytes: &[u8], from_middle: bool) -> Tail {
    let mut chunk = bytes;
    let mut cut = from_middle;
    if from_middle {
        // The read began inside a line: drop what is left of it.
        chunk = match chunk.iter().position(|b| *b == b'\n') {
            Some(i) => &chunk[i + 1..],
            None => &[],
        };
    }
    // Whatever follows the last line break is a line still being written.
    chunk = match chunk.iter().rposition(|b| *b == b'\n') {
        Some(i) => &chunk[..i],
        None => &[],
    };
    let mut raw: Vec<String> = chunk
        .split(|b| *b == b'\n')
        .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect();
    if raw.len() > TAIL_LINES {
        raw.drain(..raw.len() - TAIL_LINES);
        cut = true;
    }
    let lines = raw.iter().map(|line| plain(line)).collect();
    Tail { lines, raw, cut }
}

/// A line as text a label can show. Terminal escape sequences are dropped, control characters
/// and line or paragraph separators become spaces, invisible format characters (zero-width and
/// bidirectional controls, the byte order mark) are dropped so they cannot hide or reorder
/// text, and the line is cut.
pub fn plain(line: &str) -> String {
    let mut text = String::new();
    let mut count = 0;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if count >= LINE_CHARS {
            break;
        }
        count += 1;
        match c {
            // CSI (`ESC [` or the single character U+009B): up to a final byte `@` to `~`.
            '\u{1b}' | '\u{9b}' => {
                let csi = c == '\u{9b}' || chars.next_if_eq(&'[').is_some();
                if csi {
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                } else if chars.next_if_eq(&']').is_some() {
                    // OSC: up to BEL, or `ESC \`.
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
            '\u{2028}' | '\u{2029}' => text.push(' '),
            c if c.is_control() => text.push(' '),
            c if is_format(c) => {}
            c => text.push(c),
        }
    }
    text.trim_end().to_owned()
}

/// Unicode format characters (general category Cf): they draw nothing and can reorder or hide text.
fn is_format(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{600}'..='\u{605}' | '\u{61c}' | '\u{6dd}' | '\u{70f}' | '\u{8e2}'
        | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206f}' | '\u{feff}'
        | '\u{fff9}'..='\u{fffb}' | '\u{110bd}' | '\u{110cd}' | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::Scratch;

    fn log_dir(root: &Path, run: &str) -> PathBuf {
        let dir = root.join(".saio").join("runs").join(run);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_logs_of_a_node_are_found_by_their_exact_name() {
        let root = Scratch::new("logs-files");
        let dir = log_dir(&root.0, "r1");
        for name in [
            "a-0-0.jsonl",
            "a-1-0.jsonl",
            "a-0-2.jsonl",
            "a-0-0.claude.json",
            "a-x-0.jsonl",
            "a-0-0-0.jsonl",
            "b-0-0.jsonl",
        ] {
            fs::write(dir.join(name), "{}\n").unwrap();
        }
        fs::create_dir(dir.join("a-3-3.jsonl")).unwrap();
        let found = files(&root.0, "r1", "a");
        let pairs: Vec<(u32, u32)> = found.iter().map(|f| (f.round, f.instance)).collect();
        assert_eq!(pairs, [(0, 0), (0, 1), (2, 0)]);
        // The node `a-0` owns `a-0-0-0.jsonl`, and not the files of `a`.
        let other = files(&root.0, "r1", "a-0");
        assert_eq!(other.len(), 1);
        assert!(files(&root.0, "missing", "a").is_empty());
    }

    #[test]
    fn names_that_are_not_plain_read_nothing() {
        let root = Scratch::new("logs-names");
        let dir = log_dir(&root.0, "r1");
        fs::write(dir.join("a-0-0.jsonl"), "x\n").unwrap();
        let file = LogFile {
            round: 0,
            instance: 0,
        };
        assert!(tail(&root.0, "r1", "a", &file).is_some());
        for (run, node) in [
            ("..", "a"),
            ("r1", ".."),
            ("r1/../r1", "a"),
            ("R1", "a"),
            ("", "a"),
        ] {
            assert!(tail(&root.0, run, node, &file).is_none(), "{run} {node}");
            assert!(files(&root.0, run, node).is_empty());
        }
    }

    #[test]
    fn a_tail_is_bounded_and_keeps_the_last_complete_lines() {
        let root = Scratch::new("logs-bounded");
        let dir = log_dir(&root.0, "r1");
        let mut text = String::new();
        for i in 0..5000 {
            text.push_str(&format!("{{\"n\":{i},\"pad\":\"{}\"}}\n", "x".repeat(40)));
        }
        fs::write(dir.join("a-0-0.jsonl"), &text).unwrap();
        let file = LogFile {
            round: 0,
            instance: 0,
        };
        let tail = tail(&root.0, "r1", "a", &file).unwrap();
        assert!(tail.cut);
        assert_eq!(tail.lines.len(), TAIL_LINES);
        assert!(tail.lines.last().unwrap().starts_with("{\"n\":4999,"));
        // The first line kept is whole, never the end of one the read began inside.
        assert!(
            tail.lines
                .iter()
                .all(|l| l.starts_with("{\"n\":") && l.ends_with("}"))
        );
    }

    #[test]
    fn a_partly_written_last_line_is_left_out() {
        let tail = lines_of(b"{\"a\":1}\n{\"b\":2}\n{\"c\":", false);
        assert_eq!(tail.lines, ["{\"a\":1}", "{\"b\":2}"]);
        assert!(!tail.cut);
        assert!(lines_of(b"{\"only\":", false).lines.is_empty());
        assert!(lines_of(b"", false).lines.is_empty());
        assert_eq!(lines_of(b"one\r\n\n  \ntwo\n", false).lines, ["one", "two"]);
    }

    #[test]
    fn invalid_utf8_and_control_characters_become_plain_text() {
        let tail = lines_of(b"ok \xff\xfe bad\n\x1b[31mred\x07\x00\n", false);
        assert_eq!(tail.lines.len(), 2);
        assert!(tail.lines[0].contains('\u{FFFD}'));
        assert_eq!(tail.lines[1], "red");
        let long = format!("{}\n", "y".repeat(LINE_CHARS * 3));
        assert_eq!(
            lines_of(long.as_bytes(), false).lines[0].chars().count(),
            LINE_CHARS
        );
    }

    /// Whatever a client prints, a label only ever gets visible text in reading order.
    #[test]
    fn escape_sequences_and_invisible_characters_never_reach_the_screen() {
        // Terminal sequences: colors, cursor moves, a title set with an OSC, and a lone ESC.
        assert_eq!(plain("\u{1b}[1;31mred\u{1b}[0m ok"), "red ok");
        assert_eq!(plain("a\u{1b}[2Jb\u{1b}[10;20Hc"), "abc");
        assert_eq!(plain("x\u{1b}]0;evil title\u{7}y"), "xy");
        assert_eq!(
            plain("x\u{1b}]8;;http://a\u{1b}\\link\u{1b}]8;;\u{1b}\\"),
            "xlink"
        );
        assert_eq!(plain("a\u{9b}31mb"), "ab");
        assert_eq!(plain("a\u{1b}"), "a");
        assert_eq!(plain("a\u{1b}[31"), "a");
        // Separators become spaces, so one line stays one line.
        assert_eq!(plain("a\u{2028}b\u{2029}c"), "a b c");
        // Bidirectional controls, zero-width characters, soft hyphen and the byte order mark
        // are dropped: they draw nothing and can reorder or hide what is around them.
        for hidden in [
            '\u{202a}',
            '\u{202b}',
            '\u{202c}',
            '\u{202d}',
            '\u{202e}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{200e}',
            '\u{200f}',
            '\u{200b}',
            '\u{200c}',
            '\u{200d}',
            '\u{2060}',
            '\u{feff}',
            '\u{ad}',
            '\u{61c}',
            '\u{180e}',
            '\u{e0041}',
        ] {
            assert_eq!(plain(&format!("a{hidden}b")), "ab", "{hidden:?}");
        }
        // Ordinary text, including other scripts and emoji joiners' neighbours, is kept.
        assert_eq!(
            plain("caf\u{e9} \u{65e5}\u{672c} \u{1f600}"),
            "caf\u{e9} \u{65e5}\u{672c} \u{1f600}"
        );
    }

    #[test]
    fn an_empty_or_short_log_is_not_cut() {
        let root = Scratch::new("logs-short");
        let dir = log_dir(&root.0, "r1");
        fs::write(dir.join("a-0-0.jsonl"), "").unwrap();
        fs::write(dir.join("a-1-0.jsonl"), "one\ntwo\n").unwrap();
        let first = LogFile {
            round: 0,
            instance: 0,
        };
        let second = LogFile {
            round: 0,
            instance: 1,
        };
        assert_eq!(tail(&root.0, "r1", "a", &first), Some(Tail::default()));
        let short = tail(&root.0, "r1", "a", &second).unwrap();
        assert_eq!((short.lines.len(), short.cut), (2, false));
    }

    fn link(target: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, at);
        #[cfg(windows)]
        let made = if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, at)
        } else {
            std::os::windows::fs::symlink_file(target, at)
        };
        made.is_ok()
    }

    /// A junction is the link a Windows account can make without administrator rights.
    #[cfg(windows)]
    #[test]
    fn a_junction_is_never_followed() {
        let junction = |target: &Path, at: &Path| {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(at)
                .arg(target)
                .output()
                .is_ok_and(|out| out.status.success())
        };
        let (root, outside) = (Scratch::new("logs-junction"), Scratch::new("logs-jout"));
        fs::write(outside.0.join("b-0-0.jsonl"), "secret\n").unwrap();
        let file = LogFile {
            round: 0,
            instance: 0,
        };
        let runs = root.0.join(".saio").join("runs");
        fs::create_dir_all(&runs).unwrap();
        // A run folder that is a junction hides every log in it.
        if !junction(&outside.0, &runs.join("r2")) {
            return; // this account may not create junctions here
        }
        assert!(files(&root.0, "r2", "b").is_empty());
        assert!(tail(&root.0, "r2", "b", &file).is_none());
        // So does a junction in place of the runs folder.
        fs::remove_dir(runs.join("r2")).unwrap();
        fs::remove_dir(&runs).unwrap();
        if junction(&outside.0, &runs) {
            assert!(files(&root.0, "r2", "b").is_empty());
            assert!(tail(&root.0, "r2", "b", &file).is_none());
        }
        let _ = fs::remove_dir(&runs);
    }

    #[test]
    fn a_link_is_never_followed() {
        let (root, outside) = (Scratch::new("logs-link"), Scratch::new("logs-outside"));
        fs::write(outside.0.join("secret.txt"), "not for the screen\n").unwrap();
        let dir = log_dir(&root.0, "r1");
        let file = LogFile {
            round: 0,
            instance: 0,
        };
        if !link(&outside.0.join("secret.txt"), &dir.join("a-0-0.jsonl")) {
            return; // this account may not create links here; the Linux run covers it
        }
        assert!(tail(&root.0, "r1", "a", &file).is_none());
        assert!(files(&root.0, "r1", "a").is_empty());

        // A run folder that is a link hides every log in it.
        let real = Scratch::new("logs-real");
        fs::write(real.0.join("b-0-0.jsonl"), "x\n").unwrap();
        let runs = root.0.join(".saio").join("runs");
        if link(&real.0, &runs.join("r2")) {
            assert!(files(&root.0, "r2", "b").is_empty());
            assert!(tail(&root.0, "r2", "b", &file).is_none());
        }
        // So does the runs folder.
        fs::remove_dir_all(&runs).unwrap();
        if link(&outside.0, &runs) {
            assert!(files(&root.0, "r1", "a").is_empty());
        }
    }
}
