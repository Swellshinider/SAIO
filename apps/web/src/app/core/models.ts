// Domain models for the UI. Field names are snake_case on purpose: they mirror the
// REST resources in docs/architecture.md#api so step 2 can turn them into contracts
// without a mapping layer. Dates are ISO-8601 strings, as they arrive over JSON.

export type Role = 'owner' | 'admin' | 'developer' | 'reviewer' | 'viewer';
export type Iso8601 = string;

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
  role: Role;
  /** Per-member `approval.grant` switch for Developers (security.md#roles-and-permissions). */
  approval_grant_enabled: boolean;
}

/** A member as listed by GET /projects/{id}/members, with the name the UI shows. */
export interface ProjectMemberDetail extends ProjectMember {
  display_name: string;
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

export interface AgentProfile {
  id: string;
  role: string;
  version: number;
  enabled: boolean;
  model_policy: { strategy: string; provider: string; model: string; fallbacks: string[] };
  output_schema: string;
}

export type ProviderAuthMethod = 'API_KEY' | 'NATIVE_SUBSCRIPTION' | 'WORKLOAD_IDENTITY';
export type ProviderStatus =
  | 'configured'
  | 'authenticated'
  | 'available'
  | 'rate_limited'
  | 'unavailable'
  | 'misconfigured';

export interface Provider {
  id: string;
  name: string;
  auth_method: ProviderAuthMethod;
  status: ProviderStatus;
  /** A reference such as `secret://providers/openai/default`, never the secret. */
  secret_ref: string | null;
}

export interface WorkflowDefinition {
  id: string;
  name: string;
  version: number;
  node_types: string[];
}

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
}

export interface Artifact {
  id: string;
  task_id: string;
  workflow_run_id: string;
  agent_run_id: string;
  schema: string;
  created_at: Iso8601;
  content_hash: string;
}

export interface AuditEvent {
  id: string;
  organization_id: string;
  project_id: string | null;
  actor: { kind: 'user' | 'agent'; id: string };
  action: string;
  result: 'success' | 'denied' | 'failure';
  occurred_at: Iso8601;
}

/** Failure categories from architecture.md#failure-and-recovery plus API-level codes. */
export type ApiErrorCode =
  | 'PERMISSION_DENIED'
  | 'NOT_FOUND'
  | 'CONFLICT'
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
