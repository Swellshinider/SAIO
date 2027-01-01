//! Built-in SAIO Help knowledge base, topic lookup, and live setup context for `/help` mode
//! and the `saio_help_reference` MCP tool.

use std::fmt::Write as _;
use std::path::Path;

use crate::model::{Provider, TaskStatus};
use crate::project::Registry;
use crate::run::agent::{neutralised, nonce};
use crate::run::redact::Redactor;
use crate::run::session::sanitize_line;
use crate::store::Store;

/// Maximum names listed per category in the live setup summary.
const MAX_SUMMARY_NAMES: usize = 20;
/// Maximum characters for any single sanitized label in the live setup summary.
const MAX_LABEL_CHARS: usize = 120;

/// System instructions injected at the start of a `/help` conversation session.
pub const HELP_PREAMBLE: &str = "\
You are SAIO's built-in Help assistant (running in `/help` mode).
- The project workspace is strictly read-only in `/help` mode: never attempt to edit, create, or delete project files, run shell commands, or mutate SAIO settings.
- Answer questions about how SAIO works, where screens, controls, settings, and shortcuts live, and how to configure providers, agents, workflows, automations, triggers, and security rules.
- Cite exact SAIO UI paths, menu names, tabs, and keyboard shortcuts from the SAIO Help Reference below.
- Use the live setup summary to tailor answers to the user's current SAIO configuration without exposing any secrets.
- Always respond in the user's language.
- If the user wants SAIO configured for them directly (creating agents, roles, skills, instructions, workflows, tasks, triggers, or changing settings), remind them they can switch to `/config`. To return to normal project coding, remind them they can switch to `/build` (or `/plan` for read-only project planning).";

/// Comprehensive Markdown reference for SAIO's UI, features, workflows, automations, and security.
pub const SAIO_HELP_GUIDE: &str = r#"# SAIO Help Reference

SAIO is a native desktop app (zero WebView) for solo developers to run AI conversations and multi-agent workflows locally on native CLI clients (Claude Code, Codex, Antigravity) or local servers (llama.cpp, LM Studio). Project data lives in `<project>/.saio/` (Git-ignored); app-wide state lives in `<config_dir>/saio.db` and `<config_dir>/recent.json`.

## Navigation & Where Everything Lives

- **Title bar**: SAIO logo, context breadcrumb, **Command Palette** (`Ctrl+K` / `Cmd+K`), Fleet Status badge when work needs attention, and an **Update** pill when a newer GitHub Release is available (opens **Release Notes** and download/restart actions).
- **Sidebar** (`Ctrl+B` / `Cmd+B` folds it into a 56px **Icon Rail**; drag handle resizes 200–420px):
  - **Filter** and **Search** (`Ctrl+Shift+F` / `Cmd+Shift+F`) over conversations (`All`, `Active`, `Needs attention`, `Archived`) across all open projects or the selected project.
  - **New conversation**: opens the main Threads & Chat composer (`Chat` or `Workflow` mode).
  - **Add project**: opens a Git repository (or folder) via the native OS folder picker.
  - **Inbox**: cross-project feed of approvals, agent questions, blocked steps, active/recent/archived conversations and runs, plus open tasks (under the `All` filter).
  - **Agents** (Agents Hub): global team configuration across four tabs:
    - **Agents**: global agent profiles (role, provider, model, reasoning effort — `default`, `low`, `medium`, `high`, `xhigh`, `max` depending on the model — fallbacks, instructions, permissions, limits, output schema). Profiles can be edited, duplicated, disabled, or deleted (with modal confirmation and a warning when workflows reference the agent).
    - **Roles**: global catalog of lowercase role labels shared across agents, skills, and instructions.
    - **Skills**: reusable Markdown skills with token footprint dashboard, soft token budget, and `SKILL.md` import/export.
    - **Instructions**: reusable Markdown guidance with token estimates and safe preview.
  - **Workflows**: global visual workflow canvas and catalog shared across all projects.
  - **Projects list**: expanding a project reveals its conversations. Each project row has a `⋯` (**Project options**) menu:
    - **Tasks**: Kanban board (`Open`, `In progress`, `Blocked`, `Done`) with priority filter (`Low`, `Medium`, `High`, `Critical`), search, drag-and-drop, and slide-in detail drawer (**Start conversation** or **Run**).
    - **Automations**: **Task automation**, local **Triggers**, and **Runs** queue/history.
    - **Project settings**: **Limits and tools** (budget, tool policy, custom tools, Codex features, extra env vars, Git remote/hooks/signing) and **Memory** (`.saio/memory/` entries).
    - **New conversation** and **Close project**.
  - **Recents**: collapsible list of recent conversations with live status dots.
  - **Settings** (sidebar footer): global **App Settings** with four sections:
    - **Appearance**: theme (`System`, `Light`, `Dark`), language (`en`, `pt-BR`, `es`), interface **Zoom** (50%–200%), remember window bounds.
    - **Conversations**: max queued messages (default 10), max file attachments per message (default 8), idle client timeout in minutes (default 10), Enter vs `Ctrl+Enter` send behavior, **Give agents a project memory** toggle, **Allow agents to invoke subagents** toggle, and max concurrent subagents per conversation (default 4, 1–16).
    - **Providers**: **Subscription** (Claude Code, Codex, Antigravity), **Local** (llama.cpp, LM Studio), and **API Key** tabs; **Test** checks `--version` (or `/v1/models`), **Refresh** queries subscription usage.
    - **Updates**: check GitHub Releases on startup, show **Release Notes** after update, manual check/download/restart.

