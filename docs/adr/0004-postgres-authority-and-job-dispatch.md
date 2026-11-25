# 0004. PostgreSQL authority and job dispatch

- Status: Superseded by [0007](0007-local-solo-projects.md)
- Date: 2026-10-05

## Context

Workflows must survive backend, worker and Redis restarts. Events must not be lost
between a database commit and publication. Any queue technology is acceptable as
long as event interfaces stay abstract and Redis is not the only source of truth.
Redis could have been the job queue; we deliberately keep that role in PostgreSQL.

## Decision

- **PostgreSQL is the durable source of truth** for workflow state, runs, approvals,
  artifacts metadata and audit.
- **Jobs are claimed from PostgreSQL** with `SELECT ... FOR UPDATE SKIP LOCKED`, so
  scheduling and state change share one transaction. Handlers are idempotent.
- **A transactional outbox** records events in the same transaction as the state
  change. A relay publishes them to Redis pub/sub for live updates.
- **Redis** is used for distributed locks, short-lived coordination, rate-limit
  state, cached provider metadata and WebSocket fan-out. Losing Redis loses no
  workflow state.
- After a reconnect, clients fetch authoritative state from the API; live events
  are a convenience.
- Event and job interfaces stay abstract so the transport can change later.

## Consequences

- No separate queue library or broker, and no dual-write gap.
- Throughput is bounded by PostgreSQL. Revisit with a dedicated queue only if
  measurements show a need.
- Unknown outcomes after a crash are marked `UNKNOWN` and reconciled, not assumed successful.
