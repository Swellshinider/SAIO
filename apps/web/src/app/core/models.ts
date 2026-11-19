// Domain models for the UI. Field names are snake_case on purpose: they mirror the
// REST resources in docs/architecture.md#api so step 2 can turn them into contracts
// without a mapping layer. Dates are ISO-8601 strings, as they arrive over JSON.

export type Role = 'owner' | 'admin' | 'developer' | 'reviewer' | 'viewer';
export const ROLES: readonly Role[] = ['owner', 'admin', 'developer', 'reviewer', 'viewer'];
/** Roles a project membership can hold. Owner and Admin are organization roles that reach every project. */
export type ProjectRole = 'developer' | 'reviewer' | 'viewer';
export const PROJECT_ROLES: readonly ProjectRole[] = ['developer', 'reviewer', 'viewer'];
export type Iso8601 = string;

/** The `project_id` filter value that selects organization-level items (`project_id` null). */
export const ORGANIZATION = 'organization';

export interface Organization {
  id: string;
  name: string;
}

export interface User {
  id: string;
  organization_id: string;
  display_name: string;
  email: string;
  /** Organization-scoped role. */
  role: Role;
}

/** The authenticated actor. In the real app this comes from the backend session. */
export interface Session {
  user: User;
  organization: Organization;
  /** Project-scoped memberships. Owners and Admins reach every project. */
  memberships: ProjectMember[];
}

/** A person in the organization, as listed by GET /organization/members. */
export interface OrganizationMember {
  user_id: string;
  display_name: string;
  /** Only Owners and Admins (`organization.manage`) receive addresses; everyone else gets `null`. */
  email: string | null;
  /** Organization-scoped role. */
  role: Role;
  project_count: number;
  joined_at: Iso8601;
}

/** A pending invitation. Accounts are invitation-only (security.md#authentication-and-authorization). */
export interface Invitation {
  id: string;
  email: string;
  role: Role;
  /** Name of the person who invited, recorded at the time. */
  invited_by: string;
  created_at: Iso8601;
  expires_at: Iso8601;
}

export interface InvitationInput {
  email: string;
  role: Role;
}

/** The only account field a person edits: the email comes from the sign-in and the role from an Owner or Admin. */
export interface AccountPatch {
  display_name: string;
}

export interface Project {
  id: string;
  organization_id: string;
  name: string;
  description: string;
  repository_ids: string[];
  created_at: Iso8601;
}

export interface ProjectMember {
  project_id: string;
  user_id: string;
  /** Project-scoped role. */
  role: ProjectRole;
  /** Per-member `approval.grant` switch for Developers (security.md#roles-and-permissions). */
  approval_grant_enabled: boolean;
}

/**
 * A member as listed by GET /projects/{id}/members, with the name the UI shows. An Owner or Admin
 * reaches the project through the organization and has no project role (`role` null).
 */
export interface ProjectMemberDetail extends Omit<ProjectMember, 'role'> {
  display_name: string;
  role: ProjectRole | null;
  organization_role: Role;
}

/** Fields a person sets when creating a project. */
export interface ProjectInput {
  name: string;
  description: string;
}

export interface Repository {
  id: string;
  project_id: string;
  name: string;
  url: string;
  default_branch: string;
}

export type TaskStatus = 'open' | 'in_progress' | 'blocked' | 'done';
export const TASK_STATUSES: readonly TaskStatus[] = ['open', 'in_progress', 'blocked', 'done'];
export type Priority = 'low' | 'medium' | 'high' | 'critical';
export const PRIORITIES: readonly Priority[] = ['low', 'medium', 'high', 'critical'];

/** Tasks created in SAIO. Every other source is external and read-only here. */
export const SAIO_SOURCE = 'saio';
export const TASK_SOURCES: readonly string[] = [SAIO_SOURCE, 'github', 'gitlab', 'jira', 'linear', 'markdown'];

/** Normalized task (architecture.md#tasks-and-task-sources). */
export interface Task {
  id: string;
  external_id: string | null;
  source: string;
  project_id: string;
  title: string;
  description: string;
  acceptance_criteria: string[];
  priority: Priority;
  status: TaskStatus;
  labels: string[];
  dependencies: string[];
  blocked_by: string[];
  related_tasks: string[];
  attachments: string[];
  metadata: Record<string, unknown>;
  created_at: Iso8601;
  updated_at: Iso8601;
}

