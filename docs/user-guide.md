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
- type `/` to run **Commands** (`/plan`, `/build`, `/config`, `/help`), add **Skills** to the
  context or toggle **Instructions** on and off, including instructions inherited from the agent;
  the selected entry's description appears in a tooltip when using the mouse or arrow keys;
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

### Configure SAIO or get help in chat

Use `/config` or `/help` from the `/` menu (or prefix a message with `/config` or `/help`) to
switch the conversation into a SAIO assistant mode where your project files stay strictly
read-only:

- **`/config`** lets the assistant inspect and configure SAIO for you — creating or editing
  agents, roles, skills, instructions, workflows, tasks, triggers, project policies, and safe
  App Settings preferences — and reloads the interface automatically as changes are saved.
- **`/help`** answers questions about where SAIO features, screens, settings, workflow steps, and
  shortcuts live, tailored to your setup without exposing any secrets.

Click the active mode pill in the composer toolbar or send `/build` to return to normal project
chat.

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

If two agents changed the same lines, the step that joins their work stops and nothing is lost.
The run's card shows the files and offers **Resolve with an agent**, **Open folder** (edit the files by
hand, then press **Continue**), **Retry** (deletes the folder and its edits, after asking) and
**Cancel run**. A resolution an agent makes for you is reviewed first: the card shows what it
changed. **If two agents changed the same lines**, on an integration or source control step, sets
whether the step asks you, has an agent resolve for your review, or has an agent resolve and goes on.

