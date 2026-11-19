# SAIO specification

Index of the feature specifications that agents and contributors work from. Each one
states current intent, accepted decisions, acceptance criteria and unresolved
questions. The design itself is in [architecture.md](../architecture.md), the rules in
[security.md](../security.md) and the reasoning in [adr/](../adr/README.md).

## Overall intent

SAIO is a multi-agent software engineering orchestration platform: a workflow engine
with an agent runtime, not a chain of hardcoded LLM calls. Agents reason, the
orchestration engine controls, policies restrict, artifacts communicate, runners
execute and humans authorize. It serves one developer or a team through the same
roles, attributed approvals and audit history.

## Current phase

Step 1 is closing: all 12 areas of the Angular UI are navigable on typed local mock
data, and a final review precedes Step 2. No backend exists and nothing runs real
agents. The four steps are ordered by dependency in
[ADR-0003](../adr/0003-mock-first-implementation-order.md).

## Feature specifications

| Spec | Step | Covers |
| --- | --- | --- |
| [mock-ui.md](mock-ui.md) | 1 | The mocked Angular UI: acceptance criteria and the mock API it exercises. |
| [contracts.md](contracts.md) | 2 | Versioned API, event, authorization and artifact contracts derived from the mocked UI. |

Steps 3 (backend) and 4 (real provider and runner integrations) get their own
specifications when they start.

## Open questions and proposed defaults

| # | Item | Status |
| --- | --- | --- |
| 1 | `AWAITING_USER_DECISION` added to the state list. | Proposed |
| 2 | Role-to-permission matrix ([security.md](../security.md#roles-and-permissions)). | Proposed |
| 3 | Instruction hierarchy: the nine-level list is canonical. | Proposed |
| 4 | Where shared contracts live: contract-first files in `contracts/` ([ADR-0006](../adr/0006-contract-source-of-truth.md)). | Accepted |
| 5 | Artifact storage default (local filesystem vs MinIO) for single-server deployment. | Open |
| 6 | Secret store implementation for the first backend (encrypted application storage assumed). | Open |
| 7 | Platform configuration (budget defaults, tool policy ceiling, plugins, diagnostics): everyone reads, Owners and Admins edit (`platform.manage`). | Accepted |

Feature-specific open questions are listed in each specification.
