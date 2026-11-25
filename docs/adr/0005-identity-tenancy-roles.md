# 0005. Identity, tenancy and roles

- Status: Superseded by [0007](0007-local-solo-projects.md)
- Date: 2026-10-05

## Context

SAIO serves one developer or a team. Approvals, audit and project access need real
human attribution from the start, and a solo install should not use a different code path.

## Decision

- Secure **local user accounts**, invitation-only. The first Owner is created during
  installation. There is no open registration.
- **One organization per installation** for now. Records carry `organization_id` and
  `project_id` so several organizations and external identity providers can be added
  later without replacing the membership model.
- Roles: **Owner, Admin, Developer, Reviewer, Viewer**, scoped to the organization and,
  where relevant, to a project. A user may hold different roles in different projects.
- A solo installation is a team of one using the same membership and checks.
- The backend derives the actor and effective access from the session and checks it on
  every protected action, including live updates, artifacts and audit reads. Client-sent
  role claims are ignored.
- User authentication is separate from AI provider authentication.
- Approval authority for Developers is not implied by the role. An Owner or Admin
  enables or disables `approval.grant` per Developer and per project, and changes are audited.
- The role-to-permission matrix is **proposed** in [security.md](../security.md#roles-and-permissions)
  and needs review.

## Consequences

- One authorization path for solo and team use.
- Multi-organization hosting is deferred but not blocked.
- The matrix must be settled before step 2 contracts are finalized.
