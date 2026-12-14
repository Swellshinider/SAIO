# Conversations

The main view is a multi-turn conversation with a native agent. A project can have several
threads (shown as conversations), with or without tasks. The operator follows streaming
messages, tool activity, changes and usage in the thread, and approves individual effects there.

There are two ways to run a workflow: the workflow engine runs orchestrated [runs](runner.md),
and [guided conversations](#guided-conversations) walk one conversation through a linear
workflow of agent and approval stages, which the same chat agent runs one turn at a time. Runs
started from a thread are also available in Runs, with the same approvals and questions in both
views, and the next chat turn sees a bounded, redacted summary of their results.

The [interactive sessions](../security/sessions.md#interactive-sessions) rules cover client
verification and live permissions.

With [project memory](../architecture.md#project-memory) on, the agent has tools to list, read,
write, update and delete the project's memory entries, and the first message of a session
carries a note that says so. It saves an entry when the operator asks it to remember something
or when the information is durable and important. Turning the setting on or off reopens the
session on the next message.

## New conversation

**New conversation** is the main workspace view, which the code calls Threads & Chat: a
composer centered horizontally and vertically in the available area, with three modes,
**Chat**, **Workflow** and **Guided**. The view contains the project heading and composer;
the [Inbox](desktop-app.md#inbox) gathers project activity and open tasks.

The project path above the composer uses `~` for the operator's home directory.

A sent message is saved and shown before the client starts, which can take several seconds. If
the client does not start, the conversation shows the error and the next message tries again.
Stop pressed while the client starts ends the turn without sending it.

- **Chat** mode: choose a model, agent profile and workspace `Worktree` / `Local`, in that
  toolbar order. Hover over each option in the workspace menu for a tooltip explaining its effects.
  The draft is optionally pre-filled and linked from an existing task with editable title,
  description and acceptance criteria.
- **Workflow** mode: type a prompt to create a new task and start a workflow, or pick an
  existing task and workflow, opening a linked thread with an embedded live run card.
- **Guided** mode: pick a guided workflow with a one-line stage preview and an optional first
  message, opening a conversation that follows it.

The profile determines permissions. One without file-write, file-delete, Git commit or Git push
permission uses `Read-only`. One with any of them uses `Ask` on Codex and Antigravity and `Auto` on Claude Code,
within the profile and project policy.

## Thread view

Opening a thread shows:

- an editable title,
- an actions menu (**…**) with **Find in conversation**, **Copy transcript**, **Archive
  conversation** and **Delete conversation**,
- **Find in conversation** (`Ctrl+F` / `Cmd+F`, with match counts, `Prev`/`Next` navigation and
  highlighted matching cards),
- **Copy transcript** (sanitized, redacted Markdown copied to the clipboard),
- centered 780px sanitized stream (operator messages, streaming agent messages and collapsible
  reasoning formatted with SAIO's safe Markdown subset — headings, lists, tables, inline code
  and fenced code blocks with Copy, and no HTML, images or clickable links, see [safe
  Markdown](../security.md#safe-markdown) — plus plain-text tool calls, file diffs, one-time
  inline approvals with policy denial reasons, live embedded workflow run cards synced with Runs
  for status, approvals, agent questions, cancel and resume, errors, turn usage and budget-limit
  extension).

A run card of a succeeded run shows the result below its steps: each agent step's summary, or a
review's verdict and findings, as plain text. The card marks truncated results. A turn stopped
before the client reported any usage reads "usage not reported": what it spent is unknown and not
counted against the budget.

Consecutive reasoning and tool calls within a turn share one expandable activity line between
messages. It shows **Thinking…** while active, then counts of reads, searches, edits, commands
and other tools. Counts represent tool calls, including failed calls, rather than distinct files
or commands within a shell invocation. Expanding the line reveals the original ordered items
and their details. Failures appear in the summary and open the group unless the operator has
explicitly folded it. A completed or interrupted turn ends its activity indicator.
Expanded tool outputs grow to at most 320px high and scroll vertically to show longer output.

Find in conversation opens the group and detail containing the selected match and scrolls to
that item. Searching does not change the operator's saved folds.

Opening a thread with an active turn shows its latest output. New output is followed while the
stream is scrolled to the end; scrolling up keeps the reading position.

A collapsible right-hand Inspector shows conversation metadata, guided workflow stage progress
when active, any linked task with a jump to Tasks, and budget meters.

## Composer

An anchored bottom composer has Send/Queue/Stop and a toolbar ordered model, agent and workspace.
The toolbar ends with the
[subscription usage](../architecture.md#providers) of the conversation's provider, when that
native client is enabled.
The model can be changed while the conversation is idle; the agent and workspace identify the
conversation's fixed choices.

`Enter` sends by default, `Ctrl+Enter` (`Cmd+Enter` on macOS) adds a line, and `Shift+Enter`
adds a line. App Settings → Conversations can invert the Enter and Ctrl/Cmd+Enter actions
for every project. The send button shows an icon, with the current action and both shortcuts
in its tooltip. A selected autocomplete item takes precedence over sending.

The composer supports:

- `@file` workspace file attachments (inline `@` autocomplete,
  bounded, redacted UTF-8 files up to the per-message maximum of App Settings → Conversations,
  default 8, shown as removable chips in the composer and read-only chips on messages and queued
  follow-ups).
- `/` context autocomplete, grouped into Skills and Instructions. Picking a skill adds it
  once to the conversation context; its selected entry shows the description in a tooltip on
  mouse hover or keyboard navigation. Instructions show explicit enabled/disabled states and
  toggle the conversation's effective selection, including inherited instructions. Context
  changes wait until execution is idle. Only skills explicitly selected in the conversation
  appear as chips above the message field, each with a remove button while execution is idle.
- A persisted FIFO queued-messages panel above the composer (up to the maximum of App Settings
  → Conversations, default 10, sanitized plain-text
  follow-up messages with inline Edit, Remove, Clear and manual Send next, auto-dispatching
  after a clean turn and pausing on Stop, failure, budget exhaustion or restart).
- A **Run workflow** menu (reusing the thread's linked task or creating one from the draft or
  thread title).

## Worktree and Local threads

A `Worktree` thread works in its own Git worktree, `.saio/worktrees/<thread>/<thread>` on branch
`saio/<thread>/<thread>`, made from the project's last commit when the thread starts (or on the
next message of a thread that has none).

The thread also records the project's checked-out branch as `base_branch` when the worktree is
first made; a detached HEAD, or a thread stored without the field, has none, and Merge then
refuses with `base_branch_unknown`.

The Inspector shows its branch, base commit and folder. The workspace tooltip explains that
uncommitted changes in the project are not included.

A `Local` thread works in the project checkout itself and has no branch of its own. One
`Local` turn runs at a time per project, because they share the checkout.

Threads run on the native `claude`, `codex` and `agy` clients. The
[verified clients](../security/verified-clients.md#verified-clients) list the builds checked by hand.

## Changes and Git actions

- **Changes.** The Inspector's Changes tab lists changed files, including untracked files, with
  their change kind and added/removed line counts (`+`/`-`). Selecting a file loads a plain-text
  unified diff; **Refresh** reloads the changes. Worktree diffs compare against the recorded
  base commit, including changes already committed on the thread branch. Local diffs compare the
  project checkout against `HEAD`.
  Diffs are untrusted text, sanitized, redacted and size-capped, with truncation indicated.
- **Git actions.** An idle, unarchived Worktree thread offers **Commit** with an editable
  multi-line message, **Merge** into its recorded base branch, **Push**, **Open pull request**,
  and **Discard** with confirmation. A Local thread offers **Commit** and **Discard**, which act
  on the project checkout; Merge, Push and Open pull request need a Worktree thread
  (`git_action_local_unsupported`).
  - A Worktree thread's commit and discard act only on its registered worktree. A Local
    discard resets tracked files and removes untracked ones, keeping ignored files and `.saio/`.
    Local commit and discard wait until every Local turn in the project is idle
    (`local_turn_active` while another conversation uses the checkout).
  - Merge is refused if the base branch is unknown, the project checkout is dirty, is not on
    that branch, or has a merge or rebase in progress. A conflict aborts the merge and leaves
    the checkout exactly as it was.
  - Push and Open pull request run at the operator's click, with no confirmation card. Each is
    a job bound to the thread, branch and current head, withdrawn if the head moves before the
    remote call. Both jobs check whether their effect already exists, and push is never forced.
    Open pull request targets the thread's base branch, or the repository's default branch when
    it has none. They run off the supervisor and UI threads, with the Git settings of the
    project's policy captured at the start of the action.
  - The agent itself commits, pushes or opens a pull request only when its profile sets that
    action to Autonomous ([Git rights](../security/sessions.md#permission-modes-and-the-effect-gate)).
  - Git actions are refused on active or archived threads.

## Archive and restore

**Archive conversation** is in the header's actions menu and on the selected conversation's
sidebar row. Both ask in a confirmation modal.

Archiving commits what is in the worktree to its branch, removes the folder and keeps the
branch; if that commit fails, or the folder is still in use after a few tries (`worktree_busy`),
the thread stays unarchived with the worktree in place.

Archived conversations remain readable and searchable from the sidebar `Archived` filter, Inbox
`Archived` tab, and Command Palette, and can be restored via **Restore conversation**
(`ThreadCommand::Unarchive`): a restored `Worktree` thread rebuilds its worktree from its
preserved branch and checkpoint on the next message.

An agent that changes its worktree's branch or `.git` file makes every later message and the
archive fail with `worktree_failed`; the operator saves what they need from the folder, deletes
it and tries again, and the branch is kept.

## Delete

**Delete conversation** (in the header's actions menu and on the selected conversation's sidebar
row, available on idle and archived conversations, `ThreadCommand::Delete`) removes the conversation and its whole transcript for
good after a confirmation dialog, with the client's files under `.saio/sessions/`. For a `Worktree` conversation the confirmation also offers to
delete its branch: left unchecked, the worktree is committed to the branch like an archive and
the branch stays; checked, the folder is removed without saving and the branch is deleted with
`git branch -D`, losing any unmerged work. If Git cannot save or remove the worktree
(`commit_failed`, `worktree_busy`) or delete the branch, the conversation is kept. An active
conversation refuses with `thread_active`.

## Guided conversations

A conversation (thread) can follow a workflow instead of a run on the engine. Use a run for
parallel agents, isolated worktrees and integration, and a guided conversation for one agent
going through ordered stages, with human checks between them, in the conversation that already
has the context.

Only a workflow whose nodes are all Agent or HumanApproval nodes in one linear chain qualifies:
the first node is an Agent, not a gate, and there is no rework edge (`guide::guided_stages`;
`guide::check_guided_input` gives the Workflows editor its live eligibility reason). Anything
else is refused with `flow_not_guided`, and a conversation with an active guide (Running,
Waiting or Paused) refuses another with `guide_active`. `guide_state` refuses an action the
guide's state does not allow.

### On screen

Start one with the **Guided** chip of the New conversation composer (a workflow picker with a
one-line stage preview and an optional first message), or with **Follow workflow** in the reply
dock of an open conversation, which uses the drafted reply as an optional first message. The
dock menu is disabled during a turn or when no workflow qualifies, and hidden while a guide is
running, waiting or paused.

Each stage and gate appears inline as a stage card ("Stage i/n · Title", a status chip, and any
optional gate brief note), and the conversation Inspector lists all stages with their progress.
A gate card offers **Approve**, and the operator can keep chatting meanwhile. A paused card
offers **Continue** and **Cancel**; **Cancel** is disabled on the card while a turn is active.

### Rules

- The guide is stored on the conversation as `Thread.guide`: the flow, a snapshot of its stages
  (node id, title, gate flag and prompt), so editing the workflow does not change a conversation
  in progress, the current index, a status (`GuideStatus`: Running, Waiting, Paused, Done or
  Cancelled), the turn that runs the current stage and its transcript card
  (`ThreadItemKind::GuideStage`).
  - The `ThreadSupervisor` runs it (`src/run/thread.rs`; the rules are in `src/run/guide.rs`).
  - It does not use the runner's engine, so there is no run, task, report schema, per-stage
    worktree or per-stage branch. The conversation's own location (Worktree or Local), profile,
    permission mode and budget apply to every stage.
- The same chat agent runs every stage as one turn in its native session.
  - The stage text is the node's `brief`, or the node profile's role and instructions when the
    brief is empty, under a "Stage i/n: Title" header, sanitized, redacted and capped at 4,000
    characters. It follows the operator's optional first message and is not stored: only the
    operator's own text is stored as a message.
  - It is text only: the node's profile grants no permission ([security
    rules](../security/sessions.md#guided-conversations)). A gate's text is never sent; a gate
    brief shows as a note on its card.
- After a clean turn the next stage is sent. A gate waits for the operator's Approve, and the
  operator can keep chatting while it waits. An Approve that fails to send leaves the guide
  waiting.
- **Request changes** on the current waiting gate takes 1 to 4000 characters of feedback and
  runs the preceding agent stage again with its stage brief and the operator's comments. The
  comments stay in the conversation history.
  - The same conversation agent revises the plan, and the guide waits for approval again after
    the revision. Costs and conversation limits continue to apply. A failed or interrupted
    revision pauses at its agent stage, where Continue retries it.
  - `ThreadGuide.revision` keeps the redacted feedback until the stage advances or the guide
    ends, so Continue sends the full comment to the agent again, also after reopening, without
    posting it a second time. A guide without that field has no pending revision feedback.
  - Approval is bound to the current gate card, so an earlier card cannot approve a revised
    plan. The gate cannot be approved while the revision runs.
- Stop, an interrupt, a budget limit or a failure pauses a running guide, and so does reopening
  the project (a Running guide becomes Paused). The operator chooses Continue or Cancel. A guide
  waiting at a gate keeps waiting. Cancel is refused with `guide_state` while a turn is active,
  and returns the conversation to a normal chat.
- If queued messages exist after a clean stage, the guide advances to the next stage and pauses,
  so the queued messages run first. After the last stage the guide is Done, whatever is queued.
- A conversation with a Done or Cancelled guide can start a new one. Starting may carry no text,
  and then the stage text is the whole message.
- A guided stage is only as strong as the conversation's own limits: the brief can ask for more
  than the profile allows, and the gate and the client still refuse it.

## Run results in chat

When a conversation hosts a multi-agent run (a run card), the next chat turn gets a bounded,
redacted block of that run's results, wrapped as untrusted data and put before the operator's
message, which is stored without it, so the chat agent can discuss them. The block is built from
the stored run and does not change the engine, its reports or its storage. [Run results in
chat](../security/sessions.md#run-results-in-chat) owns what the block holds, its limits and how
it is delimited as untrusted data.

## Acceptance criteria

- Closing a project or window asks first while a thread commit, merge, discard, Git request or
  approved Git job is admitted, as it does for a conversation turn. Paused queued messages on an
  idle thread are persisted in SQLite and do not trigger close confirmation or auto-dispatch on
  reopen.
- Two projects can run turns concurrently in one window. A second window shows the
  existing holder's project as locked. Restart restores projects and thread history and
  marks an active turn as interrupted.
- Ask requires approval before writing or executing. Policy denials never prompt or run.
  A worktree turn leaves the project checkout untouched until the operator explicitly merges.
- Changes lists file kinds and `+`/`-` counts, includes untracked files, and loads sanitized,
  size-capped plain-text unified diffs with a truncation notice. Refresh reloads the list.
  Worktree comparisons use the recorded base commit; Local comparisons use `HEAD` and offer
  only Commit and Discard.
- Commit accepts an editable multi-line message, and discard requires confirmation. In a
  Worktree thread both validate the registered worktree. Active or archived threads refuse Git
  actions.
- Merge targets the thread's recorded base branch. An unknown base branch, dirty project
  checkout, another checked-out branch or an ongoing merge/rebase refuses it. A conflict is
  aborted and leaves the checkout untouched.
- Push and Open pull request are separate jobs bound to the thread, branch and head, run at the
  operator's click. A head that moves before the remote call withdraws the job. Each checks for
  an existing effect, push is never forced, and neither job blocks the supervisor or UI thread.
- The same run appears in the thread and in Runs. Approvals and answers in either view
  update that run and appear in both views.
- A conversation follows only a linear Agent and HumanApproval workflow that starts with an
  Agent (`flow_not_guided` otherwise). Stages run as turns of the same chat agent under its own
  profile, mode and budget, a gate waits for Approve, and Stop, failure, a budget limit or a
  restart pauses a running guide until Continue or Cancel. Cancel is refused while a turn is
  active, a last stage that ends cleanly with queued messages ends the guide as Done, and a
  new guide can start after Done or Cancelled. No task, run, worktree or branch is made per stage.
- The turn after a hosted run carries its bounded, redacted results as untrusted data, within
  the [limits](../security/sessions.md#run-results-in-chat), only for runs finished since the
  last turn (or the newest ones in a new session), and each run in progress adds one status
  line. The stored message stays the operator's own.
