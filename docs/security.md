# Security and permission model

SAIO is a native desktop app and does not run agents yet. The requirements below
describe what the app guarantees today and what real workflows must add. One local
operator controls each instance. See the [local architecture decision](adr/0007-local-solo-projects.md)
and the [native app decision](adr/0008-native-rust-desktop-app.md).

## Local access

The app opens no network port and makes no provider calls, so there is no listener to
protect. Each process owns one project and takes an exclusive lock on its data
directory, so two processes never write the same project. Project data lives in
`.saio/` inside the project and stays out of version control through its own
`.gitignore`. Validate every path at the filesystem boundary before reading or writing
it. If a local service is added later, bind it to loopback and protect state-changing
calls against requests from other origins.

The only process SAIO starts today is a provider client's `--version`, with a fixed
argument, no input and a timeout. It runs from a neutral folder and finds the client
only on the PATH, because the project folder is untrusted and may hold a script with the
client's name. SAIO also refuses links inside `.saio/`, so project content cannot make
it write outside the data directory.

The runner ([specification](agents/runner.md), [ADR-0009](adr/0009-workflow-runner.md))
will add processes: `git`, `gh` and the native clients. Each one is found only on the PATH,
never in the project folder, and starts with an environment allowlist. Clients run in an
agent's worktree, and their prompt goes through standard input, never an argument. Every
new process the app starts is listed here before it ships.

## Roles and permissions

The local operator can manage the project and decide approvals. The earlier
team role matrix belongs to the [historical contract design](agents/contracts.md#authorization).
Agents get explicit capabilities determined by their profile, project policy,
workflow stage and applicable approval. System policy bounds the result.
Enforce it in the runtime and tools. The UI can display policy decisions.

An agent may request additional capabilities. Ambiguous or unauthorized
actions fail closed. Repository content is untrusted input and cannot raise
permissions or override instructions from the runtime. Keep writable paths,
shell commands, network access, Git actions and secret use within explicit
limits.

## Secrets

Store credentials outside project settings, using an encrypted store or a
provider-supported native mechanism. Resolve only the credentials needed for
the action. Keep values out of logs, artifacts and the UI. Cloning project
settings excludes both credentials and references. Use native subscription
authentication only through the provider's supported client and mechanisms.

## Sandbox

Real agent tools require isolated execution. Use separate worktrees for
concurrent writers and control filesystem access, network, environment,
resources and process lifetime. Deny host filesystem and Docker socket access
by default. The runner isolates with a worktree per agent instance and the
client's own sandbox and permission controls, which the runner configures from
the profile and the tool policy. A permission the client cannot enforce is
refused when the run starts and is never silently dropped. Container isolation
is not part of the first runner. The app without a runner needs only the Rust
toolchain.

## Approvals

Keep human approval for sensitive effects such as expanding tool access,
pushing changes and merging a pull request. Record the requested action and
scope, the local operator's decision and the time. An approval covers the
stated action once.

## Audit

Record important decisions and side effects with the project, run and actor
(operator, agent or system). Retain this history with the owning project and
redact secrets. Record base commits and detect drift before integrating agent
changes. Preserve deterministic test results and reject malformed
machine-readable artifacts at the workflow boundary.
