# 0003. Mock-first implementation order

- Status: Superseded by [0007](0007-local-solo-projects.md)
- Date: 2026-10-05

## Context

SAIO has a large surface: team administration, approvals, workflows, providers, audit,
and more. Backend contracts designed in the abstract risk not fitting what the UI needs.

## Decision

Build in four steps ordered by dependency. This is not a release taxonomy.

1. **Angular UI with typed local mocks.** Every user-facing area is navigable and
   exercises main interactions, role differences, and empty, loading, success and error
   states. Mocked actions are identifiable as simulations and never call live providers.
   Mock data sits behind a replaceable data-access interface.
2. **Contracts.** Review the complete mocked UI and agree versioned API, event,
   authorization and artifact contracts from its domain models.
3. **Backend.** Establish shared schemas, migration ownership and integration rules
   first. Then develop in parallel: identity and projects; tasks and source control;
   providers and agents; workflows and approvals; execution and artifacts. Integrate
   dependent paths in order and validate a simulated workflow end to end without paid
   provider calls.
4. **Real integrations.** Add provider and runner integrations behind the validated
   contracts. The scheduler supports many isolated agents, bounded by policy, resources,
   provider limits and budgets.

## Consequences

- Early feedback on the product shape before backend cost is spent.
- Mock models must stay close to the intended REST resources and events, or step 2 gets harder.
- The UI phase has no Docker or backend requirement.
