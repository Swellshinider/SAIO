# Architecture decision records

An ADR records a decision with long-term impact: the context, the choice and its
consequences. Add one when a decision is hard to reverse or shapes several modules.
Do not edit an accepted ADR to change the decision; write a new one that supersedes it.

## Index

| ADR | Title | Status |
| --- | --- | --- |
| [0001](0001-technology-stack.md) | Technology stack | Accepted |
| [0002](0002-monorepo-layout.md) | Monorepo layout | Accepted |
| [0003](0003-mock-first-implementation-order.md) | Mock-first implementation order | Accepted |
| [0004](0004-postgres-authority-and-job-dispatch.md) | PostgreSQL authority and job dispatch | Accepted |
| [0005](0005-identity-tenancy-roles.md) | Identity, tenancy and roles | Accepted |
| [0006](0006-contract-source-of-truth.md) | Contract source of truth | Accepted |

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
