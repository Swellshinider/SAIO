# User guide

How to work with SAIO day to day. [Install it](installation.md) first.

## Set up your first project

1. Click **Add project** and choose a folder. It must be the top level of a Git repository
   with at least one commit.
2. On **Set up SAIO in this folder**, type a **Name**. You can copy budget limits and tool
   policy from another project.
3. Click **Create**. SAIO makes a `.saio/` folder that Git ignores.
4. Open **Settings → Providers** and enable the native client you use under **Subscription**.
   This applies to every project. **Test** shows **Client answers** when the client is installed;
   it does not check that you are signed in. With a subscription, **Refresh** under **Subscription
   usage** shows how much of each limit you used and when it resets.

You can also start SAIO from a terminal: `saio` restores your last projects, and
`saio <folder>` opens that folder alone.

### Use Codex instead of Claude Code

1. Open **Settings → Providers** (**Subscription** tab), enable **Codex** and press **Test**.
2. Open **Agents** in the sidebar. Edit each agent profile you want on Codex, set **Provider** to
   **Codex**, choose a model from the **Model** combobox (for example `default`), and enable
   **Delete files** alongside **Write files** on Builder (Codex's patch tool can delete files, so
   a profile that allows writing must also allow deletion), then save.
3. For workflow runs, check the opt-in **Clear the starter Denied paths list...** option during
   [project setup](agents/desktop-app.md#setup), or open the project's `⋯` menu → **Project
   settings → Limits and tools**, empty **Denied paths** (and **Denied commands** when any agent
   has **Shell** or custom tools enabled), then save.

These settings allow Builder to delete files in its writable workspace and clear the blocking
policy rules for Codex. Codex runs commands inside its sandbox even with **Shell** off. A Codex
agent that may write with the network on must also have **Git push** set to **Autonomous**,
because its sandbox cannot tell a push from other traffic. Adding the project's `.git` folder
under **Extra writable folders (Codex)** should let a Codex agent commit from its worktree (not
verified with a real client). Read the [client permission
limits](agents/agent-execution.md#permissions) before changing these controls.

### Use Antigravity instead of Claude Code

1. Open **Settings → Providers** (**Subscription** tab), enable **Antigravity** and press
   **Test**.
2. Open **Agents** in the sidebar, set **Provider** to **Antigravity** and choose a model from
   the **Model** combobox (for example `default`, `gemini-4-neon-medium` or
   `gemini-4-carbon-medium`), then save.
3. For workflow runs, check **Clear the starter Denied paths list...** during project setup, or
   open **Project settings → Limits and tools**, empty **Denied paths** and save.
- Leave **Load my client configuration** off. SAIO runs `agy` on a configuration folder of its
  own, with your sign-in and none of your `~/.gemini` settings.
- A repository with hooks, plugins or MCP settings in `.agents`, `.agent`, `_agents` or
  `_agent` is refused ([why](security/agent-processes.md#antigravity-repository-configuration)).

### Use a local model (llama.cpp or LM Studio)

SAIO runs a local model through Claude Code, which talks to the server's Anthropic Messages
endpoint (`/v1/messages`). Claude Code must be installed; no Anthropic sign-in is used.

1. Start the server: `llama-server -m <model.gguf> --alias <name>` (port 8080 by default; without
   `--alias` the model is named after its file), or start the LM Studio server (port 1234, version
   0.4.1 or later) and load a model.
2. Open **Settings → Providers** (**Local** tab). Check the **Server address**, press **Save** if
   you changed it, enable **llama.cpp** or **LM Studio** and press **Test**. The card lists the
   models the server reported.
3. Open **Agents** in the sidebar, set **Provider** to that server and choose one of its models
   from the **Model** combobox, then save.

The agent has the same permissions and controls as a Claude Code agent, except **Load my client
configuration**, which a local server refuses.

## Conversations

Chat is checked on Windows ([verified clients](security/verified-clients.md)). Click **New conversation**, pick an agent and send your request.
The project heading and composer are centered in the workspace. The toolbar orders the
controls as model, agent and Local/Worktree; in an existing conversation, its agent and
workspace are fixed. Hover over the workspace control or an option to read how it works.

In the composer you can:

- attach project files with `@file`;
- type `/` to run **Commands** (`/plan`, `/build`), add **Skills** to the context or toggle
  **Instructions** on and off, including instructions inherited from the agent; the selected
  entry's description appears in a tooltip when using the mouse or arrow keys;
- remove a skill you added with the button on its chip;
- queue follow-up messages while the agent is working;
- start from an existing task.

`Enter` sends your message. `Ctrl+Enter` or `Shift+Enter` adds a line.
You can invert Enter and Ctrl+Enter under **Settings → Conversations**. The send icon's
tooltip shows the current action and shortcuts. When autocomplete is open, Enter selects its
highlighted item.

### Plan before building

To explore the codebase and agree on an approach before any files change, click **Plan** in the
composer toolbar, pick `/plan` from the `/` menu, or start your message with `/plan` (for example
`/plan Refactor the authentication flow`).

While Plan mode is active, the agent runs read-only and blocks writes and commands until you
approve. When a planning turn finishes, an inline **Plan ready for approval** card appears in the
conversation:

- **Approve & build** exits Plan mode, switches to the agent's build permissions and starts
  implementing the plan. If you planned with a read-only agent profile, pick an enabled writable
  agent in the card's **Build agent** menu before approving.
- **Request changes** keeps you in Plan mode and focuses the composer so you can ask for revisions.
- **Exit plan mode** (or `/build`, or clicking **Plan** again) leaves Plan mode without starting a
  turn.

### Choose where the agent works

| Mode | What happens |
| --- | --- |
| **Local** (default) | The agent works directly in your project folder. Changes affect your files immediately. One Local conversation works at a time per project. |
| **Worktree** | The agent gets its own folder and branch, starting from your last commit. Your uncommitted changes are not included, and your files stay untouched. |

### Review the result

Open the **Changes** tab to see changed files and diffs. In a Worktree conversation you can
commit, merge into the branch you started from, discard the changes, or push and open a pull
request. **Push** and **Open pull request** are separate buttons that act as soon as you click
them; the pull request targets the branch you started from. In a Local conversation you can
commit or discard the changes in your project folder; discard keeps ignored files.

### What an agent may do

In **Agents**, each profile sets what its agent may do:

- **Git commit**, **Git push** and **Open pull request** are each **Manual** (only you do it,
  with the buttons) or **Autonomous** (the agent may do it itself within the project policy).
  **Git read** is a switch.
- **Shell with best-effort rules** gives the agent a shell even where the client cannot fully
  hold it to the file, path and network rules. Destructive commands such as `rm` or
  `git reset --hard` ask you first in a conversation and are denied in a workflow.
- **Load my client configuration** also loads your own client settings, MCP servers, hooks,
  rules and commands, which can allow more than the profile.
- **Extra writable folders (Codex)** lets a Codex sandbox write outside its workspace.
- **Maximum questions per step** sets how many questions the agent may ask you during a run.

The conversation follows its agent profile. A profile without file-write, file-delete, Git
commit or Git push permission is read-only. A Claude Code profile with any of them runs in Auto
mode within its profile and the project policy, and a Codex or Antigravity one runs in Ask
mode, which asks
you before each write, command or network action. In **Limits and tools**, **When a request is outside the policy** decides what happens in
Auto mode to an action SAIO cannot check: allow it, deny it, or ask you (the default).

**Settings → Conversations** sets, for every project, how many messages may be queued, how
many files a message may attach and after how many idle minutes a conversation's client
closes, along with the shortcut for sending messages.

You can search a conversation (`Ctrl+F`), copy its transcript with secrets redacted, archive
it and restore it, or delete it for good (for a worktree conversation, you choose whether its
branch goes too).

## Workflow runs

A run hands a task to a team of agents. Start one from a task, or choose **Workflow** in a new
conversation and press **Run**. Each agent works in its own Git worktree, and the run ends on a
local branch.

To publish a run, add an integration step and a source control step after it in **Workflows**.
A source control step can run as a single **Full** step or be split into **Push & open/update PR**
(so review runs on an open pull request) and **Wait for CI, merge PR & sync base** (which polls
GitHub pull request checks, merges once checks pass, and fast-forwards the local base branch). In
the step you can turn approvals off, set when they expire, choose a **Merge method** (merge commit,
squash or rebase), configure CI poll interval and timeout, and turn on **Force push (with lease)**.
To let an agent push by itself, set **Git push** to **Autonomous** in its profile.

**Memory** lists what agents saved about the project in `.saio/memory/` and removes entries.
Ask an agent to remember something and it saves a note there; agents read the notes when they
may matter. **Give agents a project memory** in App Settings turns the tool off for every
project.

**Limits and tools** also holds the project's **Max concurrent agents** and **Max plan items**,
a **Clients** group (**Codex features to keep on**, **Extra environment variables for
clients**) and a **Git** group: the **Remote** SAIO pushes to (`origin` unless you change it),
**Run repository Git hooks** and **Sign commits**, both off unless you turn them on.

While it runs you can follow the agents' output, steps, logs and cost, answer their
questions, approve or request changes, and cancel, resume, retry or skip. Open a run from its
card in the conversation, from the Inbox or from the command palette (`Ctrl+K`).

## Tasks

Each project has a Tasks board: open the project's `⋯` menu, then **Tasks**. Search it by title
or label, or filter it by priority.

## Agents, Roles, Skills and Instructions

**Agents**, in the sidebar, gathers your global team configuration across four tabs shared by
all your projects:

- **Agents** defines agent profiles, each with a role from your catalog, a provider, a model
  picked from the provider's available models combobox, optional fallback models, instructions,
  permissions and limits.
- **Roles** lets you define, rename and delete your own roles. SAIO creates starter roles on
  first install as editable examples; renaming a role updates agent profiles, skills and
  instructions that reference it.
- **Skills** are reusable abilities. Apply one to every agent, to a role or to chosen agents.
  A token dashboard shows what they cost, and you can import and export `SKILL.md` files.
- **Instructions** are your own guidance, with the same targeting, a preview and token
  estimates.

When they disagree, an agent profile's own text wins over Instructions, and Instructions win
over Skills. Permissions and approvals apply to all of them.

## Workflows

**Workflows**, in the sidebar, holds global workflow definitions shared across all projects.
Use **New workflow** to start from a **Blank workflow** or from a starter template (**Plan, build
& review**, **Conditional routing (Agent A / Agent B)**, or **Autonomous PR + CI pipeline (OpenBot
style)**), duplicate an existing workflow, or click any workflow card to edit it on the visual
canvas:

- **Shapes and colors on the canvas**: each step kind uses a distinct silhouette, icon and color
  (diamonds for **Condition (IF)**, role-colored cards for agents, amber octagonal gates for
  **Human approval**, hexagons for **Split plan** and **Loop**, compact pills for **Join** and
  **Integration**, folded documents for **File**, parallelograms for **Transform**, and top-striped
  cards for tests, commands and external integrations). Edges inherit branch colors, rework loops
  arc over the top of nodes, and active breakpoints show a red marker on the node.
- **Searchable step catalog**: click **Add step** to search and insert agents or any step kind
  from a grouped popover with matching icons and colors.
- **How steps communicate**: selecting any step opens a summary at the top of the side panel
  showing what the step receives (including the task prompt and any **Step instructions** for
  agents, upstream outputs, incoming rework feedback and isolated Git worktree status) and what it
  produces. Workers run directly from the task and **Step instructions** without requiring a
  planner or approval gate. Canvas arrows also carry short badges for **Condition (IF)** branches
  and key handoffs (`Plan`, `1 per item`, `Branch`).
- **Split plan**: add a **Split plan** step after a Planner so a downstream Builder set to
  **Parallel — one per plan item** runs one isolated agent per plan item.
- **Condition (IF)**: route between different agents or loop back on rework. Choose **Rule on
  previous step** (for example **Review approved?** or **Tests / checks passed?**) or **AI
  decision** (pick a router agent and write **Routing criteria**), then pick a target step (or
  **Finish workflow**) for each branch. Selecting an earlier step creates a bounded rework loop.
- **Keyboard navigation**: press `Tab` and `Shift+Tab` on the canvas to step through nodes.

Any valid workflow can run in any open project.

## Autonomous task loops

Each project can run open tasks automatically through the collapsible **Task automation** card at
the top of its **Runs** screen:

1. Expand **Task automation** and choose a **Workflow** (for example, one created from the
   **Autonomous PR + CI pipeline (OpenBot style)** template).
2. Set the **Interval (minutes)** between idle checks and choose a **Task picker**:
   - **Highest priority (automatic)** picks the highest-priority Open task (oldest first) using zero
     tokens.
   - **AI Task Picker (agent)** runs a read-only agent profile with optional **Picker instructions**
     to select the best Open task to run next.
3. Choose whether to check immediately after a run succeeds, mark the task **Done** on success, and
   pause if a run fails or waits for approval, then click **Save settings**.
4. Click **Start** to begin the loop, **Check now** to run a check immediately, or **Pause** to
   stop scheduling further tasks.

When you reopen SAIO, automation stays paused until you click **Resume**. The sidebar displays a
subtle status dot on projects with active or paused automation.

## Inbox and search

- **Inbox** gathers approvals, agent questions, and recent and archived conversations and
  runs from every open project. Its **All** filter also lists open tasks, respecting the project
  scope and search. Select a task to start a linked conversation with its content pre-filled.
- The command palette (`Ctrl+K`) finds commands, projects, conversations, tasks, runs,
  skills and instructions.
- **Recents** in the sidebar lists conversations, with filters and message search.

## Several projects at once

Add as many projects as you like. Runs and conversations keep going when you switch between
them. A project open in another window appears locked. Closing a project or window with work
in progress asks you to confirm.

## Settings

**Settings**, at the bottom of the sidebar, holds what applies to every project: theme,
language (English, Portuguese or Spanish), updates, conversation limits and providers. Its sub
sidebar splits them into **Appearance**, **Conversations**, **Providers** (with **Subscription**,
**Local** and **API Key** tabs) and **Updates**. Each project's `⋯` menu has **Project settings** for its
**Limits and tools** (including project-local custom tools and which global agents can run them)
and **Memory**.

**Zoom**, under **Appearance**, scales the whole interface from 50% to 200%. `Ctrl+Scroll`
steps through the same levels from any screen. Over the workflow canvas
it zooms the canvas.

## Subscription usage

The card of an enabled client under **Settings → Providers**, and the reply box of a
conversation, show the limits of your subscription. The reply box names the most used one; point
at it for the others, or click it to ask again. After your conversations finish working, SAIO
refreshes the clients you asked before. An API key has no such limits.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+K` | Command palette |
| `Ctrl+B` | Show or fold the sidebar |
| `Ctrl+\` | Show or hide the inspector panel |
| `Ctrl+F` | Find in conversation |
| `Ctrl+Shift+F` | Search the sidebar |
| `Ctrl+Scroll` / `Cmd+Scroll` | Zoom the interface, or the workflow canvas under the pointer |
| `Enter` | Send (configurable in Settings → Conversations) |
| `Ctrl+Enter` / `Cmd+Enter` | Add a line (configurable in Settings → Conversations) |
| `Shift+Enter` | Add a line |
| `Esc` | Close the open panel or dialog |

## Going further

- [What agents may do](security.md): permissions, approvals and safety limits.
- [Desktop app behavior](agents/desktop-app.md) and [workflow runner](agents/runner.md): the
  detailed specifications.
