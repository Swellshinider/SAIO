# 0010. Custom tools are exact shell commands the client enforces

- Status: Accepted
- Date: 2026-11-28

## Context

An agent profile can allow or deny the shell, and the project tool policy can deny commands,
but nothing lets the operator say "this agent may run `cargo test`" and nothing else. The
[runner](../agents/runner.md) translates permissions into the controls of the native clients
and refuses what a client cannot enforce ([ADR-0009](0009-workflow-runner.md)), so a tool
feature has to be something the clients can hold to. Claude Code can allow one exact shell
command per rule. Codex has no rule for commands: its sandbox bounds what commands do, and it
keeps a shell whatever the profile says. Neither client can enforce a working directory,
arguments, an environment or a timeout for one command.

## Decision

- **A tool is a custom command.** `Tool { id, name, description, command, enabled }`, per
  project, edited under Limits and tools and assigned to agent profiles by id
  (`AgentPermissions.tools`). Arguments, a working directory and a timeout are left out,
  because no client could enforce them.
- **Tools live in the tool policy**, as `ToolPolicy.tools`, so a run's snapshot of the policy
  already carries them and copy-from carries them with the tool policy section. Both new
  fields are `#[serde(default)]`: the store keeps JSON documents, so older documents load
  with no tools and there is no migration and no schema version change (a bump would also
  break copying settings from a project that has not been opened since).
- **The command is plain.** 1 to 200 characters, only ASCII letters and digits, spaces and
  `_ . / : = , + @ % -`, with runs of spaces made one. An allowlist rather than a list of
  forbidden characters, so no shell syntax, glob or invisible character gets through and the
  string a client matches is the command that runs.
  It must not match the policy's denied commands, checked with the runner's own matcher when
  the policy is saved (and again when a run starts), and a denied entry that hits a tool is
  refused.
- **Claude Code gets one exact allow rule per tool** (`Bash(<command>)`, no `*` form) and
  `Bash` in its tool list and start-up check. A profile that already has the shell is
  unchanged. A profile that can write is refused (`tool_runs_written_code`): it could write
  code and run it through `cargo test`, around the denied paths and the network rule. A Git
  tool is held to the profile's Git permissions (`tool_git_forbidden`).
- **Codex cannot allow a list of commands**, so a tool means a shell inside its sandbox, and
  the refusals of a shell apply (denied paths, and denied commands next to a shell). Nothing
  beyond the sandbox is enforced.
- **Disabled tools are not granted** and stay out of the prompt. The prompt lists the
  assigned tools as operator text.

## Consequences

- A read-only Claude Code agent can run `cargo test` and nothing else, which is the common
  need. The tool still runs repository code with the operator's rights and, as a command, is
  not confined by Claude Code's file or network rules.
- A Codex agent with a tool is held to the sandbox only, and the operator has to empty the
  denied lists to run it. The documentation says so.
- Removing a tool an agent lists is refused until the agent drops it, so no profile points at
  a tool that is gone. Copying agents without the tool policy drops their tool ids.
- The store reuses the runner's denied-command matcher (`run::is_denied`) instead of having its
  own, so a tool is judged the way a test command and a shell rule are. That ties the store to
  the runner module on purpose, and the matcher stays where it is.
- A later container option or a command allow-list in Codex would change the Codex rows
  without changing the data model.
