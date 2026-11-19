import {
  AccountPatch,
  AgentProfile,
  AgentProfileInput,
  AgentProfilePatch,
  Approval,
  Artifact,
  ArtifactDetail,
  AuditEvent,
  AuditQuery,
  Invitation,
  InvitationInput,
  Model,
  HealthCheck,
  Notification,
  NotificationPage,
  NotificationPreference,
  NotificationQuery,
  NotificationReadChange,
  OrganizationMember,
  Page,
  PlatformSettings,
  PlatformSettingsPatch,
  Plugin,
  Project,
  Provider,
  ProviderPatch,
  ProjectInput,
  ProjectMemberDetail,
  Repository,
  Role,
  SecretReference,
  SecretReferenceInput,
  Session,
  Task,
  TaskInput,
  TaskPatch,
  User,
  WorkflowDefinition,
  WorkflowDefinitionInput,
  WorkflowRun,
  WorkflowRunCommand,
  WorkflowRunDetail,
} from './models';

export type ScenarioId =
  | 'solo'
  | 'team-admin'
  | 'team-developer-approver'
  | 'team-developer'
  | 'team-reviewer'
  | 'team-viewer'
  | 'empty'
  | 'loading'
  | 'error';

/** Present only when the implementation is a simulation. The real API reports `null`. */
export interface SimulationInfo {
  scenario: ScenarioId;
  scenarios: readonly ScenarioId[];
  /** Selects a scenario and reloads the app so every screen starts from it. */
  selectScenario(id: ScenarioId): void;
}

/**
 * The data-access boundary. Components depend on this class only. The real REST client
 * replaces the mock in `app.config.ts` without screen rewrites. Methods are added as
 * each area is built; resources map to docs/architecture.md#api.
 *
 * Failures reject with an `ApiError` (see models.ts).
 */
export abstract class SaioApi {
  /** `null` for a real backend; set for any simulated implementation. */
  abstract readonly simulation: SimulationInfo | null;