/** Fields a person sets when creating a SAIO task. */
export interface TaskInput {
  project_id: string;
  title: string;
  description: string;
  acceptance_criteria: string[];
  priority: Priority;
  labels: string[];
}

/** A partial update. Only `status` may change on an external task; the rest is owned by its source. */
export type TaskPatch = Partial<Omit<TaskInput, 'project_id'>> & { status?: TaskStatus };

/** Roles SAIO ships templates for (architecture.md#standard-roles). Custom roles are allowed. */
export const STANDARD_AGENT_ROLES: readonly string[] = [
  'manager',
  'orchestrator',
  'explorer',
  'context_synthesizer',
  'planner',
  'worker',
  'integrator',
  'test_agent',
  'reviewer',
  'review_synthesizer',
];

export const SECRETS_MODES = ['none', 'selected', 'runtime_injected'] as const;
export type SecretsMode = (typeof SECRETS_MODES)[number];

export interface AgentPermissions {
  filesystem: { read: boolean; write: boolean; delete: boolean; allowed_paths: string[] };
  shell: { execute: boolean };
  git: { read: boolean; commit: boolean; push: boolean };
  network: { mode: PolicyNetworkMode };
  secrets: { mode: SecretsMode };
}

export interface AgentLimits {
  max_turns: number;
  max_runtime_seconds: number;
  max_tool_calls: number;
  /** Most parallel instances a flow may run for this profile. 1 keeps the agent single. */
  max_instances: number;
}

export type AgentProfileChange = 'created' | 'edited' | 'enabled' | 'disabled';

export interface AgentProfileVersion {
  version: number;
  created_at: Iso8601;
  actor: string;
  change: AgentProfileChange;
}

/** A project-level change to a profile. Read-only in the UI for now. */
export interface AgentProjectOverride {
  project_id: string;
  /** What the project changes, as the backend describes it. */
  summary: string;
}

/** Reusable agent profile (architecture.md#agents). */
export interface AgentProfile {
  id: string;
  name: string;
  description: string;
  role: string;
  version: number;
  enabled: boolean;
  model_policy: { strategy: string; provider: string; model: string; fallbacks: string[] };
  instructions: { preset: string; custom: string | null };
  permissions: AgentPermissions;
  limits: AgentLimits;
  output_schema: string;
  updated_at: Iso8601;
  versions: AgentProfileVersion[];
  project_overrides: AgentProjectOverride[];
}

/** Fields a person sets when creating, duplicating or editing a profile. */
export type AgentProfileInput = Pick<
  AgentProfile,
  'name' | 'description' | 'role' | 'model_policy' | 'instructions' | 'permissions' | 'limits' | 'output_schema'
>;

/** A partial update. Saving content or toggling `enabled` each create a new version. */
export type AgentProfilePatch = Partial<AgentProfileInput> & { enabled?: boolean };

export type ProviderAuthMethod = 'API_KEY' | 'NATIVE_SUBSCRIPTION' | 'WORKLOAD_IDENTITY';
export const PROVIDER_AUTH_METHODS: readonly ProviderAuthMethod[] = ['API_KEY', 'NATIVE_SUBSCRIPTION', 'WORKLOAD_IDENTITY'];
export type ProviderStatus =
  | 'configured'
  | 'authenticated'
  | 'available'
  | 'rate_limited'
  | 'unavailable'
  | 'misconfigured';
export const PROVIDER_STATUSES: readonly ProviderStatus[] = [
  'configured',
  'authenticated',
  'available',
  'rate_limited',
  'unavailable',
  'misconfigured',
];

/** An API adapter, or a native client that owns its own sign-in (architecture.md#providers-and-models). */
export type ProviderKind = 'api' | 'native_client';
export type DiagnosticCheck = 'installed' | 'authenticated' | 'reachable' | 'quota_ok';
export type DiagnosticResult = 'pass' | 'fail' | 'not_applicable' | 'unknown';
export const DIAGNOSTIC_CHECKS: readonly DiagnosticCheck[] = ['installed', 'authenticated', 'reachable', 'quota_ok'];

export interface Provider {
  id: string;
  /** Matches `model_policy.provider` on agent profiles. */
  name: string;
  kind: ProviderKind;
  auth_method: ProviderAuthMethod;
  status: ProviderStatus;
  enabled: boolean;
  /** A reference such as `secret://providers/openai/default`, never the secret. `null` for native clients. */
  secret_ref: string | null;
  last_checked_at: Iso8601;
  diagnostics: Record<DiagnosticCheck, DiagnosticResult>;
}

