# AGENTS.md - Super AI Orchestrator (SAIO)

This document is intended for LLMs and AI-powered coding assistants that are contributing to the SAIO project. It provides guidelines and instructions for how to interact with the codebase, how to use subagents, and how to ensure that contributions are aligned with the project's goals.

This document should be updated whenever there are changes to the architecture, coding standards, or contribution guidelines. It is critical that all AI coding assistants read and understand this document before contributing to the project.

## Stack

TODO

## Commands

TODO

## Commits and PRs

- Every commit subject and PR title starts with `type(scope): summary`, using
  `feat`, `fix`, `docs`, `perf`, `security`, `ci`, `refactor`, `test`, or
  `chore` (for example `fix: keep chat pinned to newest message`).
- PRs are squash-merged and the title drives the release-note label, so an
  unprefixed title is misfiled under Maintenance.

## Where code goes

TODO

## Conventions

TODO

## Internationalization

- Backend errors are machine-readable codes, never translated strings.
- New user-facing text must use Transloco; run `task i18n:validate`.
- A new key is not done until **every** catalog has a real translation
  for it.

## SAIO Localization

We currently support 3 languages.
The frontend uses Transloco for internationalization. All user-facing text must be translatable, and new keys must be added to the translation catalogs. The backend error codes are machine-readable and never translated strings.

You MUST invoke subagents for localization tasks. This is useful to ensure context saving.

## After Implementations

After implementing something, make sure to update the relevant documentation, including the README, architecture, and API docs. Also, ensure that all new features are covered by tests and that the translation keys are validated.
