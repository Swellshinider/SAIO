# Local project prototype

## Intent

Let a solo developer explore two or more distinct workspaces and see what
project settings can be reused. This is an Angular prototype. Project changes
live in memory, and run activities and decisions are simulated.

## Workspace

- `/projects` is the launcher. It lists projects and opens the creation form.
  The workspace at `/projects/:projectId` contains Tasks, Runs and Settings.
  Unknown projects receive the project-not-found state.
- Tasks can be created and edited within the current project. A task moves
  to another status by dragging its card, or with the status control in its
  detail, which is the route on touch screens and with the keyboard. Runs show the
  project's workflow history and run details. Run controls and one-time
  approvals demonstrate the local operator's decisions. New runs record the
  project's cost and token limits at the time they start.
- Settings belong to the active project, including agents, workflow
  definitions, enabled providers, limits and tool policy. Project data is
  isolated in the mock by project identity. Testing a provider updates its
  status and diagnostic results together using a simulated response.
- The launcher and workspace identify the app as a simulation. Navigating
  among projects preserves changes in the current app session. Reloading
  resets project data to its fixtures.

## Creating a project from existing settings

1. Enter the new project's details and local path.
2. Optionally select a source project and choose agents, workflow definitions,
   enabled providers, limits and tool policy to copy. Selecting workflow
   definitions requires agents.
3. Create the project. The destination has a new project ID, the supplied path
   and independent setting values. Configuration IDs and their relationships
   remain scoped to the destination, where versions start over.

Unselected settings start with defaults. A missing source or invalid
combination returns a validation error without creating a partial project.
The source path, tasks, runs, approvals, artifacts, audit history, credentials,
credential references and diagnostics are excluded. A project path in the mock
is text presented to the operator. Creation performs no filesystem work.

## Acceptance criteria

- Opening each fixture workspace shows its own tasks, runs and settings.
  Navigating directly to another workspace and reloading an existing workspace
  resolves the project from its URL.
- Creating a project with defaults works. Copying selected settings preserves
  agent references in workflow definitions, skips all excluded data and
  produces independently editable settings.
- Task changes and simulated run decisions stay in the active project.
- All three catalogs cover the visible interface, and keyboard interactions
  use the existing Angular form and navigation patterns.

## Mock API

Components inject `SaioApi`, which exposes typed operations for projects,
settings, tasks and runs. Mock data and validation live under `core/mock/`.
Errors carry machine-readable codes and are translated at the UI boundary.
The [architecture](../architecture.md#api) describes how the boundary fits
future runtime work.