/** What a person may change on a connection. The secret itself is never sent, only its reference. */
export interface ProviderPatch {
  enabled?: boolean;
  secret_ref?: string;
}

/** One entry of the model registry (architecture.md#providers-and-models). */
export interface Model {
  id: string;
  provider_id: string;
  provider_model_id: string;
  context_limit: number;
  capabilities: { tools: boolean; structured_output: boolean; images: boolean; reasoning: boolean };
  /** USD per million tokens. `null` when the provider does not report prices (native subscription). */
  pricing: { input_per_mtok: number; output_per_mtok: number } | null;
  /** Set when the provider has announced the model's retirement. */
  retires_at: Iso8601 | null;
  /** From the provider's model listing and connection status. Routing selects only `available` models. */
  availability: ModelAvailability;
}

export type ModelAvailability = 'available' | 'unavailable' | 'unknown';

export type FlowNodeKind =
  | 'agent'
  | 'human_approval'
  | 'test_pipeline'
  | 'orchestrator_decision'
  | 'integration'
  | 'source_control'
  | 'dynamic_fanout'
  | 'join';
export const FLOW_NODE_KINDS: readonly FlowNodeKind[] = [
  'agent',
  'human_approval',
  'test_pipeline',
  'orchestrator_decision',
  'integration',
  'source_control',
  'dynamic_fanout',
  'join',
];

/** How many instances of a node run: `max_instances` / `min_instances` / chosen per run / one per plan item. */
export type SpawnPolicy = 'fixed' | 'orchestrator' | 'per_plan_item' | 'conditional';
export const SPAWN_POLICIES: readonly SpawnPolicy[] = ['fixed', 'orchestrator', 'per_plan_item', 'conditional'];
export type FailureAction = 'retry' | 'block' | 'await_decision';
export const FAILURE_ACTIONS: readonly FailureAction[] = ['retry', 'block', 'await_decision'];
export type FlowMode = 'manual' | 'recommended' | 'automatic';
export const FLOW_MODES: readonly FlowMode[] = ['manual', 'recommended', 'automatic'];

/** Roles that stay read-only unless a node confirms an override (AGENTS.md rule 4). */
export const READ_ONLY_ROLES: readonly string[] = ['planner', 'explorer', 'reviewer'];
/** Most agents one organization lets run at the same time. A flow's own limit may be lower. */
export const ORG_CONCURRENCY_CAP = 8;

/** One step of an editable workflow definition. A node with `max_instances > 1` is a multiplied agent. */
export interface FlowNode {
  id: string;
  kind: FlowNodeKind;
  /** Required for `agent` nodes, `null` for every other kind. */
  profile_id: string | null;
  /** Forward edges: ids of the nodes this one waits for. Array order of `nodes` is the order inside a stage. */
  depends_on: string[];
  spawn: { policy: SpawnPolicy; min_instances: number; max_instances: number; concurrency_cap: number };
  timeout_seconds: number;
  on_failure: { action: FailureAction; max_retries: number };
  approval_required: boolean;
  /** The person confirmed that this read-only role may write (read-only roles only). */
  write_override: boolean;
  /** Kind-specific fields: approval gate (`approvers`, `expiry_hours`), test runner (`commands`), decision (`options`). */
  config: { approvers?: Role[]; expiry_hours?: number; commands?: string[]; options?: string[] };
}

/** A back edge that sends the run to an earlier node. Always bounded. */
export interface FlowReworkEdge {
  from: string;
  to: string;
  max_loops: number;
}

export interface FlowSettings {
  max_concurrency: number;
  budget_usd: number;
  /** 1 to 10. When reached, the run ends blocked or awaiting a decision (AGENTS.md rule 7). */
  max_rework_loops: number;
  mode: FlowMode;
  default_on_failure: FailureAction;
}

export interface WorkflowDefinitionVersion {
  version: number;
  created_at: Iso8601;
  actor: string;
}