  /**
   * GET /session (actor, organization and project memberships). Read-only: it describes the actor for the UI and grants
   * nothing. Without a valid session every endpoint, this one included, answers UNAUTHENTICATED.
   */
  abstract getSession(): Promise<Session>;
  /** GET /organization/members. Everyone sees names and roles; addresses need `organization.manage`. */
  abstract listOrganizationMembers(): Promise<OrganizationMember[]>;
  /**
   * PATCH /organization/members/{user_id} with `{ role }`. Needs `organization.manage`. An Admin never acts on
   * an Owner or grants Owner (PERMISSION_DENIED); nobody changes their own role (CONFLICT).
   */
  abstract updateOrganizationMember(userId: string, role: Role): Promise<OrganizationMember>;
  /** DELETE /organization/members/{user_id}. Same rules as the role change; it also ends their project memberships. */
  abstract removeOrganizationMember(userId: string): Promise<void>;
  /** GET /organization/invitations. Needs `organization.manage`. */
  abstract listInvitations(): Promise<Invitation[]>;
  /**
   * POST /organization/invitations. Needs `organization.manage`. An invalid address answers VALIDATION_FAILED, a person
   * who is already a member or already invited answers CONFLICT, and only an Owner may invite an Owner.
   */
  abstract createInvitation(input: InvitationInput): Promise<Invitation>;
  /** DELETE /organization/invitations/{id}. Needs `organization.manage`. */
  abstract revokeInvitation(id: string): Promise<void>;
  /** PATCH /account. A person edits their own display name; a blank one answers VALIDATION_FAILED. */
  abstract updateAccount(patch: AccountPatch): Promise<User>;
  /** GET /agent-profiles. Visible to every member of the organization. */
  abstract listAgentProfiles(): Promise<AgentProfile[]>;
  /** GET /agent-profiles/{id}. */
  abstract getAgentProfile(id: string): Promise<AgentProfile>;
  /** POST /agent-profiles. Also used to duplicate a profile. Needs `agent.manage`. */
  abstract createAgentProfile(input: AgentProfileInput): Promise<AgentProfile>;
  /** PATCH /agent-profiles/{id}. Edits and enable/disable each create a new version. Needs `agent.manage`. */
  abstract updateAgentProfile(id: string, patch: AgentProfilePatch): Promise<AgentProfile>;
  /** GET /workflow-definitions. Visible to every member of the organization. */
  abstract listWorkflowDefinitions(): Promise<WorkflowDefinition[]>;
  /** GET /workflow-definitions/{id}. */
  abstract getWorkflowDefinition(id: string): Promise<WorkflowDefinition>;
  /** POST /workflow-definitions. Also used to duplicate a flow. Needs `agent.manage`. Rejects blocking validation errors with VALIDATION_FAILED. */
  abstract createWorkflowDefinition(input: WorkflowDefinitionInput): Promise<WorkflowDefinition>;
  /** PUT /workflow-definitions/{id}. Creates a new version. A template answers CONFLICT. Needs `agent.manage`. */
  abstract saveWorkflowDefinition(id: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition>;
  /** GET /providers. Visible to every member of the organization; secret values never leave the backend. */
  abstract listProviders(): Promise<Provider[]>;
  /** GET /providers/{id}. */
  abstract getProvider(id: string): Promise<Provider>;
  /** POST /providers/{id}/test. Runs the diagnostics again. Needs `provider.manage`. */
  abstract testProvider(id: string): Promise<Provider>;
  /** PATCH /providers/{id}. Enables or disables it, or points it at a new secret reference. Needs `provider.manage`. */
  abstract updateProvider(id: string, patch: ProviderPatch): Promise<Provider>;
  /** GET /models. The model registry across providers. */
  abstract listModels(): Promise<Model[]>;
  /** GET /projects, limited to what the actor can see. */
  abstract listProjects(): Promise<Project[]>;
  /** GET /projects/{id}. */
  abstract getProject(id: string): Promise<Project>;
  /** POST /projects. Needs `project.manage`. */
  abstract createProject(input: ProjectInput): Promise<Project>;
  /** GET /projects/{id}/members. */
  abstract listProjectMembers(projectId: string): Promise<ProjectMemberDetail[]>;
  /** PATCH /projects/{id}/members/{user_id} with `{ approval_grant_enabled }`. Developers only. */
  abstract setApprovalGrant(projectId: string, userId: string, enabled: boolean): Promise<ProjectMemberDetail>;
  /** GET /projects/{id}/repositories. */
  abstract listRepositories(projectId: string): Promise<Repository[]>;
  /** GET /tasks, limited to projects the actor can see. */
  abstract listTasks(): Promise<Task[]>;
  /** GET /tasks/{id}. */
  abstract getTask(id: string): Promise<Task>;
  /** POST /tasks. Creates a SAIO task; external tasks come from their source. */
  abstract createTask(input: TaskInput): Promise<Task>;
  /** PATCH /tasks/{id}. External tasks accept only `status`. */
  abstract updateTask(id: string, patch: TaskPatch): Promise<Task>;
  /** POST /tasks/{id}/sync. Refreshes an external task from its source. */
  abstract syncTask(id: string): Promise<Task>;
  /** POST /workflow-runs with `{ task_id }`. */
  abstract startWorkflowRun(taskId: string): Promise<WorkflowRun>;
  /** GET /approvals, limited to projects the actor can see. */
  abstract listApprovals(): Promise<Approval[]>;
  /**
   * POST /approvals/{id}/approve with `{ persistence }`. `persistent` grants the permission scope and needs a request that
   * asked for it plus `approval.grant` and `project.manage`; otherwise it answers PERMISSION_DENIED.
   */
  abstract approve(id: string, persistence?: 'one_time' | 'persistent'): Promise<Approval>;
  /** POST /approvals/{id}/reject. */
  abstract reject(id: string, reason: string | null): Promise<Approval>;
  /** GET /workflow-runs, limited to projects the actor can see. */
  abstract listWorkflowRuns(): Promise<WorkflowRun[]>;
  /** GET /workflow-runs/{id}: the run with its nodes, transitions, agent runs, events and failures. */
  abstract getWorkflowRun(id: string): Promise<WorkflowRunDetail>;
  /** GET /artifacts, every version, limited to projects the actor can see. Content is omitted. */
  abstract listArtifacts(): Promise<Artifact[]>;
  /** GET /artifacts/{id}: one version with its structured content and Markdown view. */
  abstract getArtifact(id: string): Promise<ArtifactDetail>;
  /**
   * GET /audit, newest first by (`occurred_at`, `id`), keyset-paged, limited to what the actor may read. Needs
   * `audit.read`: Owners and Admins read everything, Developers and Reviewers only their own projects, Viewers get
   * PERMISSION_DENIED. Filters apply after that scoping, so a project the actor cannot read gives an empty page.
   * A malformed cursor, or one reused with other filters, answers VALIDATION_FAILED.
   */
  abstract listAuditEvents(query?: AuditQuery): Promise<Page<AuditEvent>>;
  /**
   * GET /notifications, newest first by (`created_at`, `id`), keyset-paged. Always the actor's own: limited to projects
   * they can read, and organization-level alerts only for Owners and Admins. Kinds switched off in-app in the
   * preferences are not delivered. `unread_count` ignores the filters, so the shell badge needs no full list.
   */
  abstract listNotifications(query?: NotificationQuery): Promise<NotificationPage>;
  /**
   * POST /notifications/read with `{ ids, read }` (1 to 200 ids, all or nothing: an id that is not the actor's answers
   * NOT_FOUND) or `{ all: true, up_to }`, which marks read every own notification created at or before `up_to`.
   * Idempotent: marking read keeps the first `read_at`. Returns the notifications it touched.
   */
  abstract markNotifications(change: NotificationReadChange): Promise<Notification[]>;
  /** GET /account/notification-preferences: one entry per kind. */
  abstract getNotificationPreferences(): Promise<NotificationPreference[]>;
  /**
   * PUT /account/notification-preferences. A channel without an adapter set to true answers VALIDATION_FAILED.
   * It is audited as `account.notification_preferences_updated`.
   */
  abstract updateNotificationPreferences(preferences: NotificationPreference[]): Promise<NotificationPreference[]>;
  /** GET /platform/settings: organization budget defaults and tool policy. Visible to every member. */
  abstract getPlatformSettings(): Promise<PlatformSettings>;
  /**
   * PATCH /platform/settings with `budget` and/or `tool_policy`. Needs `platform.manage`. A non-positive limit, a
   * threshold outside 1 to 100, or a malformed host answers VALIDATION_FAILED.
   * Audited as `platform.settings_updated`. Hard system policy has no field here, so it cannot be changed.
   */
  abstract updatePlatformSettings(patch: PlatformSettingsPatch): Promise<PlatformSettings>;
  /** GET /secret-references. References only: a secret value is never part of any response. */
  abstract listSecretReferences(): Promise<SecretReference[]>;
  /**
   * POST /secret-references. Needs `secret.manage`. Anything that is not a `secret://` reference, including a pasted
   * key, answers VALIDATION_FAILED and is not stored; a reference that already exists answers CONFLICT.
   */
  abstract createSecretReference(input: SecretReferenceInput): Promise<SecretReference>;
  /** DELETE /secret-references/{id}. Needs `secret.manage`. A reference a provider still uses answers CONFLICT. */
  abstract deleteSecretReference(id: string): Promise<void>;
  /** GET /plugins. Visible to every member. */
  abstract listPlugins(): Promise<Plugin[]>;
  /** PATCH /plugins/{id} with `{ enabled }`. Needs `platform.manage`. A plugin without an adapter answers CONFLICT. */
  abstract setPluginEnabled(id: string, enabled: boolean): Promise<Plugin>;
  /** GET /platform/health: the last result per component. Visible to every member. */
  abstract listHealthChecks(): Promise<HealthCheck[]>;
  /** POST /platform/health/checks. Needs `platform.manage`. Scripted in the simulation: no service is probed. */
  abstract runHealthChecks(): Promise<HealthCheck[]>;
  /** POST /workflow-runs/{id}/pause|resume|cancel. */
  abstract controlWorkflowRun(id: string, command: WorkflowRunCommand): Promise<WorkflowRunDetail>;
}
