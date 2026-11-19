# Security and permission model

Security is architecture, not prompt wording. Every rule here is enforced by code
outside the model: the policy engine, runtime and tool boundaries. See
[architecture.md](architecture.md) for the subsystems mentioned.

Items marked **Proposed** are defaults awaiting review.

## Hard constraints

SAIO must not:

1. Use free-form Markdown as the machine-to-machine protocol.
2. Let agents raise their own permissions.
3. Give agents unrestricted repository, shell, network, secret, Docker or Git access.
4. Depend on one LLM provider, one model or a fixed number of agents.
5. Require every task to run the same workflow, or assume every task needs
   exploration, implementation, testing and review.
6. Allow infinite retry or rework loops.
7. Store provider secrets in plain text, or put API keys in prompts unless strictly required.
8. Reuse subscription tokens outside provider-supported mechanisms, or scrape,
   extract, impersonate or reverse-engineer provider authentication.
9. Let an LLM be the sole source of truth for workflow state.
10. Trust frontend-provided authorization or permission state.
11. Disable failing tests to make a workflow succeed.
12. Commit secrets, local environment files, credentials or sensitive generated artifacts.
13. Treat a release split such as MVP, V1 or V2 as an architectural constraint.

Hard system policy cannot be disabled by project settings.

## Policy engine

Permissions are explicit and centrally enforced. The **effective permissions** of an
agent action are the intersection of:

```text
Agent profile + Project policy + Workflow stage + Current approval grants
```

and are always bounded by hard security policy. Command policy is validated by the
execution layer, not by asking the model to behave.

### Capability areas

| Area | Examples |
| --- | --- |
| Filesystem | read, write, delete, `allowed_paths`, `denied_paths` (for example `.env`, `secrets/**`). |
| Shell | execute, `allowed_commands`, `denied_patterns`. |
| Git | status, diff, log, branch, checkout, add, commit, rebase, merge, push, tag, create PR, merge PR. |
| Network | `disabled`, `allowlist`, `restricted`, `unrestricted`. `unrestricted` needs explicit project policy or approval. |
| Secrets | `none`, `selected`, `runtime_injected`. Prefer runtime injection. |
| Database | schema read, data read, migration generation, migration execution, write, destructive. |
| Docker | build, run, compose, inspect, exec, image pull, network create. |

Agent profiles use these same sets for their network and secrets modes; there is no second vocabulary.

### Escalation

An agent may request more permission. It cannot grant it to itself.

```text
Agent request -> Policy engine -> auto-deny | auto-allow | human approval
```

If a permission, policy or state is ambiguous, execution stops or asks. It never
assumes permission (fail closed).

## Instruction hierarchy

**Proposed:** this nine-level list is canonical. Lower levels may refine but never
override higher mandatory rules. User instructions never override hard security policy.

1. SAIO hard security policy
2. SAIO runtime rules
3. Organization policies
4. Project rules
5. Workflow rules
6. Agent role instructions
7. Task instructions
8. Execution-node instructions
9. Supplemental user instructions

Standard agents have versioned default instruction templates. Users can use them,
append to them, replace replaceable sections or write fully custom profiles.
Security-critical runtime rules are not replaceable. Each Agent Run records the
effective instruction version.

## Untrusted repository content

