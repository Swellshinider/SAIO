# 0019. Safe Markdown rendering for untrusted agent text

- Status: Accepted
- Date: 2026-12-08

## Context

[ADR-0015](0015-interactive-sessions.md) and the [security model](../security.md) required agent
text to render strictly as plain text so untrusted output could never inject HTML, fetch remote
images, open arbitrary URLs, or spoof paths. In daily use, however, Claude Code and Codex answer
with Markdown headings, lists, inline code, fenced code blocks, and tables; drawing all of that as
unformatted plain text makes long plans and reviews hard to read.

Using a general-purpose Markdown widget (such as a third-party viewer backed by HTML/image/link
handlers) would risk silently opening URLs, resolving local paths, or executing HTML on untrusted
agent output.

## Decision

Add a dedicated, zero-dependency safe Markdown parser and GPUI renderer in `src/ui/markdown.rs`
used exclusively for agent responses and expanded reasoning summaries in Conversations
(`ThreadItemKind::AgentMessage`, `ThreadItemKind::Reasoning`) and Runs (`Entry::Text`,
`Entry::Thinking`).

The renderer enforces SAIO's fail-closed untrusted-text rules by construction:

- **Sanitized input only.** Text is redacted and stripped of ANSI escapes, control characters, and
  invisible/bidirectional format characters before reaching `src/ui/markdown.rs`.
- **Structural and typographic subset only.** Headings (`#`–`######`), paragraphs, bold, italic
  (word-boundary guarded for `_` so `snake_case` identifiers stay intact), strikethrough, inline
  code, fenced code blocks (including unclosed streaming fences, with a clipboard Copy button),
  ordered/unordered/nested lists with task checkboxes, blockquotes, horizontal rules, and GFM
  tables.
- **No HTML.** Raw HTML tags are never parsed or interpreted and render as literal text.
- **No images or resource loads.** `![alt](url)` never reads local files or fetches remote URLs;
  it renders as inert muted text `[alt] (url)`.
- **No clickable links.** `[label](url)` never creates an interactive link or calls `open_url`; it
  renders as inert text `label (url)` so destinations cannot be hidden or spoofed.
- **Bounded parsing.** Input above 64 KiB, more than 256 top-level blocks, excessive nesting
  (depth > 4), or oversized tables (> 12 columns or > 64 rows) fall back cleanly to plain text.
- **Plain-text surfaces remain unchanged.** Operator messages, tool inputs and outputs, file diffs,
  raw logs, approval descriptions/targets, agent questions, and errors continue to render strictly
  as plain text.

## Consequences

- Agent plans, code snippets, checklists, and review tables become readable and copyable in both
  SAIO Dark and SAIO Light without introducing new production dependencies or weakening the
  untrusted-text boundary.
- This amends the "never Markdown" rendering rule in [ADR-0015](0015-interactive-sessions.md) and
  [ADR-0016](0016-gpui-desktop-ui.md) for agent messages and reasoning only.
