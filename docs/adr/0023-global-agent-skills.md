# 0023. Global agent skills with local token visibility

- Status: Accepted
- Date: 2026-12-09

## Context

SAIO runs agents across multiple local projects and intentionally disables native client settings
and skill loaders (`claude --setting-sources= --disable-slash-commands`, `codex
--ignore-user-config --disable plugins ...`) so that repository content and host-level client
config cannot silently alter permissions or instructions ([docs/security.md](../security.md)).

Operators still need reusable, customizable instructions (coding standards, review checklists,
planning workflows, testing habits) that apply across projects without copy-pasting into every
agent profile — and they need immediate visibility into how many tokens those skills add to each
agent's prompt.

## Decision

- **App-wide storage in `<config_dir>/saio.db`.** Store `Skill` documents (`kind = "skill"`) and
  soft token budget preferences (`kind = "settings"`, `id = "skill_budget"`) in the same
  app-level SQLite database introduced for providers in [ADR-0017](0017-app-wide-providers.md).
  No project schema bump is needed: new fields on `AgentProfile` (`skill_ids`,
  `excluded_skill_ids`), `Thread` (`skill_overrides`), and `Run` (`skills`) all carry
  `#[serde(default)]`.
- **Hybrid activation precedence.** Each enabled skill defines `Global` (always on unless opted
  out on a profile), `ByRole { roles }` (case-insensitive role match unless opted out), or
  `Assigned` (active when listed in `AgentProfile::skill_ids`). Conversations may override
  inherited or assigned skills via `Thread::skill_overrides` (`include` / `exclude`). Disabling a
  skill globally turns it off everywhere.
- **Controlled SAIO injection and immutable run snapshots.** Both `ThreadSupervisor`
  (`build_session_preamble_with_skills`) and workflow `Runner` (`prepare_with_skills` →
  `Run.skills` → `agent::prompt`) inject resolved skills inside a sanitized, redacted,
  128-bit nonce-delimited block (`-----BEGIN AGENT SKILLS <nonce>-----` / `-----END AGENT SKILLS
  <nonce>-----`) with hard bounds (`16` skills, `16,000` chars per skill, `32,000` chars total).
  Skills are strictly model guidance and can never expand permissions, tools, sandbox, or
  approvals. `ThreadSupervisor` tracks a SHA-256 fingerprint of resolved skills on `LiveSession`
  and transparently reopens the session with bounded history when skills change.
- **Zero-dependency deterministic token estimator and visual dashboard.** `src/skills.rs`
  provides a fast, deterministic local estimator (`~N tok`) calibrated for code, Markdown, and
  accented/Unicode text, without adding external tokenizer crates or network calls. A dedicated
  global **Skills** view (`GlobalView::Skills`) surfaces a stacked token footprint bar, a
  role/agent impact simulator, configurable soft budgets, real-time editor token metering,
  optional starter templates, and portable `SKILL.md` import/export (rejecting symlinks and files
  over `128 KiB`).

## Consequences

- Operators manage reusable agent instructions once and share them across every open project,
  with clear per-skill, per-agent, and per-conversation token impact.
- Historical workflow runs stay deterministic and auditable because `Run.skills` snapshots the
  exact skill contents and estimated tokens at run start.
- Token counts shown in the Skills UI are model-agnostic estimates (`~tok`), deliberately
  distinct from billed provider token usage reported in `ThreadUsage` and `RunTotals`.
