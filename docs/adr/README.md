# Architecture decision records

An ADR records a decision with long-term impact: the context, the choice and its
consequences. Add one when a decision is hard to reverse or shapes several modules.
Do not edit an accepted ADR to change the decision; write a new one that supersedes it.

## Index

| ADR | Title | Status |
| --- | --- | --- |
| [0001](0001-technology-stack.md) | Technology stack | Superseded by [0008](0008-native-rust-desktop-app.md) |
| [0002](0002-monorepo-layout.md) | Monorepo layout | Superseded by [0008](0008-native-rust-desktop-app.md) |
| [0003](0003-mock-first-implementation-order.md) | Mock-first implementation order | Superseded by [0007](0007-local-solo-projects.md) |
| [0004](0004-postgres-authority-and-job-dispatch.md) | PostgreSQL authority and job dispatch | Superseded by [0007](0007-local-solo-projects.md) |
| [0005](0005-identity-tenancy-roles.md) | Identity, tenancy and roles | Superseded by [0007](0007-local-solo-projects.md) |
| [0006](0006-contract-source-of-truth.md) | Contract source of truth | Superseded by [0008](0008-native-rust-desktop-app.md) |
| [0007](0007-local-solo-projects.md) | Local solo projects | Accepted, process model superseded by [0014](0014-multi-project-harness.md) and per-project providers superseded by [0017](0017-app-wide-providers.md) |
| [0008](0008-native-rust-desktop-app.md) | Native Rust desktop app | Accepted, process model superseded by [0014](0014-multi-project-harness.md) and UI toolkit superseded by [0016](0016-gpui-desktop-ui.md) |
| [0009](0009-workflow-runner.md) | Workflow runner | Accepted |
| [0010](0010-custom-tools.md) | Custom tools are exact shell commands the client enforces | Accepted |
| [0011](0011-agent-questions.md) | Agents ask the operator by ending the step and resuming the client session | Superseded by [0012](0012-durable-agent-questions.md) |
| [0012](0012-durable-agent-questions.md) | Agent questions survive client sessions | Accepted for fresh continuations |
| [0013](0013-native-session-recovery.md) | Resume interrupted native agent sessions | Accepted, pending client verification |
| [0014](0014-multi-project-harness.md) | Multi-project agent harness | Accepted, multi-project shell implemented; folder picker superseded by [0016](0016-gpui-desktop-ui.md) and navigation amended by [0018](0018-chat-first-guided-workflows.md) |
| [0015](0015-interactive-sessions.md) | Native interactive sessions and live permissions | Accepted, amended by [0018](0018-chat-first-guided-workflows.md) and [0019](0019-safe-markdown-rendering.md) |
| [0016](0016-gpui-desktop-ui.md) | GPUI and GPUI Component desktop UI | Accepted, amended by [0019](0019-safe-markdown-rendering.md) |
| [0017](0017-app-wide-providers.md) | App-wide providers | Accepted |
| [0018](0018-chat-first-guided-workflows.md) | Chat-first shell and guided conversations | Accepted, sidebar layout amended by [0020](0020-sidebar-recents-and-local-search.md) |
| [0019](0019-safe-markdown-rendering.md) | Safe Markdown rendering for untrusted agent text | Accepted |
| [0020](0020-sidebar-recents-and-local-search.md) | Codex/Claude-style sidebar, local search, history and archive restoration | Accepted |
| [0021](0021-packaging-distribution-and-auto-update.md) | Cross-platform packaging, GitHub Releases, and verified auto-update | Accepted, release channels amended by [0022](0022-versioning-branching-and-release-channels.md) |
| [0022](0022-versioning-branching-and-release-channels.md) | Versioning, branching and release channels | Accepted |
| [0023](0023-global-agent-skills.md) | Global agent skills with local token visibility | Accepted |

## Template

```markdown
# NNNN. Title

- Status: Proposed | Accepted | Superseded by NNNN
- Date: YYYY-MM-DD

## Context
What forces and constraints led to this decision.

## Decision
What we chose.

## Consequences
What gets easier, what gets harder, what we now owe.
```

Number ADRs sequentially and add each one to the index above.
