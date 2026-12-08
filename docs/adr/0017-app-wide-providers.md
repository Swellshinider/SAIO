# 0017. App-wide providers

- Status: Accepted
- Date: 2026-12-08

## Context

[ADR-0007](0007-local-solo-projects.md) gave every project its own enabled providers. The
providers are the native Claude Code and Codex clients, and the API providers SAIO never calls.
They belong to the machine and the operator, not to a repository: the client is installed once
and signed in once. Enabling and testing the same client again in every project is repeated work,
and a new project cannot run anything until it is done. Recovery profiles were already per user.

## Decision

- Store provider configuration (the enabled flag, and the client check result and version) in an
  app-level SQLite database, `<config_dir>/saio.db`, next to the other per-user state. The
  config directory is `SAIO_CONFIG_DIR`, else `%APPDATA%\SAIO` on Windows,
  `~/Library/Application Support/SAIO` on macOS and `$XDG_CONFIG_HOME/saio` elsewhere. Open it
  with the same `Store` type as a project database (`Store::open_app`, path from
  `project::app_db_path()`), so it has the same WAL mode, schema version and validation. A new
  project database gets no provider rows. If the app database cannot be opened, SAIO shows the
  error and the providers stay unavailable.
- Enable a provider once, for every project. A run or a thread reads the provider from the app
  database. The project database no longer decides whether a provider is enabled.
- Ignore the provider records already in a project's `.saio/saio.db`. They stay in place but
  nothing reads them, and there is no import. The operator enables a provider once in App Settings
  and every project sees it.
- Copy-from no longer has a Providers section, because there is nothing per project to copy.
- Agents, workflows, budget and tool limits stay per project. A project still decides what its
  agents may do.
- Move the recovery profile to the same level. Its home is per user and no longer chosen per
  project, so App Settings has nothing to compare it with. The rule that the client never runs in a
  project that holds its own recovery home, or inside one, is enforced only at run time
  (`recovery_profile::disjoint`), not in App Settings. A project that overlaps gets no recovery
  profile, and its runs use the client's ordinary fresh-start behavior.
- Keep the credential rule. SAIO never reads or stores provider credentials, and the client check
  only runs `<client> --version`.

## Consequences

- A new project can run as soon as the provider is enabled once.
- Losing the app database loses the enabled flags and check results, nothing else. The operator
  enables and tests again.
- Provider records left in old project databases are never read. They can be ignored or removed
  with the project data.
- Every SAIO process on the machine shares the app database, so the check result is a fact about
  the machine that any of them may refresh.
- This supersedes the per-project providers decision in [ADR-0007](0007-local-solo-projects.md).
  Everything else there still applies, including per-project agents, workflows, limits and tool
  policy.