/** An editable workflow definition: a flow of agent profiles and control steps (architecture.md#agents). */
export interface WorkflowDefinition {
  id: string;
  name: string;
  description: string;
  version: number;
  /** Templates are read-only. Duplicate one to edit it. */
  template: boolean;
  nodes: FlowNode[];
  rework_edges: FlowReworkEdge[];
  settings: FlowSettings;
  updated_at: Iso8601;
  versions: WorkflowDefinitionVersion[];
}

/** What a person edits: the flow without identity, version or history. */
export type WorkflowDefinitionInput = Pick<
  WorkflowDefinition,
  'name' | 'description' | 'nodes' | 'rework_edges' | 'settings'
>;

export type WorkflowState =
  | 'CREATED'
  | 'TRIAGED'
  | 'EXPLORING'
  | 'CONTEXT_READY'
  | 'PLANNING'
  | 'AWAITING_APPROVAL'
  | 'IMPLEMENTING'
  | 'INTEGRATING'
  | 'TESTING'
  | 'REVIEWING'
  | 'READY_FOR_PR'
  | 'PR_CREATED'
  | 'COMPLETED'
  | 'PAUSED'
  | 'BLOCKED'
  | 'REWORK_REQUIRED'
  | 'AWAITING_USER_DECISION'
  | 'FAILED'
  | 'CANCELLED'
  | 'ABORTED';

/** States a run never leaves. */
export const TERMINAL_STATES: readonly WorkflowState[] = ['COMPLETED', 'FAILED', 'CANCELLED', 'ABORTED'];

export interface WorkflowRun {
  id: string;
  organization_id: string;
  project_id: string;
  task_id: string;
  workflow_definition_id: string;
  workflow_definition_version: number;
  /** The person who started the run, `null` when the system did. Drives the no-self-approval rule. */
  started_by_user_id: string | null;
  state: WorkflowState;
  started_at: Iso8601;
  updated_at: Iso8601;
}

export type AgentRunStatus = 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';

/** How the context window of an agent run is spent, in tokens. */
export interface ContextBreakdown {
  system_instructions: number;
  repository_context: number;
  tool_results: number;
  conversation: number;
}

/** A count plus the most recent entries (not the full list). */
export interface ActivityList {
  count: number;
  recent: string[];
}

export interface AgentRunActivity {
  tool_calls: number;
  files_read: ActivityList;
  files_written: ActivityList;
  commands: ActivityList;
}

export interface AgentRunArtifact {
  schema: string;
  content_hash: string;
}

export type SandboxStatus = 'not_started' | 'active' | 'released' | 'not_required';

export interface AgentRunWorkspace {
  /** Isolated worktree. `null` when the agent needs no workspace. */
  path: string | null;
  sandbox_status: SandboxStatus;
  sandbox_mode: 'read-only' | 'read-write' | null;
}

/** One agent execution (architecture.md#observability). Created when a node starts. */
export interface AgentRun {
  id: string;
  workflow_run_id: string;
  /** The workflow node this run executes. */
  node_id: string;
  agent_profile_id: string;
  agent_profile_version: number;
  role: string;
  status: AgentRunStatus;
  provider: string;
  auth_method: ProviderAuthMethod;
  model: string;
  /** Model context window, in tokens. */
  context_window: number;
  /** Tokens currently in context. Equals the sum of `context_breakdown`. */
  context_used: number;
  context_breakdown: ContextBreakdown;
  /** Uncached input only. Cached reads are reported separately and are not counted here. */
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  /** `null` when the provider does not report cost (native subscription). Never an estimate. */
  cost_usd: number | null;
  /** Estimate shown before or during a run. `null` when no price data exists. */
  estimated_cost_usd: number | null;
  queued_at: Iso8601;
  started_at: Iso8601;
  /** `null` while the run is still going. */
  finished_at: Iso8601 | null;
  attempt: number;
  max_attempts: number;
  activity: AgentRunActivity;
  artifacts: AgentRunArtifact[];
  workspace: AgentRunWorkspace;
}

export type WorkflowNodeStatus = 'pending' | 'running' | 'waiting' | 'succeeded' | 'failed' | 'skipped';

/** One node of the run's DAG (architecture.md#workflow-engine). */
export interface WorkflowNode {
  id: string;
  node_type: string;
  role: string | null;
  /** What the node does. Backend data, not a UI string. */
  summary: string;
  depends_on: string[];
  status: WorkflowNodeStatus;
}

