//! Which lines of one file's unified diff are changes, to color them.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Added,
    Removed,
    Hunk,
}

/// The byte ranges of `text` to color. What comes before the first hunk is the file header,
/// whose `---` and `+++` lines are not changes.
pub(super) fn lines(text: &str) -> Vec<(Range<usize>, Line)> {
    let (mut found, mut at, mut in_hunk) = (Vec::new(), 0, false);
    for line in text.split_inclusive('\n') {
        // A change of file type has a second header.
        if line.starts_with("diff --git ") {
            in_hunk = false;
        }
        let kind = match line.as_bytes().first() {
            _ if line.starts_with("@@") => {
                in_hunk = true;
                Some(Line::Hunk)
            }
            Some(b'+') if in_hunk => Some(Line::Added),
            Some(b'-') if in_hunk => Some(Line::Removed),
            _ => None,
        };
        if let Some(kind) = kind {
            found.push((at..at + line.trim_end().len(), kind));
        }
        at += line.len();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_of_a_hunk_are_changes() {
        let text = "--- a/é\n+++ b/é\n@@ -1 +1 @@\n context\n--- was\n+é\n\
                    diff --git a/é b/é\n--- /dev/null\n+++ b/é\n";
        let found: Vec<_> = lines(text)
            .into_iter()
            .map(|(range, kind)| (&text[range], kind))
            .collect();
        assert_eq!(
            found,
            [
                ("@@ -1 +1 @@", Line::Hunk),
                ("--- was", Line::Removed),
                ("+é", Line::Added),
            ]
        );
    }
}