## Chat & Slash Commands

**New conversation** opens in **Chat** mode (direct provider/model without an agent profile, or legacy agent-backed threads) or **Workflow** mode (launch a workflow run from a prompt or existing task).

### Conversation Modes & Slash Commands

Type `/` in the composer to open autocomplete for **Commands**, **Skills**, and **Instructions**:

- `/build`: normal project mode (`Project` mode) using the conversation's writable permissions (`Auto` on Claude Code, `Ask` on Codex/Antigravity, or `ReadOnly` on read-only profiles).
- `/plan`: read-only planning mode (`Plan` permission mode). All writes and commands are blocked fail-closed until you click **Approve & build** on the inline **Plan ready for approval** card, **Request changes**, or **Exit plan mode** (`/build`).
- `/config`: SAIO configuration assistant (`Config` mode). The project workspace is strictly read-only and the `saio_config` MCP server is attached so the assistant can inspect and configure SAIO (roles, agents, skills, instructions, workflows, tasks, triggers, settings) for you.
- `/help`: SAIO help assistant (`Help` mode). The project workspace is strictly read-only and this embedded SAIO Help Reference plus a sanitized summary of your setup is injected to answer questions about SAIO.
- `@file`: attach workspace files (bounded, redacted UTF-8; respects `denied_paths` and `allowed_paths`; max per message set in **Settings → Conversations**).
- **Skills & Instructions overrides**: `/` autocomplete adds skills as removable chips or toggles instructions (including inherited ones) for the conversation. Precedence: agent profile text > Instructions > Skills.

### Workspace, Inspector, Queue & Lifecycle

- **Execution location**:
  - **Local** (default in composer): works directly in your project checkout. Only one active `Local` turn runs at a time per project.
  - **Worktree**: isolated Git worktree at `.saio/worktrees/<thread>/<thread>` on branch `saio/<thread>/<thread>`, starting from your last commit (uncommitted changes excluded).