/** Recorded on every state change (architecture.md#states). */
export interface WorkflowTransition {
  previous_state: WorkflowState | null;
  new_state: WorkflowState;
  occurred_at: Iso8601;
  actor: { kind: 'user' | 'agent' | 'system'; id: string };
  reason: string | null;
  agent_run_id: string | null;
  /** The artifact version the transition produced or was decided on, `null` when none. */
  artifact_id: string | null;
  correlation_id: string;
}

export interface WorkflowEvent {
  id: string;
  /** Domain event name such as `WorkflowCreated` or `ApprovalRequested`. */
  type: string;
  occurred_at: Iso8601;
  agent_run_id: string | null;
}

export type FailureCategory =
  | 'PROVIDER_ERROR'
  | 'RATE_LIMITED'
  | 'AUTHENTICATION_ERROR'
  | 'MODEL_UNAVAILABLE'
  | 'INVALID_AGENT_OUTPUT'
  | 'POLICY_DENIED'
  | 'SANDBOX_FAILURE'
  | 'COMMAND_FAILURE'
  | 'TEST_FAILURE'
  | 'REVIEW_FAILURE'
  | 'MERGE_CONFLICT'
  | 'REPOSITORY_CHANGED'
  | 'TIMEOUT'
  | 'BUDGET_EXCEEDED'
  | 'USER_REJECTED'
  | 'DEPENDENCY_BLOCKED'
  | 'INTERNAL_ERROR';

/** architecture.md#failure-and-recovery. The summary is data from the backend, not a UI string. */
export interface WorkflowFailure {
  category: FailureCategory;
  summary: string;
  retryable: boolean;
  node_id: string;
  correlation_id: string;
}

export interface WorkflowRunDetail extends WorkflowRun {
  nodes: WorkflowNode[];
  transitions: WorkflowTransition[];
  agent_runs: AgentRun[];
  events: WorkflowEvent[];
  failures: WorkflowFailure[];
  budget: { max_cost_usd: number; max_total_tokens: number };
}

export type WorkflowRunCommand = 'pause' | 'resume' | 'cancel';

/** Gate points from architecture.md#approvals. */
export type ApprovalOperation =
  | 'implementation'
  | 'schema_migration'
  | 'file_deletion'
  | 'network_access'
  | 'dependency_install'
  | 'commit'
  | 'push'
  | 'pull_request'
  | 'merge'
  | 'deployment'
  | 'high_risk_command';

export type RiskLevel = 'low' | 'medium' | 'high' | 'critical';
export type ApprovalStatus = 'pending' | 'approved' | 'rejected';

export interface Approval {
  id: string;
  organization_id: string;
  project_id: string;
  workflow_run_id: string;
  operation: ApprovalOperation;
  requested_by_agent_run_id: string;
  requested_by_role: string;
  rationale: string;
  affected_resources: string[];
  permission_scope: string;
  risk_level: RiskLevel;
  /** One-time or persistent (policy scope) approval. */
  persistence: 'one_time' | 'persistent';
  status: ApprovalStatus;
  requested_at: Iso8601;
  /** Set when decided: the authenticated person, the decision time and the reason. */
  decided_by_user_id: string | null;
  decided_at: Iso8601 | null;
  decision_reason: string | null;
  /** What an approval granted: once, or as a policy scope. `null` until decided, and when rejected. */
  granted_persistence: 'one_time' | 'persistent' | null;
  /** Snapshot of the authority the decision relied on. `null` while pending; a later role change never rewrites it. */
  decision_authority: DecisionAuthority | null;
}

export interface DecisionAuthority {
  organization_role: Role;
  project_role: ProjectRole | null;
  /** `approval.grant`, plus `project.manage` for a persistent grant. */
  permissions: string[];
}

/** architecture.md#artifacts-and-contracts. Immutable once finalized: a correction is a new version in the same lineage. */
export interface Artifact {
  id: string;
  project_id: string;
  task_id: string;
  workflow_run_id: string;
  agent_run_id: string;
  /** Role of the generating agent. Backend data, not a UI string. */
  agent_role: string;
  schema: string;
  /** Groups every version of the same artifact. */
  lineage_id: string;
  version: number;
  created_at: Iso8601;
  content_hash: string;
  provenance: {
    /** Artifacts the generating agent read as input. */
    source_artifact_ids: string[];
    commit_sha: string | null;
  };
}