To publish a run, add a **Source control** step after the agents in **Workflows**. It joins their
work into the run's branch by itself, so no integration step is needed, and always commits it.
Tick what else it does: **Push**, **Open a pull request**, **Wait for CI** (GitHub's automatic
checks), **Merge the pull request** and **Update the local base branch**. Ticking a box also ticks
what it needs. A later step can wait for the checks of, or merge, the pull request an earlier step
opened. To have the commit message and the pull request written for you, write what you want, or
click an example, and choose **Who writes the text** (without one, SAIO's own texts are used);
the approval card shows the text before anything leaves your machine. SAIO runs Git itself. The step also lets you turn approvals off, set
when they expire, choose a **Merge method**, and set how often and how long to wait for CI.
**Force push** is in the step's **Execution** tab.
To let an agent push by itself, set **Git push** to **Autonomous** in its profile.

**Memory** lists what agents saved about the project in `.saio/memory/` and removes entries.
Ask an agent to remember something and it saves a note there; agents read the notes when they
may matter. **Give agents a project memory** in App Settings turns the tool off for every
project.

**Limits and tools** also holds the project's **Max concurrent agents** and **Max plan items**,
a **Clients** group (**Codex features to keep on**, **Extra environment variables for
clients**) and a **Git** group: the **Remote** SAIO pushes to (`origin` unless you change it),
**Run repository Git hooks** and **Sign commits**, both off unless you turn them on.

Every run happens in a conversation. Its card shows the steps and what the agents are doing, and
there you answer their questions, approve or request changes, and cancel, resume, retry or skip.
The **Run** tab of the side panel (`Ctrl+\`) has the cost, log and events. A click on a run
under **Automations**, in the Inbox or in the command palette takes you to its conversation.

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
& review**, **Conditional routing (Agent A / Agent B)**, or **Build, open and merge a pull request**), duplicate an existing workflow, or click any workflow card to edit it on the visual
canvas:

- **Shapes and colors on the canvas**: each step kind uses a distinct silhouette, icon and color
  (diamonds for **Condition (IF)**, role-colored cards for agents, amber octagonal gates for
  **Human approval**, hexagons for **Split plan** and **Loop**, compact pills for
  **Integration**, folded documents for **File**, parallelograms for **Transform**, and top-striped
  cards for tests, commands and external integrations). Edges inherit branch colors, and ways back to fix
  go over the top of nodes.
- **Searchable step catalog**: click **Add step** to search and insert any step kind. Each one
  says in a line what it does. An **Agent** step takes its agent profile in the side panel's **Configure** tab.
  A step with several incoming connections waits for all of them, or, with **When to start** set
  to **The first one finishes**, starts on the first and cancels the agents that only served it.
- **Side panel**: with a step selected, its kind, name and `⋯` menu (**Move earlier**, **Move later**,
  **Copy**, **Remove step**) stay above three tabs: **Configure** (what the step does), **Data**
  and **Execution** (how long it may run, what happens when it fails, what it waits for). With
  nothing selected, the tabs are **General**, **Limits**, **Rework** and **Versions**. A dot marks
  a tab with a problem, clicking a problem opens its tab, and the information icon beside a label
  explains the field.
- **What a step gets and hands on**: the **Data** tab shows what it **Receives** (the task and the **Instructions for the agent**, what the
  steps before it hand on, the current item of a loop, what a way back to fix sends) and the data it
  **Hands on**. Canvas arrows carry short badges for the ways out of a step and for key handoffs
  (`Plan`, `1 per item`, `Branch`).
- **Insert data**: the button beside a field lists what the earlier steps hand on, by name
  (**Plan items · planner**), and puts it where the cursor is. Fields that a run guards, such as
  command arguments, file paths and branch names, list only data that no agent or outside
  service wrote.
- **Split plan**: add a **Split plan** step after a Planner so a downstream Builder set to
  **Parallel — one per plan item** runs one isolated agent per plan item, all at the same time.
- **Loop**: repeats steps once for each item of a list, one item at a time. Connect the step with
  the list to the loop, and the port on the right, **For each item**, to the first step to
  repeat. That step and all that follow it repeat, and they can use the **Current item**. The port
  below, **After**, leads to what runs once at the end, with the **Result of each item**. A
  planner before the loop fills in the list by itself.
- **Condition (IF)**: goes one way for yes, by the port on the right, and another way for
  anything else, by the port below (**Else**). **Else** can stay unconnected: the flow ends there.
  Choose the question (**Did the reviewer approve?**, **Did the tests pass?** or **Compare some
  data**, with the data, the comparison and the value; a number compared with data of no fixed
  type counts as a number, unless writing it as one would change it, as in `007` or `1.10`), or let **An AI agent** answer. Connecting
  either port to an earlier step creates a way back to fix, taken a limited number of times.
- **Undo and redo**: `Ctrl+Z` and `Ctrl+Y` (or `Ctrl+Shift+Z`), or the two arrows on the canvas,
  cover steps, connections, positions and settings, also after a save. In a text field, `Ctrl+Z`
  undoes the text. **Discard changes** goes back to the saved workflow.
- **Keyboard navigation**: press `Tab` and `Shift+Tab` on the canvas to step through nodes.
- **Several steps at once**: `Shift+click` or `Ctrl+click` (`Cmd+click`) picks cards one by one,
  and `Shift+drag` on the background draws a box around them. Drag one to move them all, press
  `Delete` to remove them or `Escape` to let them go.
- **Copy and paste**: `Ctrl+C` and `Ctrl+V` (`Cmd+C` and `Cmd+V`) on the canvas copy the selected
  steps, also into another workflow. Copies keep the connections between them, not the ones to
  steps left out. They land beside the originals, or in the middle of the canvas when that spot is
  out of view. The canvas has the keyboard as soon as the workflow is on screen.

Any valid workflow can run in any open project.

## Automations

Open the project's `⋯` menu, then **Automations**, to start workflows without doing it by hand.
It has three parts: **Task automation**, **Triggers** and **Runs**, the list of what is queued or has
run. Both kinds of automatic start run a workflow while SAIO has the project open.

### Set up your first trigger

1. Click **New trigger**.
2. Under **When**, choose a **Type** and fill it in: **Schedule** (every so many seconds), **File
   watch** (a file matching a pattern changes), **Task event**, **Git event** or **Flow
   completed** (another workflow finishes).
3. Under **Then**, choose the **Workflow**, give the trigger a **Name** and click **Save**. A
   workflow that needs a task cannot be triggered.
4. Try it with **Run now** in the trigger's `⋯` menu, which opens the run's conversation.

Closing a form with unsaved edits asks before dropping them.

The switch on the row turns the trigger off and on. After you reopen a project, triggers stay
paused until you click **Resume triggers**.

### Work through open tasks

The task automation picks an Open task and runs a workflow on it, again and again.

1. Under **Task automation**, click **Configure** and choose a **Workflow** (for example, one created
   from the **Build, open and merge a pull request** template).
2. Set the **Interval (minutes)** between idle checks and choose **How to choose the task**:
   - **Highest priority (automatic)** picks the highest-priority Open task (oldest first) using zero
     tokens.
   - **Chosen by an AI agent** runs a read-only agent profile with optional **Picker instructions**
     to select the best Open task to run next.
3. Choose whether to check immediately after a run succeeds, mark the task **Done** on success, and
   pause if a run fails or waits for approval, then click **Save settings** and **Close**.
4. Click **Start** to begin, **Check now** to check immediately, or **Pause** to stop scheduling
   further tasks. These runs are listed with the origin **Task automation**.

To check every few seconds instead, add a **Task Picker** step at the start of the workflow, set
its **Interval (seconds)**, save, and turn on **Active in this project** in the step's settings.
Open tasks waiting in the run queue are left to the queue.
With an AI choice, a check that finds open tasks calls the agent, which can cost much at a
short interval. After the agent picks nothing, a failed call, an unusable answer or a refused
start, the same open tasks, picker instructions and agent model are sent again only after 30
minutes, and a change to any of them is sent at the next check. **Check now**, **Start** and the end
of a run the picker started ask again at once.

When you reopen SAIO, the task automation stays paused until you click **Resume**. The sidebar
shows a status dot on projects where it is active, and a yellow one where a problem paused it,
such as a failed run.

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
| `Ctrl+C` / `Ctrl+V` (`Cmd+C` / `Cmd+V`) | Copy and paste the selected steps on the workflow canvas |
| `Shift+Click` / `Ctrl+Click` (`Cmd+Click`) | Add a workflow step to the selection or take it out |
| `Shift+Drag` | Select the workflow steps in a box |
| `Delete` / `Backspace` | Remove the selected workflow steps |
| `Esc` | Close the open panel or dialog, or clear the canvas selection |

## Going further

- [What agents may do](security.md): permissions, approvals and safety limits.
- [Desktop app behavior](agents/desktop-app.md) and [workflow runner](agents/runner.md): the
  detailed specifications.