- **Permission modes**: `ReadOnly` (no writes or shell), `Plan` (read-only until plan approved), `Ask` (one-time inline approval per write/command/network effect), `Auto` (permits actions within profile and project policy; destructive commands still ask under guarded shell).
- **Inspector** (`Ctrl+\` / `Cmd+\`): metadata, linked task, budget meters (with **Extend limit**), active skills/instructions, **Changes** tab (diffs, **Commit**, **Discard**, plus **Merge**, **Push**, and **Open pull request** on `Worktree` threads), **Run** tab (**Overview**, **Log**, **Events**) when hosting a workflow run, and **Subagents** tab (live subagent list, metadata, worktree branches, and full transcripts) when a conversation spawns subagents.
- **Subagents**: in project chat (`ChatMode::Project`), agents can delegate subtasks to isolated child agents across any enabled provider, model, or SAIO `AgentProfile` through the local stdio `saio_subagents` MCP server (`subagent_catalog`, `subagent_spawn`, `subagent_wait`, `subagent_status`, `subagent_list`, `subagent_message`, `subagent_stop`). Subagents run either blocking (`background: false`, showing a live "Waiting for subagent…" bar) or in parallel in the background (`background: true`, with explicit `subagent_wait` or automatic reactive wakeup when finished). Read-only subagents share the parent workspace; parallel write subagents can request `workspace: "worktree"` for an isolated Git worktree. Permissions never exceed the parent conversation (read-only in `/plan`), approvals appear inline with a subagent badge, usage rolls up into the parent thread budget, and subagent cards expand inline or open in the Inspector **Subagents** tab. Toggle globally or adjust concurrency in **Settings → Conversations**.
- **Queued messages**: follow-up messages queue FIFO while a turn runs (Edit, Remove, Clear, Send next); pauses on Stop, failure, budget limit, or restart.
- **Archive, Restore & Delete**: in the conversation `⋯` menu or sidebar row (modal confirmation). Archiving commits a worktree to its branch and removes the folder; restoring rebuilds the worktree on the next message. Deleting removes the transcript permanently (optional branch deletion for worktrees).

## Providers & Native Clients

Configured globally in **Settings → Providers** (`<config_dir>/saio.db` stores only enabled flag, status, version, endpoint, and model catalog — never credentials):

- **Native clients (`NativeClient`)**:
  - **Claude Code** (`claude`): runs with `--restricted` and SAIO's settings file, passing `--effort` when a model effort is configured. Writable conversations default to `Auto`. Supports **Load my client configuration** (`load_user_config`) per agent profile. Enforces project **Denied paths** (such as `**/.env`, `~/.ssh/**`) automatically in workflow runs whenever shell is off or **Shell with best-effort rules** (`guarded_shell`) is on — you do not need to clear **Denied paths** for non-shell Claude Code workflows.
  - **Codex** (`codex`): runs `app-server` with `approvalPolicy: "untrusted"` and `approvalsReviewer: "user"`, and passes `model_reasoning_effort` when a model effort is configured. Writable conversations default to `Ask`. Requires **Delete files** alongside **Write files** on writable agent profiles; for workflow runs, clear starter **Denied paths** (and **Denied commands** if shell/tools are enabled) in **Project settings → Limits and tools**. Supports **Extra writable folders (Codex)** and **Codex features to keep on**.
  - **Antigravity** (`agy`): runs `agy acp` with an isolated `--gemini-dir` under `.saio/sessions/`. Writable conversations default to `Ask`. Clear starter **Denied paths** for workflow runs. Refuses **Load my client configuration** and refuses repositories with hooks/plugins/MCP config in `.agents`, `.agent`, `_agents`, or `_agent`. Effort-suffixed models group under their base model with a reasoning **effort** selector used in both conversations and workflows.
- **Local servers (`LocalServer`)**: **llama.cpp** (default port `8080`) and **LM Studio** (default port `1234`, v0.4.1+). Executed through Claude Code against the server's `/v1/messages` endpoint (no Anthropic sign-in needed; refuses **Load my client configuration**). **Test** queries `GET /v1/models` on loopback.
- **API providers (`Api`)**: listed under the **API Key** tab; SAIO makes no direct hosted API calls and has no subscription usage windows.
- **Subscription usage**: shown on enabled client cards in **Settings → Providers** and in the conversation composer toolbar (hover for all windows, click to refresh).

## Workflows & Step Kinds

Global workflow definitions live in **Workflows** (sidebar / rail / `Ctrl+K`) and run in any open project. Every run is hosted in a conversation with a live run card. Starter templates: **Blank workflow**, **Plan, build & review**, **Conditional routing (Agent A / Agent B)**, and **Build, open and merge a pull request**.

### All Workflow Step Kinds & Canvas Shapes

- **Agent** (`agent`) — role-colored card: runs an agent profile (single instance, multiple fixed instances, **Parallel — one per plan item**, **Orchestrator decides**, or **Conditional**), with optional `{{step.field}}` **Instructions for the agent**.
- **Condition (IF)** (`condition`) — violet diamond: routes by **Rule** (`ReviewApproved`, `ChecksPassed`, `DecisionChoice`, or `Expression`) or **An AI agent**. Right port = Yes/first branch, bottom port = **Else**. Connecting to an earlier step creates a bounded rework loop.
- **Split plan** (`dynamic_fanout`) — teal hexagon: fans out a Planner's `PlanReport.v1` items so a downstream **Agent** set to **Parallel — one per plan item** runs one isolated agent per item.
- **Loop** (`loop`) — fuchsia hexagon: iterates over a list expression (`max_iterations` 1–500). Right port (**For each item**) repeats downstream steps with the current item; bottom port (**After**) runs once at the end.
- **Source control** (`source_control`) — top-striped card: joins writers' work onto the run branch and always commits. Checkboxes: **Push**, **Open a pull request**, **Wait for CI** (poll interval & timeout), **Merge the pull request** (**Merge method**: `Merge`, `Squash`, or `Rebase`), and **Update the local base branch** (safe fast-forward sync). Supports optional AI-written commit/PR text, publishing approval toggle (**Ask for approval before** / `skip_approval`, which prompts separately before Push, Open pull request, and Merge, distinct from **Execution → Ask for approval** before starting the step) and expiry, **Force push** (in **Execution**), and merge conflict policy (**If two agents changed the same lines**).
- **Task Picker** (`task_picker`) — pink card (no input dot): polls for an Open task at a configurable **Interval (seconds)** (10–86400) and manages per-project task automation directly from the step's **Configure** tab.
- **File** (`file`) — emerald folded document: reads, writes, or lists workspace files (`Json`, `Csv`, `Tsv`, `Text`, `Markdown`, `Auto`). Respects **File output policy**: `RunOnly` (keep in run artifacts), `AutoWrite` (write unchanged files to project), or `AwaitDiffReview` (hold for operator diff approval).
- **Transform** (`transform`) — teal parallelogram: deterministic data transforms (`ParseJson`, `ParseCsv`, `FormatJson`, `FormatCsv`, `Filter`, `MapFields`, `Template`, `Aggregate`).
- **Command** (`command`) — top-striped card: runs a hardened executable + args (no shell, PATH excludes project folder, denylist checked).
- **Run tests** (`test_pipeline`) — top-striped card: runs configured test commands and records `TestReport.v1`.
- **HTTP request** (`http_request`) — top-striped card: calls a project-authorized `HttpApi` destination (no redirects, 30s timeout, 2 MiB cap).
- **GitHub** (`github`) — top-striped card: runs hardened `gh` operations (`GetIssue`, `CreateIssue`, `UpdateIssue`, `AddComment`, `CreateBranch`, `OpenPr`, `GetPrChecks`, `MergePr`).
- **Discord webhook** (`discord_webhook`) — top-striped card: posts a `{{step.field}}` message (max 2000 chars) to an authorized Discord webhook destination.
- **Human approval** (`human_approval`) — amber octagonal gate: pauses the run for explicit operator Approve/Reject (with optional expiry hours).
- **Integration** (`integration`) — compact stadium pill: merges branches from parallel upstream writers with configurable conflict resolution (`Ask`, `AgentReview`, `AgentAuto`).
- **Orchestrator decision** (`orchestrator_decision`) — indigo diamond: routes dynamic spawns using `DecisionReport.v1`.
- **Join** (`join`) — slate stadium pill: legacy barrier step preserved for saved workflows and stored runs.

### Canvas Editing, Data & Versions

- **Data picker (`Insert data`)**: inserts `{{step.field}}` references from upstream outputs. Guarded sinks (command args, file paths, branch names) list only trusted outputs (taint tracking blocks untrusted agent/external text).
- **Step tabs**: **Configure**, **Data** (Receives / Hands on), and **Execution** (Timeout, On failure, Retries, Force push, Ask for approval, Conflict policy, **When to start**: All vs First, Waits for).
- **Workflow tabs** (nothing selected): **General**, **Limits**, **Rework**, and **Versions** (projects can pin a specific version via workflow bindings).
- **Canvas controls**: **Add step** searchable catalog, auto-layout, **Copy as Mermaid**, undo/redo (`Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`, 100 steps), multi-select (`Shift+Click`, `Ctrl+Click`, `Shift+Drag`), copy/paste across workflows (`Ctrl+C` / `Ctrl+V`), `Tab`/`Shift+Tab` node navigation.

## Automations, Triggers & Security

Opened via project `⋯` → **Automations**:

- **Task automation**: periodically picks an `Open` task (either **Highest priority** — `Critical` > `High` > `Medium` > `Low`, oldest first, zero tokens — or **Chosen by an AI agent** running strictly read-only) and starts the chosen workflow. Options: interval (1–1440 min), chain on success, mark task `Done` on success, pause on failure/approval. **Boot-paused**: reopening a project starts automation paused until you click **Resume**. If the configured workflow is deleted, automation pauses with `workflow_not_found` and directs you to **Configure** to choose another workflow.
- **Local triggers**: start a workflow without a task when an event occurs (also boot-paused on reopen until **Resume triggers**):
  - **Schedule** (`schedule`): runs every 10–86400 seconds.
  - **File watch** (`file_watch`): watches a relative project directory + glob pattern (with debounce).
  - **Task event** (`task_event`): fires on task `created`, `status_changed`, or `any`.
  - **Git event** (`git_event`): fires on `head_changed`, `branch_changed`, or `any`.
  - **Flow completed** (`flow_completed`): chains after another workflow finishes (`succeeded`, `failed`, or `any`).
- **Destinations & OS-encrypted secrets**: `HttpApi` and `DiscordWebhook` destinations are per-project and never copied by `copy-from`. Secret values are encrypted by the OS (Windows DPAPI under `.saio/secrets/`, macOS Keychain, Linux keyring) and never written to JSON, logs, prompts, or diffs.
- **Permissions, Network & Escalation**:
  - **Network mode** (`Project settings → Limits and tools` and agent profiles): `Disabled`, `Allowlist`, `Restricted`, `Unrestricted`. In workflow runs, clients enforce only `Disabled` and `Unrestricted`.
  - **Allowed paths vs. Denied paths**: agent **Allowed paths** (`allowed_paths`) restricts interactive conversations and `@file` attachments; headless workflow runs require **Allowed paths** to be empty or cover the whole worktree (`**`, `**/*`, `./**`) because clients cannot confine `Read`/`Grep`/`Glob` to a folder allowlist. Project **Denied paths** (`denied_paths`) is enforced by Claude Code (`Read`/`Edit` deny rules) when shell is off or guarded, and must be cleared for Codex and Antigravity workflows. Both workflow validation and `/config` check permission enforceability before running and name the exact step, agent, and field.
  - **Escalation default** (**When a request is outside the policy** in `Auto` mode): `AutoDeny`, `AutoAllow`, or `HumanApproval` (default).
  - **Skill & Instruction activation**: `Global` (every agent unless excluded), `ByRole` (matching roles), or `Assigned` (explicitly assigned or toggled in chat).
  - **Effect gate**: enforces `.saio/` protection, `denied_paths`, `denied_commands`, Git rights (`Manual` vs `Autonomous` for commit, push, PR), and one-time approvals.
  - **Guarded shell** (**Shell with best-effort rules**): prompts on destructive commands (`rm`, `del`, `git reset --hard`, `git clean`, `git checkout --`, etc.) in conversations and denies them in workflows.
  - **Project memory**: `.saio/memory/` accessed only via the stdio `saio_memory` MCP server; view/remove entries in **Project settings → Memory** or toggle globally in **Settings → Conversations**.

## Keyboard Shortcuts & Where Is Index

### Keyboard Shortcuts

- `Ctrl+K` / `Cmd+K`: Open Command Palette
- `Ctrl+B` / `Cmd+B`: Toggle sidebar / icon rail
- `Ctrl+\` / `Cmd+\`: Toggle conversation Inspector
- `Ctrl+F` / `Cmd+F`: Find in conversation
- `Ctrl+Shift+F` / `Cmd+Shift+F`: Search sidebar conversations
- `Ctrl+Scroll` / `Cmd+Scroll`: Zoom UI (50%–200%), or zoom workflow canvas under pointer
- `Enter` / `Ctrl+Enter` / `Shift+Enter`: Send message / insert newline (configurable in **Settings → Conversations**)
- `Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`: Undo / Redo on workflow canvas
- `Ctrl+C` / `Ctrl+V`: Copy / Paste selected workflow steps
- `Shift+Click` / `Ctrl+Click` / `Shift+Drag`: Multi-select workflow steps
- `Tab` / `Shift+Tab`: Navigate workflow canvas nodes
- `Delete` / `Backspace`: Remove selected workflow steps
- `Esc`: Dismiss overlay/dialog or clear canvas selection

### Quick "Where is...?" Index

- **Theme, language, zoom**: Sidebar **Settings → Appearance**
- **Enter key behavior, queue/attachment limits, project memory, subagents toggle & concurrency**: Sidebar **Settings → Conversations**
- **Enable/test Claude Code, Codex, Antigravity, llama.cpp, LM Studio**: Sidebar **Settings → Providers**
- **Check for updates / Release Notes**: Sidebar **Settings → Updates** (or title bar **Update** pill)
- **Agents, Roles, Skills, Instructions**: Sidebar **Agents** (four tabs)
- **Workflow editor & templates**: Sidebar **Workflows**
- **Project Tasks board**: Project `⋯` menu → **Tasks**
- **Task automation, Triggers, Run history**: Project `⋯` menu → **Automations**
- **Budgets, Denied paths/commands, Network, Custom tools, Git remote/hooks/signing**: Project `⋯` menu → **Project settings → Limits and tools**
- **Project memory entries**: Project `⋯` menu → **Project settings → Memory**
- **Approvals, agent questions, open tasks across projects**: Sidebar **Inbox**
"#;

/// Returns the full SAIO Help Reference when `topic` is `None` or blank, or the matching `## `
/// sections (case-insensitive substring match, checking headings first and then section bodies).
/// Falls back to the full guide with a note if no section matches.
pub fn topic_section(topic: Option<&str>) -> String {
    let query = topic.map(str::trim).unwrap_or("");
    if query.is_empty() {
        return SAIO_HELP_GUIDE.to_owned();
    }

    let needle = query.to_ascii_lowercase();
    let sections = split_sections(SAIO_HELP_GUIDE);

    let heading_matches: Vec<&str> = sections
        .iter()
        .filter(|(heading, _)| heading.to_ascii_lowercase().contains(&needle))
        .map(|(_, body)| *body)
        .collect();
    if !heading_matches.is_empty() {
        return heading_matches.join("\n\n");
    }

    let body_matches: Vec<&str> = sections
        .iter()
        .filter(|(_, body)| body.to_ascii_lowercase().contains(&needle))
        .map(|(_, body)| *body)
        .collect();
    if !body_matches.is_empty() {
        return body_matches.join("\n\n");
    }

    format!(
        "No specific section matched \"{query}\". Showing the full SAIO Help Reference:\n\n{SAIO_HELP_GUIDE}"
    )
}

/// Splits `markdown` into `(heading_line, full_section_slice)` pairs for every `## ` section.
fn split_sections(markdown: &str) -> Vec<(&str, &str)> {
    let mut starts = Vec::new();
    let mut offset = 0usize;
    for line in markdown.split_inclusive('\n') {
        if line.starts_with("## ") {
            starts.push(offset);
        }
        offset += line.len();
    }

    let mut sections = Vec::with_capacity(starts.len());
    for (idx, &start) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).copied().unwrap_or(markdown.len());
        let slice = markdown[start..end].trim();
        let heading = slice.lines().next().unwrap_or("").trim();
        sections.push((heading, slice));
    }
    sections
}

/// Builds a sanitized, redacted, nonce-delimited context block containing `SAIO_HELP_GUIDE`
/// and a compact live summary of the user's current SAIO setup (never including secret values).
pub fn build_help_context(
    app_store: Option<&Store>,
    project_store: &Store,
    registry: &Registry,
    project_root: &Path,
    redactor: &Redactor,
) -> String {
    let code = nonce();
    let mut body = String::with_capacity(SAIO_HELP_GUIDE.len() + 2048);
    body.push_str(SAIO_HELP_GUIDE);
    body.push_str("\n\n## Current SAIO Setup Summary\n\n");
    append_live_summary(
        &mut body,
        app_store,
        project_store,
        registry,
        project_root,
        redactor,
    );

    let safe_body = neutralised(&redactor.text(&body), &code);
    format!(
        "-----BEGIN SAIO HELP REFERENCE {code}-----\n{safe_body}\n-----END SAIO HELP REFERENCE {code}-----"
    )
}

fn append_live_summary(
    out: &mut String,
    app_store: Option<&Store>,
    project_store: &Store,
    registry: &Registry,
    project_root: &Path,
    redactor: &Redactor,
) {
    let locale = registry
        .locale
        .as_deref()
        .map(|l| sanitize_line(redactor, l, 32))
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "system".to_owned());

    let _ = writeln!(
        out,
        "- **App preferences**: theme={}, locale={}, zoom={}%, project_memory={}, subagents_enabled={}, max_concurrent_subagents={}, send_with_enter={}, max_queued_messages={}, max_attachments={}, idle_timeout_minutes={}",
        registry.theme.key(),
        locale,
        registry.zoom,
        registry.project_memory,
        registry.subagents_enabled,
        registry.max_concurrent_subagents,
        registry.send_with_enter,
        registry.max_queued_messages,
        registry.max_attachments,
        registry.idle_timeout_minutes,
    );

    if let Some(app) = app_store {
        if let Ok(providers) = app.providers() {
            let enabled: Vec<String> = providers
                .iter()
                .filter(|p| p.enabled)
                .map(|p| format_provider(p, redactor))
                .collect();
            if enabled.is_empty() {
                let _ = writeln!(out, "- **Enabled providers**: none");
            } else {
                let _ = writeln!(out, "- **Enabled providers**: {}", enabled.join(", "));
            }
        }

        if let Ok(roles) = app.roles() {
            let names: Vec<String> = roles
                .iter()
                .take(MAX_SUMMARY_NAMES)
                .map(|r| sanitize_line(redactor, &r.name, MAX_LABEL_CHARS))
                .collect();
            let _ = writeln!(
                out,
                "- **Roles** ({}): {}",
                roles.len(),
                format_name_list(&names, roles.len())
            );
        }

        if let Ok(agents) = app.agents() {
            let enabled_count = agents.iter().filter(|a| a.enabled).count();
            let names: Vec<String> = agents
                .iter()
                .take(MAX_SUMMARY_NAMES)
                .map(|a| {
                    let name = sanitize_line(redactor, &a.name, MAX_LABEL_CHARS);
                    let role = sanitize_line(redactor, &a.role, 40);
                    if a.enabled {
                        format!("{name} [{role}]")
                    } else {
                        format!("{name} [{role}, disabled]")
                    }
                })
                .collect();
            let _ = writeln!(
                out,
                "- **Agents** ({} total, {} enabled): {}",
                agents.len(),
                enabled_count,
                format_name_list(&names, agents.len())
            );
        }

        if let Ok(flows) = app.flows() {
            let names: Vec<String> = flows
                .iter()
                .take(MAX_SUMMARY_NAMES)
                .map(|f| sanitize_line(redactor, &f.name, MAX_LABEL_CHARS))
                .collect();
            let _ = writeln!(
                out,
                "- **Workflows** ({}): {}",
                flows.len(),
                format_name_list(&names, flows.len())
            );
        }

        if let Ok((skills, _)) = app.skills_lenient() {
            let enabled_count = skills.iter().filter(|s| s.enabled).count();
            let names: Vec<String> = skills
                .iter()
                .take(MAX_SUMMARY_NAMES)
                .map(|s| sanitize_line(redactor, &s.name, MAX_LABEL_CHARS))
                .collect();
            let _ = writeln!(
                out,
                "- **Skills** ({} total, {} enabled): {}",
                skills.len(),
                enabled_count,
                format_name_list(&names, skills.len())
            );
        }

        if let Ok((instructions, _)) = app.instructions_lenient() {
            let enabled_count = instructions.iter().filter(|i| i.enabled).count();
            let names: Vec<String> = instructions
                .iter()
                .take(MAX_SUMMARY_NAMES)
                .map(|i| sanitize_line(redactor, &i.name, MAX_LABEL_CHARS))
                .collect();
            let _ = writeln!(
                out,
                "- **Instructions** ({} total, {} enabled): {}",
                instructions.len(),
                enabled_count,
                format_name_list(&names, instructions.len())
            );
        }
    }

    let project_name = project_store
        .project()
        .map(|p| sanitize_line(redactor, &p.name, MAX_LABEL_CHARS))
        .unwrap_or_else(|_| "unknown".to_owned());
    let project_path = sanitize_line(redactor, &project_root.display().to_string(), 240);
    let _ = writeln!(
        out,
        "- **Current project**: {project_name} ({project_path})"
    );

    if let Ok(tasks) = project_store.tasks() {
        let open = tasks
            .iter()
            .filter(|t| t.status == TaskStatus::Open)
            .count();
        let _ = writeln!(
            out,
            "- **Project tasks**: {} total ({open} open)",
            tasks.len()
        );
    }

    if let Ok(triggers) = project_store.triggers() {
        let enabled = triggers.iter().filter(|t| t.enabled).count();
        let _ = writeln!(
            out,
            "- **Project triggers**: {} total ({enabled} enabled)",
            triggers.len()
        );
    }

    if let Ok(auto) = project_store.automation_config() {
        let _ = writeln!(
            out,
            "- **Task automation**: enabled={}, picker_mode={}, interval_minutes={}",
            auto.enabled,
            auto.picker_mode.key(),
            auto.interval_minutes,
        );
    }
}

fn format_provider(provider: &Provider, redactor: &Redactor) -> String {
    let name = sanitize_line(redactor, &provider.name, 60);
    let status = provider.status.key();
    match provider.version.as_deref() {
        Some(ver) if !ver.trim().is_empty() => {
            let ver = sanitize_line(redactor, ver, 60);
            format!("{name} ({status}, {ver})")
        }
        _ => format!("{name} ({status})"),
    }
}

fn format_name_list(names: &[String], total: usize) -> String {
    if names.is_empty() {
        return "none".to_owned();
    }
    if total > names.len() {
        format!("{}, (+{} more)", names.join(", "), total - names.len())
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests;