/** The list endpoint omits the content; the detail endpoint adds the structured and the Markdown view. */
export interface ArtifactDetail extends Artifact {
  /** The machine-read content, validated against `schema`. */
  content: Record<string, unknown>;
  markdown: string;
}

export type AuditResult = 'success' | 'denied' | 'failure';
export const AUDIT_RESULTS: readonly AuditResult[] = ['success', 'denied', 'failure'];
export type AuditActorKind = 'user' | 'agent' | 'system';
export const AUDIT_ACTOR_KINDS: readonly AuditActorKind[] = ['user', 'agent', 'system'];

/** security.md#audit: who, what, when, where, why, under which permission and with what result. Append-only. */
export interface AuditEvent {
  id: string;
  organization_id: string;
  /** `null` for an organization-level event: only Owners and Admins can read those. */
  project_id: string | null;
  /** `label` is the name recorded at the time, so the log still reads well after a rename. */
  actor: { kind: AuditActorKind; id: string; label: string };
  action: string;
  result: AuditResult;
  occurred_at: Iso8601;
  target: { kind: string; id: string; label: string } | null;
  /** The permission that was checked. `null` for a system action. */
  permission: string | null;
  reason: string | null;
  task_id: string | null;
  workflow_run_id: string | null;
  agent_run_id: string | null;
  model: string | null;
  correlation_id: string;
  /** Extra facts. A sensitive value is redacted by the backend: `value` is then `null`. */
  details: { key: string; value: string | null; redacted: boolean }[];
}

/** The triggers listed in architecture.md#notifications. */
export const NOTIFICATION_KINDS = [
  'approval_required',
  'workflow_blocked',
  'workflow_failed',
  'workflow_completed',
  'budget_threshold',
  'provider_auth_required',
  'merge_conflict',
  'pull_request_created',
] as const;
export type NotificationKind = (typeof NOTIFICATION_KINDS)[number];

/** `NotificationProvider` adapters. Only `in_app` exists in this phase; the rest arrive with their adapters. */
export const NOTIFICATION_CHANNELS = ['in_app', 'email', 'slack', 'discord', 'webhook', 'desktop'] as const;
export type NotificationChannel = (typeof NOTIFICATION_CHANNELS)[number];

/** A person's own notification. Never shared: each recipient has their own read state. */
export interface Notification {
  id: string;
  organization_id: string;
  /** `null` for an organization-level alert: only Owners and Admins receive those. */
  project_id: string | null;
  kind: NotificationKind;
  created_at: Iso8601;
  /** `null` while unread. */
  read_at: Iso8601 | null;
  title: string;
  description: string;
  /** What the notification is about, and where the UI sends the person who opens it. */
  target: { kind: 'approval' | 'workflow_run' | 'provider' | 'organization'; id: string; label: string };
}

/** Where one kind of notification is delivered. */
export interface NotificationPreference {
  kind: NotificationKind;
  channels: Record<NotificationChannel, boolean>;
}

/** What happens when a run reaches its warning threshold (architecture.md#budgets). */
export const BUDGET_ACTIONS = ['warn', 'pause_for_approval', 'stop'] as const;
export type BudgetAction = (typeof BUDGET_ACTIONS)[number];

/** Organization defaults a project or workflow may lower but never raise. */
export interface PlatformBudget {
  /** USD. Subscription clients report no cost, so this only bounds API-key usage. */
  max_cost_per_task: number;
  max_agent_runs: number;
  max_total_tokens: number;
  max_runtime_minutes: number;
  /** 1 to 100: the share of a limit at which `on_threshold` applies. */
  warning_threshold_percent: number;
  on_threshold: BudgetAction;
}

/** security.md#capability-areas: the network modes a policy can set. */
export const POLICY_NETWORK_MODES = ['disabled', 'allowlist', 'restricted', 'unrestricted'] as const;
export type PolicyNetworkMode = (typeof POLICY_NETWORK_MODES)[number];
export const ESCALATIONS = ['auto_deny', 'auto_allow', 'human_approval'] as const;
export type Escalation = (typeof ESCALATIONS)[number];

/** The organization ceiling. Project policy narrows it, and hard system policy is not configurable. */
export interface ToolPolicy {
  network_mode: PolicyNetworkMode;
  allowlist: string[];
  denied_paths: string[];
  denied_commands: string[];
  escalation_default: Escalation;
}

export interface PlatformSettings {
  budget: PlatformBudget;
  tool_policy: ToolPolicy;
}

