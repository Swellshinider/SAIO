# 0001. Technology stack

- Status: Superseded by [0008](0008-native-rust-desktop-app.md)
- Date: 2026-10-05

## Context

The product requires Angular and TypeScript, Python, PostgreSQL, Redis, Docker and
Git. Web framework, ORM, queue and UI foundation were open. We choose now so
contributors and AI assistants share one set of conventions.
Versions are pinned in lockfiles, not in docs.

## Decision

**Frontend** (`apps/web`, managed with `pnpm`):

- Angular with TypeScript, standalone components and signals.
- Transloco for i18n (`en`, `pt-BR`, `es`).
- Angular CDK for accessible behaviour, with our own SCSS design tokens. No full
  component suite, to avoid a visual lock-in.
- Vitest for unit tests and angular-eslint for linting.

**Backend** (`apps/api`, managed with `uv`):

- Python with FastAPI and Pydantic v2 for contracts.
- SQLAlchemy 2 (async) with Alembic migrations, and psycopg 3.
- redis-py for locks, pub/sub and rate-limit state.
- pytest, ruff and mypy.
- Job dispatch and events: see [ADR-0004](0004-postgres-authority-and-job-dispatch.md).
- Real-time: WebSocket, with REST resync after reconnect. (Server-Sent Events were
  the alternative; WebSocket was chosen for bidirectional control messages.)
- Authentication: server-side sessions in httpOnly cookies, a CSRF token, and argon2
  password hashing. See [ADR-0005](0005-identity-tenancy-roles.md).

**Tooling:** Task is the contributor command interface. Docker Compose runs
PostgreSQL and Redis for development and the full stack for integration and
single-server deployment.

## Consequences

- FastAPI and Pydantic give typed, async, OpenAPI-described contracts, which suits the
  step 2 contract work.
- No queue library is adopted; dispatch is built on PostgreSQL.
- Choices can be revised with a superseding ADR, ideally before step 3 begins.
