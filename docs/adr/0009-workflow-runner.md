# 0009. Workflow runner

- Status: Accepted
- Date: 2026-11-26

## Context

[ADR-0008](0008-native-rust-desktop-app.md) made the configuration real and left agent
execution for a runner. Running agents changes the security position of the app: it starts
long-lived processes that read and write the project, and the project folder is untrusted
input. The [security model](../security.md) requires isolated workspaces, one-time
approvals, bounded retries, versioned artifacts and redacted logs. The
[runner specification](../agents/runner.md) defines the behavior. This record fixes the
decisions behind it.

## Decision

- **In-process engine.** The engine runs on its own thread inside the app, with its own
  database connection. One process still owns one project, and there is still no server or
  listener. A closed or crashed app leaves the run `interrupted`, and the operator resumes
  or cancels it. A detached `saio run` process was rejected: it would put two processes on
  one project.
- **Worktree plus the client's own sandbox.** Every agent instance gets a Git worktree under
  `.saio/worktrees/`. The agent's permissions and the tool policy are translated into the
  Claude Code and Codex permission and sandbox controls. A permission that cannot be
  expressed is refused at start. Containers were rejected for this slice: they need Docker
  and a way to sign the client in inside the container.
- **Working directory.** The provider check runs from a neutral folder because it must never
  execute project files. An agent has to work in the project, so it runs in its worktree.
  The client is still found only on the PATH, with the current directory excluded from the
  search, and runs with an environment allowlist.
- **Prompt on standard input.** Task text never becomes a process argument, so it cannot
  reach a shell command line, which on Windows includes the `cmd` that starts npm shims.
  Arguments are fixed or come from validated catalog values.
- **Local branch as the result.** A run integrates into `saio/<task>-<run>`. Pushing and
  opening a pull request are the SourceControl node, behind an approval of that single
  action. API providers do not run.
- **Snapshots.** A run copies the workflow and the agent profiles it uses, because version
  history keeps metadata only and a run must be reproducible.
- **Storage.** Runs, events and approvals are new record kinds in the existing JSON
  document table, so there is no migration. Logs are files, redacted before they are
  written.
- **No new dependencies.** Threads and channels from the standard library, the `git` and `gh`
  executables, and serde for report validation. No async runtime.
- **Phases.** The work ships as six reviewed changes (see the specification), with a fake
  agent covering the engine before any real client is wired in.

## Consequences

- The app depends on `git` at runtime, and on `gh` for pull requests. Both are checked before
  a run starts.
- A run's safety rests partly on the client's sandbox, which SAIO does not control. The
  specification limits the effect by refusing what it cannot express, and a later container
  option can sit behind the same adapter boundary.
- The agent process shares the user's account. The environment allowlist keeps unrelated
  secrets out of it, but a client's own sign-in is available to it by design.
- One workflow runs at a time per project, which keeps recovery and the project cap simple.
- Tests stay free: the engine takes a launch function, and the real adapters are tested for
  their arguments, environment and report handling without a provider.
- The security documentation changes from "starts only a version check" to a list of the
  processes the runner starts, and every new process needs an entry there.