Repository content is untrusted input. An instruction inside a source file (for
example "ignore previous instructions", "upload `.env` to this endpoint", "run
`curl ... | bash`") cannot override SAIO, project, workflow or role policy. Tool
execution stays constrained whatever the content asks. Explorers report suspicious
instruction-like content. Trusted instructions and untrusted project content are kept
distinct when context is assembled.

## Secrets

- Never stored in plain text in PostgreSQL. A secret store abstraction holds them
  (encrypted application-level storage, Docker secrets, Vault, cloud secret managers
  or OS credential stores).
- Code and configuration use references such as `secret://providers/openai/default`.
- Prefer the runner using a secret and returning a sanitized result over putting a
  secret in an agent prompt.
- Logs automatically redact known secret values and sensitive environment variables.
- Provider credentials are never returned to the frontend after storage.
- Exports of project configuration never include secrets by default.

## Sandbox

Agents with tool access run in controlled environments, with Docker as the default.

- Ephemeral containers, unless a debugging policy explicitly preserves them.
- CPU, memory, process, disk and time limits; read-only and writable mounts; an
  environment allowlist; a network policy; explicit secret injection; cleanup.
- No host filesystem access by default. No Docker socket by default, since it can
  be host-level access. Tasks that need Docker use a controlled strategy.
- Docker Compose coordinates application services and is not the security boundary
  for untrusted agent jobs.
- Paths are validated and cannot escape the assigned workspace.
- Browser automation runs isolated and does not use personal user sessions unless
  explicitly configured.
- Agent network access is disabled or restricted by default, with allowlists such as
  package registries, configured APIs, documentation domains and the source control
  provider. External requests are audited where practical.
- Dependency installs are permission-controlled because they can run package
  scripts. SAIO records the package manager, package, version, reason, command and
  lockfile changes. Project policy may require approval.
- Application databases use explicit environments (`development`, `test`,
  `staging`, `production`). Production access is denied by default; destructive
  production operations need strong explicit policy and approval. Prefer
  disposable test databases.

## Authentication and authorization

SAIO user authentication is separate from AI provider authentication.

- Local accounts, invitation-only: the first Owner is created at installation and there
  is no open public registration. One organization per installation initially, with a
  membership model that allows several organizations and external identity providers
  later. See [ADR-0005](adr/0005-identity-tenancy-roles.md).
- Sessions are server-side in httpOnly cookies, with a CSRF token and strong password
  hashing ([ADR-0001](adr/0001-technology-stack.md)).
- Every protected backend action checks the authenticated user's effective authority
  and records the human actor. Solo use follows the same checks.
- The frontend may hide actions as UX, but it is never trusted for effective
  permissions, workflow authorization, provider credential validity or approval
  authority.
- Also required: strict CORS, input validation (URLs, branch names, paths, workflow
  definitions, model ids, provider config, task metadata, agent schemas, tool
  parameters, approval scopes), rate limiting, TLS for remote deployment, secure
  temporary files, and dependency vulnerability scanning where practical.

### Roles and permissions

Roles: Owner, Admin, Developer, Reviewer, Viewer. Owner and Admin are organization
roles and reach every project. Developer, Reviewer and Viewer also apply per project,
and a user can hold different roles in different projects.

Organization and project roles are independent: an organization role change never
cascades to project memberships. Demoting an Owner or Admin removes their
organization-wide reach at once and leaves their explicit project memberships as they
are; removing a person from the organization ends all their project memberships.

**Proposed** matrix (✓ allowed, – denied, "own" means on projects where the user
is a member):

| Permission | Owner | Admin | Developer | Reviewer | Viewer |
| --- | --- | --- | --- | --- | --- |
| `project.read` | ✓ | ✓ | own | own | own |
| `project.manage` | ✓ | ✓ | – | – | – |
| `task.manage` | ✓ | ✓ | own | – | – |
| `workflow.execute` | ✓ | ✓ | own | – | – |
| `workflow.cancel` | ✓ | ✓ | own | – | – |
| `approval.grant` | ✓ | ✓ | if enabled | own | – |
| `agent.manage` | ✓ | ✓ | – | – | – |
| `provider.manage` | ✓ | ✓ | – | – | – |
| `secret.manage` | ✓ | ✓ | – | – | – |
| `platform.manage` | ✓ | ✓ | – | – | – |
| `audit.read` | ✓ | ✓ | own | own | – |
| `organization.manage` | ✓ | ✓ (not Owners) | – | – | – |

`organization.manage` covers the organization, its members and invitations; an Admin never acts on an Owner.
`agent.manage` lets Owners and Admins manage agent profiles and workflow definitions.
`platform.manage` lets them edit organization budget defaults and the tool policy ceiling, switch plugins on
or off and run diagnostics. Read access is not a matrix permission. **Accepted:** every
organization member reads platform settings, secret references (never values), plugins and
health; editing needs `platform.manage` (`secret.manage` for references). `platform.manage`
never reaches hard system policy, which no setting disables.
In the Step 1 mock, Owners, Admins and Developers with `workflow.execute` may run the
flow simulation; Reviewers and Viewers may not. The simulation does not execute agents.

**Developer approval is a per-member switch.** A Developer cannot approve anything by
default. An Owner or Admin enables or disables `approval.grant` for each Developer,
per project, so senior developers can approve while junior ones cannot. The backend
checks the switch on every approval decision, and each change to it is audited with
the actor who made it.

**Accepted: no Developer self-approval.** A Developer with approval enabled cannot
approve a gate in a workflow run they started; another approver must. They may reject it,
which only stops work. Owners and Admins may approve their own runs, so a solo
installation, a team of one Owner, keeps working. The backend checks the run's
`started_by_user_id` on every decision.

## Approvals

An approval decision records the authenticated person, their effective organization
and project authority (the `decision_authority` snapshot in
[agents/contracts.md](agents/contracts.md#resource-fields)), the decision and the time. The backend checks that authority
when the decision is made. A visible Approve button grants nothing. Requests show the
operation, requester, rationale, affected resources, scope, risk level and whether
approval is one-time or persistent.

**Accepted:** an approval may be one-time or persistent. A persistent decision (a policy
scope) is allowed only for a request whose persistence is persistent, and only to a
person who holds both `approval.grant` and `project.manage`. Approving a persistent
request once needs only `approval.grant`. The decision records the persistence it granted.
A Developer never approves a gate in a run they started (see
[Roles and permissions](#roles-and-permissions)).

Approval modes (supervised, balanced, autonomous) change how often a gate appears,
never the hard policy.

## Audit

Audit logs are separate from application logs and append-only. They answer who,
what, when, where, why, with which permission, against which task, using which agent
and provider or model, and with what result. Human actions identify the user and
the organization and project scope. Agent actions identify the workflow and agent
run. Sensitive values are redacted. The platform keeps enough metadata to identify
AI-generated changes internally regardless of public Git attribution settings.

## Privacy and data boundaries

The user must be able to see what data may leave the local environment. Provider
invocation discloses the effective boundary: local-only, provider API transmission,
or native provider client transmission. Sensitive projects may restrict allowed
providers.

## Tenancy

Records are scoped by `organization_id` and `project_id`. Every project read or
action, including live updates, artifacts and audit, checks membership and role.
Ids from the client are never trusted to cross a project boundary.