export type PlatformSettingsPatch = Partial<PlatformSettings>;

export type SecretScope = 'organization' | 'project';
export type SecretResolveStatus = 'resolved' | 'unresolved' | 'misconfigured';

/** A `secret://` reference. The value never leaves the secret store, so there is no field for it. */
export interface SecretReference {
  id: string;
  reference: string;
  scope: SecretScope;
  /** Names of the providers that point at this reference. */
  used_by: string[];
  resolve_status: SecretResolveStatus;
  updated_at: Iso8601;
}

export interface SecretReferenceInput {
  reference: string;
  scope: SecretScope;
}

/** The extension points in architecture.md#extensibility. */
export const EXTENSION_POINTS = [
  'ProviderAdapter',
  'NativeClientAdapter',
  'TaskSource',
  'SourceControlProvider',
  'ArtifactStorage',
  'SandboxProvider',
  'ToolProvider',
  'NotificationProvider',
  'KnowledgeProvider',
  'WorkflowNodeType',
] as const;
export type ExtensionPoint = (typeof EXTENSION_POINTS)[number];

export interface Plugin {
  id: string;
  name: string;
  extension_point: ExtensionPoint;
  version: string;
  description: string;
  /** What it declared it needs. Installing a plugin grants nothing beyond this. */
  capabilities: string[];
  enabled: boolean;
  /** `false` while the adapter does not exist yet, so the plugin cannot be switched on. */
  has_adapter: boolean;
}

export type HealthStatus = 'healthy' | 'degraded' | 'unavailable' | 'unknown';
export const HEALTH_STATUSES: readonly HealthStatus[] = ['healthy', 'degraded', 'unavailable', 'unknown'];

/** One component from architecture.md#health. `checked_at` is `null` until a check has run. */
export interface HealthCheck {
  id: string;
  status: HealthStatus;
  checked_at: Iso8601 | null;
  detail: string;
}

/** Keyset page: `next_cursor` is `null` on the last page (contracts.md#paging-and-filters-audit-and-notifications). */
export interface Page<T> {
  items: T[];
  next_cursor: string | null;
}

export interface PageQuery {
  /** 1 to 200, default 50. */
  limit?: number;
  /** Opaque, bound to the filters it was issued with. */
  cursor?: string;
}

/** `project_id` may be `ORGANIZATION`. `q` is a case-insensitive substring over action, actor, target and id. */
export interface AuditQuery extends PageQuery {
  project_id?: string;
  actor_kind?: AuditActorKind;
  actor_id?: string;
  action?: string;
  result?: AuditResult;
  target_kind?: string;
  target_id?: string;
  task_id?: string;
  workflow_run_id?: string;
  correlation_id?: string;
  occurred_after?: Iso8601;
  occurred_before?: Iso8601;
  q?: string;
}

/** `project_id` may be `ORGANIZATION`. */
export interface NotificationQuery extends PageQuery {
  unread?: boolean;
  kind?: NotificationKind;
  project_id?: string;
}

/** `unread_count` is every unread notification the actor can read, ignoring the filters. */
export interface NotificationPage extends Page<Notification> {
  unread_count: number;
}

/** Either explicit ids (1 to 200, all or nothing) or every own notification created at or before `up_to`. */
export type NotificationReadChange = { ids: string[]; read: boolean } | { all: true; up_to: Iso8601 };

/** Failure categories from architecture.md#failure-and-recovery plus API-level codes. */
export type ApiErrorCode =
  | 'UNAUTHENTICATED'
  | 'PERMISSION_DENIED'
  | 'NOT_FOUND'
  | 'CONFLICT'
  | 'VALIDATION_FAILED'
  | 'INTERNAL_ERROR';

/** Machine-readable error. The UI translates `code`; the backend never sends prose. */
export interface ApiError {
  code: ApiErrorCode;
  correlation_id: string;
  retryable: boolean;
}

function isApiError(value: unknown): value is ApiError {
  return typeof value === 'object' && value !== null && 'code' in value && 'correlation_id' in value;
}

/** Extracts an ApiError, including one that a `resource()` wrapped as the `cause` of an Error. */
export function asApiError(value: unknown): ApiError | null {
  if (isApiError(value)) return value;
  const cause = (value as { cause?: unknown } | null)?.cause;
  return isApiError(cause) ? cause : null;
}
