import {
  ActivityList,
  AgentLimits,
  AgentPermissions,
  AgentProfile,
  AgentProfileVersion,
  AgentProjectOverride,
  AgentRun,
  AgentRunActivity,
  AgentRunArtifact,
  AgentRunStatus,
  Approval,
  ArtifactDetail,
  AuditEvent,
  ContextBreakdown,
  FlowNode,
  FlowSettings,
  Invitation,
  Iso8601,
  Model,
  Notification,
  NotificationPreference,
  Organization,
  OrganizationMember,
  Project,
  Provider,
  ProjectMember,
  ProjectRole,
  ProjectMemberDetail,
  ProviderAuthMethod,
  Repository,
  Role,
  SAIO_SOURCE,
  Session,
  Task,
  User,
  WorkflowFailure,
  WorkflowNode,
  WorkflowNodeStatus,
  WorkflowDefinition,
  WorkflowDefinitionVersion,
  WorkflowRunDetail,
  WorkflowState,
  WorkflowTransition,
} from '../models';
import { ScenarioId } from '../saio-api';
import { artifactsFor } from './artifacts';
import { auditFor } from './audit';
import { defaultPreferences, notificationsFor } from './notifications';
import { PlatformData, platformFor } from './platform';

// Fixtures for the simulated backend. Text inside records (project names, rationales)
// stands in for backend data and is intentionally not translated.

/** An organization member as stored: the address is masked and the project count derived when listed. */
export type OrganizationMemberRecord = Omit<OrganizationMember, 'email' | 'project_count'> & { email: string };

export interface ScenarioData {
  session: Session;
  /** Everyone in the organization. Project memberships are in `members`. */
  organizationMembers: OrganizationMemberRecord[];
  invitations: Invitation[];
  projects: Project[];
  /** Every member of every project, not only the actor's own memberships. */
  members: ProjectMemberDetail[];
  repositories: Repository[];
  approvals: Approval[];
  tasks: Task[];
  /** Full run records. The list endpoint returns only the summary fields. */
  runs: WorkflowRunDetail[];
  /** Organization-level agent profiles. */
  agents: AgentProfile[];
  /** Organization-level workflow definitions. */
  flows: WorkflowDefinition[];
  /** Organization-level provider connections. Names match `model_policy.provider` on the profiles. */
  providers: Provider[];
  /** The model registry across providers. */
  models: Model[];
  /** Every version of every artifact the runs produced, with content. */
  artifacts: ArtifactDetail[];
  /** The append-only audit log, newest first. */
  audit: AuditEvent[];
  /** The actor's own notifications, newest first. */
  notifications: Notification[];
  notificationPreferences: NotificationPreference[];
  /** Budget defaults, tool policy, secret references, plugins and health. */
  platform: PlatformData;
}

const TEAM_ORG: Organization = { id: 'org-acme', name: 'Acme Engineering' };
const SOLO_ORG: Organization = { id: 'org-solo', name: 'Personal workspace' };

function user(id: string, display_name: string, role: Role, organization_id: string): User {
  return { id, organization_id, display_name, email: `${id}@example.test`, role };
}

const USERS = {
  owner: user('u-owner', 'Olivia Owner', 'owner', TEAM_ORG.id),
  admin: user('u-admin', 'Adam Admin', 'admin', TEAM_ORG.id),
  seniorDev: user('u-senior', 'Dana Developer', 'developer', TEAM_ORG.id),
  juniorDev: user('u-junior', 'Jun Developer', 'developer', TEAM_ORG.id),
  reviewer: user('u-reviewer', 'Rita Reviewer', 'reviewer', TEAM_ORG.id),
  viewer: user('u-viewer', 'Victor Viewer', 'viewer', TEAM_ORG.id),
  solo: user('u-solo', 'Sam Solo', 'owner', SOLO_ORG.id),
};

function repository(project_id: string, name: string, path: string): Repository {
  return { id: `repo-${name}`, project_id, name, url: `https://git.example.test/${path}`, default_branch: 'main' };
}

const TEAM_REPOSITORIES: Repository[] = [
  repository('p-atlas', 'atlas-api', 'acme/atlas-api'),
  repository('p-atlas', 'atlas-sdk', 'acme/atlas-sdk'),
  repository('p-beacon', 'beacon-web', 'acme/beacon-web'),
  repository('p-cobalt', 'cobalt-infra', 'acme/cobalt-infra'),
];
const SOLO_REPOSITORIES: Repository[] = [repository('p-solo', 'side-project', 'sam/side-project')];

function project(id: string, name: string, description: string, org: Organization): Project {
  return {
    id,
    organization_id: org.id,
    name,
    description,
    repository_ids: [...TEAM_REPOSITORIES, ...SOLO_REPOSITORIES].filter((r) => r.project_id === id).map((r) => r.id),
    created_at: '2026-09-01T09:00:00Z',
  };
}

const TEAM_PROJECTS: Project[] = [
  project('p-atlas', 'Atlas API', 'Public REST API.', TEAM_ORG),
  project('p-beacon', 'Beacon Web', 'Customer web app.', TEAM_ORG),
  project('p-cobalt', 'Cobalt Infra', 'Deployment tooling.', TEAM_ORG),
];
const SOLO_PROJECTS: Project[] = [project('p-solo', 'Side project', 'My own repository.', SOLO_ORG)];

function member(
  user_id: string,
  project_id: string,
  role: ProjectRole,
  approval_grant_enabled = false,
): ProjectMember {
  return { user_id, project_id, role, approval_grant_enabled };
}

const MEMBERSHIPS: Record<string, ProjectMember[]> = {
  // Senior developer may approve in Atlas only; the switch is off in Beacon.
  [USERS.seniorDev.id]: [
    member(USERS.seniorDev.id, 'p-atlas', 'developer', true),
    member(USERS.seniorDev.id, 'p-beacon', 'developer', false),
  ],
  [USERS.juniorDev.id]: [
    member(USERS.juniorDev.id, 'p-atlas', 'developer'),
    member(USERS.juniorDev.id, 'p-beacon', 'developer'),
  ],
  [USERS.reviewer.id]: [member(USERS.reviewer.id, 'p-atlas', 'reviewer')],
  [USERS.viewer.id]: [
    member(USERS.viewer.id, 'p-atlas', 'viewer'),
    member(USERS.viewer.id, 'p-beacon', 'viewer'),
  ],
};

function detail(m: ProjectMember): ProjectMemberDetail {
  const known = Object.values(USERS).find((u) => u.id === m.user_id);
  return { ...m, display_name: known?.display_name ?? m.user_id, organization_role: known?.role ?? m.role };
}

/** An Owner or Admin reaches the project through the organization, so they hold no project role. */
function orgWide(u: User, project_id: string): ProjectMemberDetail {
  return {
    project_id,
    user_id: u.id,
    role: null,
    approval_grant_enabled: false,
    display_name: u.display_name,
    organization_role: u.role,
  };
}

// Owners and Admins reach every project, so they are listed on each one.
const TEAM_MEMBERS: ProjectMemberDetail[] = [
  ...TEAM_PROJECTS.flatMap((p) => [USERS.owner, USERS.admin].map((u) => orgWide(u, p.id))),
  ...Object.values(MEMBERSHIPS).flat().map(detail),
];
const SOLO_MEMBERS: ProjectMemberDetail[] = [orgWide(USERS.solo, 'p-solo')];

function orgMember(u: User, joined_at: Iso8601): OrganizationMemberRecord {
  return { user_id: u.id, display_name: u.display_name, email: u.email, role: u.role, joined_at };
}

const TEAM_ORG_MEMBERS: OrganizationMemberRecord[] = [
  orgMember(USERS.owner, '2025-01-14T10:00:00Z'),
  orgMember(USERS.admin, '2025-02-03T09:30:00Z'),
  orgMember(USERS.seniorDev, '2025-03-18T14:10:00Z'),
  orgMember(USERS.juniorDev, '2025-06-09T08:45:00Z'),
  orgMember(USERS.reviewer, '2025-09-22T11:20:00Z'),
  orgMember(USERS.viewer, '2026-02-11T16:05:00Z'),
];
const SOLO_ORG_MEMBERS: OrganizationMemberRecord[] = [orgMember(USERS.solo, '2026-09-01T09:00:00Z')];

/** Invitations are relative to now, so a seed never turns into an expired one while the app is open. */
function invitation(email: string, role: Role, invited_by: User, ageDays: number): Invitation {
  const day = 86_400_000;
  const created = Date.now() - ageDays * day;
  return {
    id: `inv-${email.split('@')[0]}`,
    email,
    role,
    invited_by: invited_by.display_name,
    created_at: new Date(created).toISOString(),
    expires_at: new Date(created + 7 * day).toISOString(),
  };
}

function teamInvitations(): Invitation[] {
  return [
    invitation('grace@example.test', 'developer', USERS.owner, 1),
    invitation('sam.ops@example.test', 'reviewer', USERS.admin, 4),
    invitation('lee@partner.example', 'viewer', USERS.admin, 5),
  ];
}

type ApprovalSeed = Pick<
  Approval,
  | 'id'
  | 'project_id'
  | 'workflow_run_id'
  | 'operation'
  | 'requested_by_role'
  | 'rationale'
  | 'affected_resources'
  | 'permission_scope'
  | 'risk_level'
  | 'persistence'
> &
  Partial<Approval>;

function approval(org: Organization, seed: ApprovalSeed, minute: number): Approval {
  return {
    organization_id: org.id,
    requested_by_agent_run_id: `ar-${seed.workflow_run_id}-${seed.requested_by_role}`,
    status: 'pending',
    requested_at: `2026-10-05T09:${String(minute).padStart(2, '0')}:00Z`,
    decided_by_user_id: null,
    decided_at: null,
    decision_reason: null,
    granted_persistence: null,
    decision_authority: null,
    ...seed,
  };
}

const STARTED = '2026-10-05T08:30:00Z';

/** The default software-change workflow (architecture.md#workflow-engine), as a DAG. */
const NODES: Omit<WorkflowNode, 'status'>[] = [
  { id: 'triage', node_type: 'agent', role: 'manager', depends_on: [],
    summary: 'Classifies the task and chooses a workflow path.' },
  { id: 'orchestrate', node_type: 'orchestrator_decision', role: 'orchestrator', depends_on: ['triage'],
    summary: 'Decides to fan out into parallel API and UI exploration.' },
  { id: 'explore_api', node_type: 'agent', role: 'explorer', depends_on: ['orchestrate'],
    summary: 'Maps the order endpoints, auth middleware and OpenAPI contract.' },
  { id: 'explore_ui', node_type: 'agent', role: 'explorer', depends_on: ['orchestrate'],
    summary: 'Maps the orders table, data hooks and i18n catalog in the web app.' },
  { id: 'context', node_type: 'agent', role: 'synthesizer', depends_on: ['explore_api', 'explore_ui'],
    summary: 'Merges both exploration reports into one context bundle.' },
  { id: 'plan', node_type: 'agent', role: 'planner', depends_on: ['context'],
    summary: 'Writes the implementation plan and splits it into two disjoint work items.' },
  { id: 'approve_plan', node_type: 'human_approval', role: null, depends_on: ['plan'],
    summary: 'A person reviews the plan before any code is written.' },
  { id: 'worker_a', node_type: 'agent', role: 'worker', depends_on: ['approve_plan'],
    summary: 'Implements the order endpoint changes and API tests.' },
  { id: 'worker_b', node_type: 'agent', role: 'worker', depends_on: ['approve_plan'],
    summary: 'Implements the orders table and data hook changes in the web app.' },
  { id: 'integrate', node_type: 'integration', role: 'integrator', depends_on: ['worker_a', 'worker_b'],
    summary: 'Merges both worker branches and resolves conflicts.' },
  { id: 'tests', node_type: 'test_pipeline', role: null, depends_on: ['integrate'],
    summary: 'Runs unit tests, lint and type checks. Deterministic, no agent.' },
  { id: 'review', node_type: 'review_pipeline', role: null, depends_on: ['tests'],
    summary: 'Independent reviewers check the integrated change.' },
  { id: 'pull_request', node_type: 'source_control', role: null, depends_on: ['review'],
    summary: 'Opens a pull request for the integrated branch.' },
];

const NO_ACTIVITY: ActivityList = { count: 0, recent: [] };

/** What each agent node runs on and has done. Context used is the sum of `breakdown`. */
interface AgentSeed {
  provider: string;
  model: string;
  auth_method: ProviderAuthMethod;
  profile: string;
  profile_version: number;
  context_window: number;
  breakdown: ContextBreakdown;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  /** `null` for native subscription clients, which report no cost. */
  cost_usd: number | null;
  estimated_cost_usd: number | null;
  attempt?: number;
  activity: AgentRunActivity;
  artifacts: AgentRunArtifact[];
  /** Isolated worktree, when the agent needs one. */
  workspace: { mode: 'read-only' | 'read-write' } | null;
}

const SUBSCRIPTION = { provider: 'Claude Code (subscription)', auth_method: 'NATIVE_SUBSCRIPTION' } as const;
const ANTHROPIC = { provider: 'Anthropic API', auth_method: 'API_KEY' } as const;
const OPENAI = { provider: 'OpenAI API', auth_method: 'API_KEY' } as const;

const bd = (
  system_instructions: number,
  repository_context: number,
  tool_results: number,
  conversation: number,
): ContextBreakdown => ({ system_instructions, repository_context, tool_results, conversation });

const list = (count: number, ...recent: string[]): ActivityList => ({ count, recent });

const AGENTS: Record<string, AgentSeed> = {
  triage: {
    ...SUBSCRIPTION, model: 'claude-sonnet', profile: 'manager-triage', profile_version: 4,
    context_window: 200_000, breakdown: bd(6_200, 9_800, 14_100, 8_300),
    input_tokens: 18_300, output_tokens: 2_900, cached_tokens: 31_000, cost_usd: null, estimated_cost_usd: null,
    activity: {
      tool_calls: 14, files_read: list(9, 'README.md', 'docs/architecture.md', 'src/api/routes/index.ts'),
      files_written: NO_ACTIVITY, commands: list(3, 'git log --oneline -n 20', 'git status --short'),
    },
    artifacts: [{ schema: 'triage_report.v1', content_hash: 'sha256:4c1e9a07d2b8' }], workspace: null,
  },
  orchestrate: {
    ...OPENAI, model: 'gpt-mini', profile: 'orchestrator-core', profile_version: 2,
    context_window: 1_000_000, breakdown: bd(4_100, 22_800, 9_300, 25_000),
    input_tokens: 24_500, output_tokens: 1_800, cached_tokens: 40_000, cost_usd: 0.04, estimated_cost_usd: 0.05,
    activity: {
      tool_calls: 3, files_read: list(2, 'artifacts/triage/triage_report.json', 'wf/wf-software-change.v3.yaml'),
      files_written: NO_ACTIVITY, commands: NO_ACTIVITY,
    },
    artifacts: [{ schema: 'orchestrator_decision.v1', content_hash: 'sha256:a03f5e61c9d7' }], workspace: null,
  },
  explore_api: {
    ...SUBSCRIPTION, model: 'claude-sonnet', profile: 'explorer-readonly', profile_version: 6,
    context_window: 200_000, breakdown: bd(5_900, 61_400, 38_700, 12_300),
    input_tokens: 96_800, output_tokens: 8_600, cached_tokens: 198_000, cost_usd: null, estimated_cost_usd: null,
    activity: {
      tool_calls: 63,
      files_read: list(41, 'src/api/routes/orders.ts', 'src/api/middleware/auth.ts', 'openapi/atlas.yaml', 'src/api/schemas/order.ts'),
      files_written: NO_ACTIVITY,
      commands: list(12, 'rg "OrderService" src/api', 'pnpm tsc --noEmit -p apps/api', 'git ls-files src/api | wc -l'),
    },
    artifacts: [{ schema: 'exploration_report.v1', content_hash: 'sha256:19d8b4c7e02a' }], workspace: { mode: 'read-only' },
  },
  explore_ui: {
    ...SUBSCRIPTION, model: 'claude-sonnet', profile: 'explorer-readonly', profile_version: 6,
    context_window: 200_000, breakdown: bd(5_900, 48_300, 36_500, 13_500),
    input_tokens: 81_400, output_tokens: 7_100, cached_tokens: 171_000, cost_usd: null, estimated_cost_usd: null,
    activity: {
      tool_calls: 52,
      files_read: list(37, 'apps/web/src/orders/OrderTable.tsx', 'apps/web/src/orders/useOrders.ts', 'apps/web/src/api/client.ts', 'apps/web/src/i18n/en.json'),
      files_written: NO_ACTIVITY,
      commands: list(9, 'rg "useOrders" apps/web/src', 'pnpm --filter web lint --max-warnings 0'),
    },
    artifacts: [{ schema: 'exploration_report.v1', content_hash: 'sha256:6be20f9a41c3' }], workspace: { mode: 'read-only' },
  },
  context: {
    ...ANTHROPIC, model: 'claude-opus', profile: 'synthesizer-context', profile_version: 3,
    context_window: 200_000, breakdown: bd(7_200, 18_400, 6_900, 64_000),
    input_tokens: 71_900, output_tokens: 9_800, cached_tokens: 52_000, cost_usd: 1.84, estimated_cost_usd: 1.9,
    activity: {
      tool_calls: 11,
      files_read: list(6, 'artifacts/explore_api/exploration_report.json', 'artifacts/explore_ui/exploration_report.json'),
      files_written: list(1, 'artifacts/context/context_bundle.json'),
      commands: list(2, 'node scripts/validate-artifact.js context_bundle.v1'),
    },
    artifacts: [{ schema: 'context_bundle.v1', content_hash: 'sha256:e47c1d98b05f' }], workspace: null,
  },
  plan: {
    ...ANTHROPIC, model: 'claude-opus', profile: 'planner-structured', profile_version: 5,
    context_window: 200_000, breakdown: bd(8_100, 41_600, 22_700, 97_400),
    input_tokens: 142_600, output_tokens: 18_900, cached_tokens: 244_000, cost_usd: 5.71, estimated_cost_usd: 5.2,
    attempt: 2,
    activity: {
      tool_calls: 19,
      files_read: list(12, 'artifacts/context/context_bundle.json', 'apps/api/src/routes/orders.ts', 'apps/web/src/orders/OrderTable.tsx'),
      files_written: list(2, 'artifacts/plan/plan.md', 'artifacts/plan/plan.json'),
      commands: list(4, 'node scripts/validate-artifact.js implementation_plan.v1'),
    },
    artifacts: [{ schema: 'implementation_plan.v1', content_hash: 'sha256:d2f60a8e17b4' }], workspace: null,
  },
  worker_a: {
    ...SUBSCRIPTION, model: 'claude-opus', profile: 'worker-impl', profile_version: 7,
    context_window: 200_000, breakdown: bd(7_400, 52_900, 61_700, 26_600),
    input_tokens: 203_700, output_tokens: 31_300, cached_tokens: 366_000, cost_usd: null, estimated_cost_usd: null,
    activity: {
      tool_calls: 118,
      files_read: list(64, 'apps/api/src/routes/orders.ts', 'apps/api/src/schemas/order.ts', 'apps/api/test/orders.spec.ts', 'openapi/atlas.yaml'),
      files_written: list(14, 'apps/api/src/routes/orders.ts', 'apps/api/src/schemas/order.ts', 'apps/api/src/services/order-service.ts', 'apps/api/test/orders.spec.ts'),
      commands: list(27, 'pnpm --filter api test -- orders', 'pnpm --filter api tsc --noEmit', 'git diff --stat'),
    },
    artifacts: [], workspace: { mode: 'read-write' },
  },
  worker_b: {
    ...OPENAI, model: 'gpt-mini', profile: 'worker-impl-gpt', profile_version: 2,
    context_window: 1_000_000, breakdown: bd(5_000, 96_300, 78_800, 32_300),
    input_tokens: 159_200, output_tokens: 22_800, cached_tokens: 150_000, cost_usd: 1.27, estimated_cost_usd: 3.4,
    activity: {
      tool_calls: 93,
      files_read: list(51, 'apps/web/src/orders/OrderTable.tsx', 'apps/web/src/orders/useOrders.ts', 'apps/web/src/api/client.ts'),
      files_written: list(9, 'apps/web/src/orders/OrderTable.tsx', 'apps/web/src/orders/useOrders.ts', 'apps/web/src/orders/OrderTable.test.tsx', 'apps/web/src/i18n/en.json'),
      commands: list(19, 'pnpm --filter web test -- OrderTable', 'pnpm --filter web lint', 'git diff --stat'),
    },
    artifacts: [], workspace: { mode: 'read-write' },
  },
  integrate: {
    ...ANTHROPIC, model: 'claude-opus', profile: 'integrator-merge', profile_version: 3,
    context_window: 200_000, breakdown: bd(6_800, 31_200, 24_400, 18_900),
    input_tokens: 64_300, output_tokens: 7_200, cached_tokens: 88_000, cost_usd: 1.62, estimated_cost_usd: 2.1,
    activity: {
      tool_calls: 22, files_read: list(18, 'apps/api/src/routes/orders.ts', 'apps/web/src/orders/OrderTable.tsx'),
      files_written: list(3, 'apps/web/src/orders/useOrders.ts'),
      commands: list(8, 'git merge --no-ff worker_a', 'git merge --no-ff worker_b', 'git diff --stat'),
    },
    artifacts: [{ schema: 'integration_report.v1', content_hash: 'sha256:7c20d1b9e4a6' }], workspace: { mode: 'read-write' },
  },
};

/** States on the happy path, in order. Every other state branches off one of them. */
const PATH: WorkflowState[] = [
  'CREATED', 'TRIAGED', 'EXPLORING', 'CONTEXT_READY', 'PLANNING', 'AWAITING_APPROVAL',
  'IMPLEMENTING', 'INTEGRATING', 'TESTING', 'REVIEWING', 'READY_FOR_PR', 'PR_CREATED', 'COMPLETED',
];

/** Nodes that are active while a run sits in an on-path state. COMPLETED has none. */
const ACTIVE: Partial<Record<WorkflowState, Record<string, WorkflowNodeStatus>>> = {
  CREATED: { triage: 'running' },
  TRIAGED: { orchestrate: 'running' },
  EXPLORING: { explore_api: 'running', explore_ui: 'running' },
  CONTEXT_READY: { context: 'running' },
  PLANNING: { plan: 'running' },
  AWAITING_APPROVAL: { approve_plan: 'waiting' },
  IMPLEMENTING: { worker_a: 'running', worker_b: 'running' },
  INTEGRATING: { integrate: 'running' },
  TESTING: { tests: 'running' },
  REVIEWING: { review: 'running' },
  READY_FOR_PR: { pull_request: 'running' },
  PR_CREATED: { pull_request: 'running' },
};

/** What an off-path state does to the nodes that were active when the run left the path. */
const OVERRIDE: Partial<Record<WorkflowState, WorkflowNodeStatus>> = {
  PAUSED: 'waiting',
  BLOCKED: 'waiting',
  AWAITING_USER_DECISION: 'waiting',
  FAILED: 'failed',
  CANCELLED: 'skipped',
};

/** A node that has not started has no agent run. A waiting node's run is still in progress. */
const AGENT_RUN_STATUS: Partial<Record<WorkflowNodeStatus, AgentRunStatus>> = {
  succeeded: 'succeeded',
  running: 'running',
  waiting: 'running',
  failed: 'failed',
  skipped: 'cancelled',
};

const EVENT_TYPES: Partial<Record<WorkflowState, string>> = {
  CREATED: 'WorkflowCreated',
  AWAITING_APPROVAL: 'ApprovalRequested',
  PR_CREATED: 'PullRequestCreated',
  COMPLETED: 'WorkflowCompleted',
  PAUSED: 'WorkflowPaused',
  BLOCKED: 'WorkflowBlocked',
  FAILED: 'WorkflowFailed',
  CANCELLED: 'WorkflowCancelled',
};

export function eventType(state: WorkflowState): string {
  return EVENT_TYPES[state] ?? 'WorkflowStateChanged';
}

interface RunOptions {
  /** The on-path state a PAUSED, BLOCKED, AWAITING_USER_DECISION, FAILED or CANCELLED run left. */
  from?: WorkflowState;
  reason?: string;
  failure?: Omit<WorkflowFailure, 'correlation_id'>;
  /** Who started the run: a user id, or `null` when the system did. Defaults to the organization's owner. */
  started_by?: string | null;
}

/** The artifact a transition into each state produced, when the run has it (architecture.md#states). */
const TRANSITION_ARTIFACT: Partial<Record<WorkflowState, { node: string; schema: string }>> = {
  TRIAGED: { node: 'triage', schema: 'triage_report.v1' },
  EXPLORING: { node: 'orchestrate', schema: 'orchestrator_decision.v1' },
  AWAITING_APPROVAL: { node: 'plan', schema: 'implementation_plan.v1' },
  TESTING: { node: 'integrate', schema: 'integration_report.v1' },
};

export function run(
  org: Organization,
  id: string,
  project_id: string,
  state: WorkflowState,
  options: RunOptions = {},
): WorkflowRunDetail {
  const onPath = options.from ?? state;
  const steps = PATH.slice(0, PATH.indexOf(onPath) + 1);
  if (options.from) steps.push(state);
  const at = (i: number) =>
    new Date(Date.parse(STARTED) + i * 180_000).toISOString().replace('.000Z', 'Z');
  const owner = org.id === SOLO_ORG.id ? USERS.solo.id : USERS.owner.id;
  const starter = options.started_by === undefined ? owner : options.started_by;

  const transitions: WorkflowTransition[] = steps.map((new_state, i) => {
    const byUser = starter !== null && (i === 0 || new_state === 'PAUSED');
    return {
      previous_state: steps[i - 1] ?? null,
      new_state,
      occurred_at: at(i),
      actor: byUser ? { kind: 'user', id: starter } : { kind: 'system', id: 'workflow-engine' },
      reason: i === steps.length - 1 ? (options.reason ?? null) : null,
      agent_run_id: null,
      artifact_id: null,
      correlation_id: `corr-${id}-${i}`,
    };
  });

  const active = ACTIVE[onPath] ?? {};
  const first = Math.min(NODES.length, ...Object.keys(active).map((n) => NODES.findIndex((x) => x.id === n)));
  const nodes: WorkflowNode[] = NODES.map((node, i) => ({
    ...node,
    depends_on: [...node.depends_on],
    status: active[node.id]
      ? (OVERRIDE[state] ?? active[node.id])
      : i < first
        ? 'succeeded'
        : 'pending',
  }));

  const agent_runs: AgentRun[] = nodes.flatMap((node, i) => {
    const status = AGENT_RUN_STATUS[node.status];
    const seed = AGENTS[node.id];
    if (!node.role || !status || !seed) return [];
    const started = Date.parse(at(i)) + 2_000;
    const iso = (ms: number) => new Date(ms).toISOString().replace('.000Z', 'Z');
    const finished =
      status === 'running' ? null : status === 'cancelled' ? at(steps.length - 1) : iso(started + 150_000);
    return [
      {
        id: `ar-${id}-${node.id}`,
        workflow_run_id: id,
        node_id: node.id,
        agent_profile_id: seed.profile,
        agent_profile_version: seed.profile_version,
        role: node.role,
        status,
        provider: seed.provider,
        auth_method: seed.auth_method,
        model: seed.model,
        context_window: seed.context_window,
        context_used: Object.values(seed.breakdown).reduce((sum, n) => sum + n, 0),
        context_breakdown: { ...seed.breakdown },
        input_tokens: seed.input_tokens,
        output_tokens: seed.output_tokens,
        cached_tokens: seed.cached_tokens,
        cost_usd: seed.cost_usd,
        estimated_cost_usd: seed.estimated_cost_usd,
        queued_at: at(i),
        started_at: iso(started),
        finished_at: finished,
        attempt: seed.attempt ?? 1,
        max_attempts: 3,
        activity: structuredClone(seed.activity),
        artifacts: status === 'succeeded' ? structuredClone(seed.artifacts) : [],
        workspace: seed.workspace
          ? {
              path: `worktrees/t-${id}/${node.id}`,
              sandbox_status: finished ? 'released' : 'active',
              sandbox_mode: seed.workspace.mode,
            }
          : { path: null, sandbox_status: 'not_required', sandbox_mode: null },
      },
    ];
  });

  // Link a transition to its artifact only when the run really has it, so the id always resolves.
  for (const t of transitions) {
    const source = TRANSITION_ARTIFACT[t.new_state];
    const produced = source && agent_runs.find((r) => r.node_id === source.node && r.artifacts.some((a) => a.schema === source.schema));
    if (source && produced) t.artifact_id = `art-${produced.id}-${source.schema}-v${produced.attempt}`;
  }

  return {
    id,
    organization_id: org.id,
    project_id,
    task_id: `t-${id}`,
    workflow_definition_id: 'wf-software-change',
    workflow_definition_version: 3,
    started_by_user_id: starter,
    state,
    started_at: STARTED,
    updated_at: at(steps.length - 1),
    nodes,
    transitions,
    agent_runs,
    events: transitions.map((t, i) => ({
      id: `ev-${id}-${i}`,
      type: eventType(t.new_state),
      occurred_at: t.occurred_at,
      agent_run_id: null,
    })),
    failures: options.failure ? [{ ...options.failure, correlation_id: `corr-${id}-failure` }] : [],
    budget: { max_cost_usd: 20, max_total_tokens: 2_000_000 },
  };
}

const TEAM_APPROVALS: Approval[] = [
  approval(TEAM_ORG, {
    id: 'ap-1', project_id: 'p-atlas', workflow_run_id: 'r-1', operation: 'schema_migration',
    requested_by_role: 'worker',
    rationale: 'Add a nullable refresh_token_family column to the sessions table.',
    affected_resources: ['db/migrations/0042_refresh_token_family.py', 'table: sessions'],
    permission_scope: 'database.migration_execution on development', risk_level: 'high',
    persistence: 'one_time',
  }, 10),
  approval(TEAM_ORG, {
    id: 'ap-2', project_id: 'p-atlas', workflow_run_id: 'r-2', operation: 'dependency_install',
    requested_by_role: 'worker',
    rationale: 'The plan needs a JWT library that the project does not use yet.',
    affected_resources: ['pyproject.toml', 'uv.lock'],
    permission_scope: 'network.allowlist: package registry', risk_level: 'medium',
    persistence: 'one_time',
  }, 12),
  approval(TEAM_ORG, {
    id: 'ap-3', project_id: 'p-atlas', workflow_run_id: 'r-5', operation: 'push',
    requested_by_role: 'integrator',
    rationale: 'Validated candidate branch is ready to be pushed for review.',
    affected_resources: ['branch: task/t-r-5'],
    permission_scope: 'git.push on task/*', risk_level: 'low', persistence: 'persistent',
  }, 14),
  approval(TEAM_ORG, {
    id: 'ap-4', project_id: 'p-beacon', workflow_run_id: 'r-3', operation: 'file_deletion',
    requested_by_role: 'worker',
    rationale: 'Remove the legacy checkout module replaced by the new flow.',
    affected_resources: ['src/checkout/legacy/**', '14 files'],
    permission_scope: 'filesystem.delete on src/checkout/legacy', risk_level: 'critical',
    persistence: 'one_time',
  }, 16),
  approval(TEAM_ORG, {
    id: 'ap-5', project_id: 'p-beacon', workflow_run_id: 'r-3', operation: 'network_access',
    requested_by_role: 'explorer',
    rationale: 'Read the payment provider API reference to check the new flow.',
    affected_resources: ['docs.payments.example.test'],
    permission_scope: 'network.allowlist: documentation domain', risk_level: 'low',
    persistence: 'persistent',
  }, 18),
  approval(TEAM_ORG, {
    id: 'ap-6', project_id: 'p-cobalt', workflow_run_id: 'r-4', operation: 'deployment',
    requested_by_role: 'orchestrator',
    rationale: 'Roll the updated deployment scripts out to the staging environment.',
    affected_resources: ['environment: staging'],
    permission_scope: 'deployment.execute on staging', risk_level: 'critical',
    persistence: 'one_time',
  }, 20),
  approval(TEAM_ORG, {
    id: 'ap-7', project_id: 'p-atlas', workflow_run_id: 'r-5', operation: 'commit',
    requested_by_role: 'integrator',
    rationale: 'Commit the integrated changes after tests passed.',
    affected_resources: ['branch: task/t-r-5'],
    permission_scope: 'git.commit on task/*', risk_level: 'low', persistence: 'one_time',
    status: 'approved', decided_by_user_id: USERS.admin.id,
    decided_at: '2026-10-05T09:05:00Z', decision_reason: null, granted_persistence: 'one_time',
    decision_authority: { organization_role: 'admin', project_role: null, permissions: ['approval.grant'] },
  }, 2),
];

const TEAM_RUNS: WorkflowRunDetail[] = [
  run(TEAM_ORG, 'r-1', 'p-atlas', 'AWAITING_APPROVAL'),
  // Started by the senior developer: with the approval switch on, they still cannot approve their own gate (ap-2).
  run(TEAM_ORG, 'r-2', 'p-atlas', 'AWAITING_APPROVAL', { started_by: USERS.seniorDev.id }),
  run(TEAM_ORG, 'r-3', 'p-beacon', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-4', 'p-cobalt', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-5', 'p-atlas', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-6', 'p-atlas', 'IMPLEMENTING'),
  run(TEAM_ORG, 'r-7', 'p-beacon', 'BLOCKED', {
    from: 'IMPLEMENTING',
    reason: 'Provider authentication is required.',
    failure: {
      category: 'AUTHENTICATION_ERROR',
      summary: 'The worker could not authenticate with its provider connection.',
      retryable: true,
      node_id: 'worker_a',
    },
  }),
  run(TEAM_ORG, 'r-8', 'p-atlas', 'AWAITING_USER_DECISION', {
    from: 'TESTING',
    reason: 'Test cycle limit reached (3 of 3).',
    failure: {
      category: 'TEST_FAILURE',
      summary: '2 deterministic tests still fail after 3 targeted rework cycles.',
      retryable: false,
      node_id: 'tests',
    },
  }),
  // Started by the system (a scheduled run), so nobody is its starter.
  run(TEAM_ORG, 'r-9', 'p-cobalt', 'COMPLETED', { started_by: null }),
  run(TEAM_ORG, 'r-10', 'p-beacon', 'FAILED', {
    from: 'INTEGRATING',
    reason: 'The worker branches do not merge cleanly.',
    failure: {
      category: 'MERGE_CONFLICT',
      summary: 'Conflict in src/checkout/cart.ts between the two worker branches.',
      retryable: false,
      node_id: 'integrate',
    },
  }),
  run(TEAM_ORG, 'r-11', 'p-cobalt', 'PAUSED', { from: 'IMPLEMENTING', reason: 'Paused by user.' }),
];

const SOLO_APPROVALS: Approval[] = [
  approval(SOLO_ORG, {
    id: 'ap-s1', project_id: 'p-solo', workflow_run_id: 'r-s1', operation: 'implementation',
    requested_by_role: 'planner',
    rationale: 'Approve the plan to add rate limiting to the public endpoints.',
    affected_resources: ['src/api/**', 'tests/api/**'],
    permission_scope: 'filesystem.write on src/api, tests/api', risk_level: 'medium',
    persistence: 'one_time',
  }, 10),
  approval(SOLO_ORG, {
    id: 'ap-s2', project_id: 'p-solo', workflow_run_id: 'r-s2', operation: 'dependency_install',
    requested_by_role: 'worker',
    rationale: 'Install a linting plugin required by the new rule set.',
    affected_resources: ['package.json', 'pnpm-lock.yaml'],
    permission_scope: 'network.allowlist: package registry', risk_level: 'medium',
    persistence: 'one_time',
  }, 12),
  approval(SOLO_ORG, {
    id: 'ap-s3', project_id: 'p-solo', workflow_run_id: 'r-s2', operation: 'high_risk_command',
    requested_by_role: 'worker',
    rationale: 'Run the database reset script against the disposable test database.',
    affected_resources: ['database: test'],
    permission_scope: 'database.destructive on test', risk_level: 'high', persistence: 'one_time',
  }, 14),
];
const SOLO_RUNS: WorkflowRunDetail[] = [
  run(SOLO_ORG, 'r-s1', 'p-solo', 'AWAITING_APPROVAL'),
  run(SOLO_ORG, 'r-s2', 'p-solo', 'AWAITING_APPROVAL'),
  run(SOLO_ORG, 'r-s3', 'p-solo', 'TESTING'),
  run(SOLO_ORG, 'r-s4', 'p-solo', 'COMPLETED'),
];

type TaskSeed = Pick<Task, 'id' | 'project_id' | 'title'> & Partial<Task>;

function task(seed: TaskSeed): Task {
  return {
    external_id: null,
    source: SAIO_SOURCE,
    description: '',
    acceptance_criteria: [],
    priority: 'medium',
    status: 'open',
    labels: [],
    dependencies: [],
    blocked_by: [],
    related_tasks: [],
    attachments: [],
    metadata: {},
    created_at: '2026-09-24T09:00:00Z',
    updated_at: '2026-10-05T09:00:00Z',
    ...seed,
  };
}

/** Source fields of a task that lives in an external system. */
function from(source: string, external_id: string, url: string): Partial<Task> {
  return { source, external_id, metadata: { url, synced_at: '2026-10-05T07:00:00Z' } };
}

// Ids `t-r-*` match the `task_id` the runs above point to. Runs that are active keep their
// task `in_progress`; a task blocked by an unfinished task is `blocked`.
const TEAM_TASKS: Task[] = [
  task({
    id: 't-r-1', project_id: 'p-atlas', title: 'Track refresh token families on sessions',
    ...from('github', '#482', 'https://github.example.test/acme/atlas/issues/482'),
    status: 'in_progress', priority: 'high', labels: ['security', 'auth'],
    description: 'Detect refresh token reuse by tracking the family each token belongs to.',
    acceptance_criteria: ['A reused refresh token revokes its whole family', 'Existing sessions keep working'],
    related_tasks: ['t-r-5'],
  }),
  task({
    id: 't-r-2', project_id: 'p-atlas', title: 'Replace the hand-rolled JWT parsing',
    ...from('jira', 'ATLAS-117', 'https://jira.example.test/browse/ATLAS-117'),
    status: 'in_progress', labels: ['security'],
    acceptance_criteria: ['Tokens are verified with a maintained library', 'Expired tokens are rejected'],
  }),
  task({
    id: 't-r-3', project_id: 'p-beacon', title: 'Replace the legacy checkout flow',
    ...from('linear', 'BCN-31', 'https://linear.example.test/acme/issue/BCN-31'),
    status: 'in_progress', priority: 'high', labels: ['checkout'],
    description: 'Move customers to the new checkout and delete the old module.',
    acceptance_criteria: ['The new flow covers every payment method', 'The legacy module is removed'],
  }),
  task({
    id: 't-r-4', project_id: 'p-cobalt', title: 'Update the staging deployment scripts',
    ...from('gitlab', '#58', 'https://gitlab.example.test/acme/cobalt/-/issues/58'),
    status: 'in_progress', priority: 'high', labels: ['deploy'],
  }),
  task({
    id: 't-r-5', project_id: 'p-atlas', title: 'Add rate limiting to the public API',
    status: 'in_progress', priority: 'high', labels: ['api', 'security', 'reliability'],
    description: 'Limit requests per API key so one client cannot starve the others.',
    acceptance_criteria: ['Limits apply per API key', 'Over-limit calls return 429 with Retry-After'],
    related_tasks: ['t-r-1'],
  }),
  task({ id: 't-r-6', project_id: 'p-atlas', title: 'Paginate the orders endpoint', status: 'in_progress', labels: ['api'] }),
  task({
    id: 't-r-7', project_id: 'p-beacon', title: 'Fix flaky checkout test',
    ...from('github', '#274', 'https://github.example.test/acme/beacon/issues/274'),
    status: 'blocked', labels: ['testing'], blocked_by: ['t-b-1'],
  }),
  task({
    id: 't-r-8', project_id: 'p-atlas', title: 'Stabilize the order export tests',
    status: 'in_progress', priority: 'high', labels: ['testing'],
  }),
  task({
    id: 't-r-9', project_id: 'p-cobalt', title: 'Move builds to the new runner image',
    ...from('markdown', 'docs/tasks/runner-image.md', 'https://git.example.test/acme/cobalt/blob/main/docs/tasks/runner-image.md'),
    status: 'done', priority: 'low',
  }),
  task({
    id: 't-r-10', project_id: 'p-beacon', title: 'Merge cart and wishlist state',
    ...from('jira', 'BCN-44', 'https://jira.example.test/browse/BCN-44'),
    status: 'in_progress', labels: ['frontend'],
  }),
  task({ id: 't-r-11', project_id: 'p-cobalt', title: 'Parallelize the image publish step', status: 'in_progress', priority: 'low' }),
  task({
    id: 't-a-1', project_id: 'p-atlas', title: 'Migrate the session store to Redis',
    priority: 'high', labels: ['infra'], dependencies: ['t-r-1'],
    description: 'Sessions move out of the database so API nodes stay stateless.',
    acceptance_criteria: ['No session is lost during the cutover', 'The database table is dropped'],
  }),
  task({
    id: 't-a-2', project_id: 'p-atlas', title: 'Document the rate limit headers',
    status: 'blocked', priority: 'low', labels: ['docs'], blocked_by: ['t-r-5'],
  }),
  task({
    id: 't-a-3', project_id: 'p-atlas', title: 'Remove the deprecated v1 orders route',
    ...from('github', '#501', 'https://github.example.test/acme/atlas/issues/501'),
    status: 'done', priority: 'low',
  }),
  task({
    id: 't-b-1', project_id: 'p-beacon', title: 'Rotate the provider credentials used by CI',
    priority: 'high', labels: ['ci'],
  }),
  task({
    id: 't-b-2', project_id: 'p-beacon', title: 'Upgrade Angular to the latest minor',
    ...from('linear', 'BCN-52', 'https://linear.example.test/acme/issue/BCN-52'),
    priority: 'low', labels: ['frontend'],
  }),
  task({ id: 't-c-1', project_id: 'p-cobalt', title: 'Add a deployment dry-run mode', labels: ['deploy'] }),
];

const SOLO_TASKS: Task[] = [
  task({
    id: 't-r-s1', project_id: 'p-solo', title: 'Add rate limiting to the public endpoints',
    status: 'in_progress', priority: 'high', labels: ['api'],
  }),
  task({ id: 't-r-s2', project_id: 'p-solo', title: 'Adopt the new lint rule set', status: 'in_progress' }),
  task({
    id: 't-r-s3', project_id: 'p-solo', title: 'Fix the failing date parsing test',
    ...from('github', '#12', 'https://github.example.test/sam/side-project/issues/12'),
    status: 'in_progress', labels: ['testing'],
  }),
  task({
    id: 't-r-s4', project_id: 'p-solo', title: 'Write the contributor guide',
    ...from('markdown', 'docs/tasks/contributing.md', 'https://git.example.test/sam/side-project/blob/main/docs/tasks/contributing.md'),
    status: 'done', priority: 'low',
  }),
  task({ id: 't-s-1', project_id: 'p-solo', title: 'Set up the release workflow', labels: ['ci'] }),
  task({ id: 't-s-2', project_id: 'p-solo', title: 'Handle empty responses in the CLI', priority: 'low' }),
  task({
    id: 't-s-3', project_id: 'p-solo', title: 'Update the screenshots in the README',
    status: 'blocked', priority: 'low', blocked_by: ['t-s-1'],
  }),
];

const SUBSCRIPTION_POLICY = { provider: SUBSCRIPTION.provider, model: 'claude-sonnet' };

const READ_ONLY: AgentPermissions = {
  filesystem: { read: true, write: false, delete: false, allowed_paths: ['**'] },
  shell: { execute: false },
  git: { read: true, commit: false, push: false },
  network: { mode: 'disabled' },
  secrets: { mode: 'none' },
};
const NO_ACCESS: AgentPermissions = {
  filesystem: { read: false, write: false, delete: false, allowed_paths: [] },
  shell: { execute: false },
  git: { read: false, commit: false, push: false },
  network: { mode: 'disabled' },
  secrets: { mode: 'none' },
};
const WORKER_ACCESS: AgentPermissions = {
  filesystem: { read: true, write: true, delete: false, allowed_paths: ['backend/**', 'tests/**'] },
  shell: { execute: true },
  git: { read: true, commit: false, push: false },
  network: { mode: 'restricted' },
  secrets: { mode: 'none' },
};
const INTEGRATOR_ACCESS: AgentPermissions = {
  ...WORKER_ACCESS,
  filesystem: { read: true, write: true, delete: false, allowed_paths: ['**'] },
  git: { read: true, commit: true, push: false },
};

interface ProfileSeed extends Pick<AgentProfile, 'id' | 'name' | 'role' | 'description' | 'version' | 'permissions'> {
  provider: string;
  model: string;
  schema: string;
  fallbacks?: string[];
  limits?: Partial<AgentLimits>;
  custom?: string;
  disabled?: boolean;
  overrides?: AgentProjectOverride[];
}

/** One profile with a version history: created, then edited each version. A disabled profile ends on `disabled`. */
function profile(seed: ProfileSeed, actor: string): AgentProfile {
  const day = (n: number) => `2026-09-${String(n + 1).padStart(2, '0')}T10:00:00Z`;
  const versions: AgentProfileVersion[] = Array.from({ length: seed.version }, (_, i) => ({
    version: i + 1,
    created_at: day(i * 2),
    actor,
    change: i === 0 ? 'created' : seed.disabled && i === seed.version - 1 ? 'disabled' : 'edited',
  }));
  return {
    id: seed.id,
    name: seed.name,
    description: seed.description,
    role: seed.role,
    version: seed.version,
    enabled: !seed.disabled,
    model_policy: { strategy: 'user_fixed', provider: seed.provider, model: seed.model, fallbacks: seed.fallbacks ?? [] },
    instructions: { preset: seed.role, custom: seed.custom ?? null },
    permissions: seed.permissions,
    limits: { max_turns: 50, max_runtime_seconds: 1800, max_tool_calls: 200, max_instances: 1, ...seed.limits },
    output_schema: seed.schema,
    updated_at: versions[versions.length - 1].created_at,
    versions,
    project_overrides: seed.overrides ?? [],
  };
}

/**
 * Ids match the `agent_profile_id` the runs above point to. `projectId` receives the one
 * project override so it always names a project that exists in the scenario.
 */
function agentProfiles(projectId: string, actor: string): AgentProfile[] {
  const seeds: ProfileSeed[] = [
    { id: 'manager-triage', name: 'Manager triage', role: 'manager', version: 4, permissions: READ_ONLY,
      description: 'Reads the task, finds dependencies and blockers and estimates complexity.',
      ...SUBSCRIPTION_POLICY, schema: 'ManagerAnalysis.v1', limits: { max_turns: 20 } },
    { id: 'orchestrator-core', name: 'Orchestrator', role: 'orchestrator', version: 2, permissions: NO_ACCESS,
      description: 'Recommends fan-out, worker assignment and responses to test and review failures.',
      provider: OPENAI.provider, model: 'gpt-mini', schema: 'OrchestratorDecision.v1', limits: { max_turns: 30 } },
    { id: 'explorer-readonly', name: 'Explorer (read-only)', role: 'explorer', version: 6, permissions: READ_ONLY,
      description: 'Investigates the repository and reports evidence with file and symbol citations.',
      ...SUBSCRIPTION_POLICY, schema: 'ExplorationReport.v1', limits: { max_instances: 3 } },
    { id: 'synthesizer-context', name: 'Context synthesizer', role: 'context_synthesizer', version: 3,
      permissions: NO_ACCESS, description: 'Combines the task, rules and exploration reports into a TaskContext.',
      provider: ANTHROPIC.provider, model: 'claude-opus', schema: 'TaskContext.v1', limits: { max_turns: 10 } },
    { id: 'planner-structured', name: 'Planner', role: 'planner', version: 5, permissions: READ_ONLY,
      description: 'Produces an execution plan with risks, validation and an execution graph.',
      provider: ANTHROPIC.provider, model: 'claude-opus', fallbacks: ['claude-sonnet'], schema: 'ExecutionPlan.v1',
      overrides: [{ project_id: projectId, summary: 'Requires the migration checklist in every plan.' }] },
    { id: 'worker-impl', name: 'Worker', role: 'worker', version: 7, permissions: WORKER_ACCESS,
      description: 'Implements one plan node in an isolated workspace.',
      ...SUBSCRIPTION_POLICY, model: 'claude-opus', schema: 'WorkerReport.v1', limits: { max_instances: 4 } },
    { id: 'worker-impl-gpt', name: 'Worker (GPT)', role: 'worker', version: 2, permissions: WORKER_ACCESS,
      description: 'The same worker role on a different provider.',
      provider: OPENAI.provider, model: 'gpt-mini', schema: 'WorkerReport.v1', limits: { max_instances: 4 } },
    { id: 'integrator-merge', name: 'Integrator', role: 'integrator', version: 3, permissions: INTEGRATOR_ACCESS,
      description: 'Merges worker branches, resolves conflicts and runs fast checks.',
      provider: ANTHROPIC.provider, model: 'claude-opus', schema: 'IntegrationReport.v1' },
    { id: 'reviewer-security', name: 'Security reviewer', role: 'reviewer', version: 2, permissions: READ_ONLY,
      description: 'Reviews the integrated change for security issues. Findings carry a severity.',
      provider: ANTHROPIC.provider, model: 'claude-opus', schema: 'ReviewFindings.v1', limits: { max_instances: 2 } },
    { id: 'test-analyst', name: 'Test analyst', role: 'test_agent', version: 2, permissions: READ_ONLY,
      description: 'Interprets test results and identifies gaps without changing the repository.',
      provider: ANTHROPIC.provider, model: 'claude-opus', schema: 'TestReport.v1' },
    { id: 'review-synthesizer', name: 'Review synthesizer', role: 'review_synthesizer', version: 1,
      permissions: NO_ACCESS, description: 'Combines review findings into a final review report.',
      provider: ANTHROPIC.provider, model: 'claude-opus', schema: 'ReviewReport.v1' },
    { id: 'worker-legacy', name: 'Worker (legacy)', role: 'worker', version: 3, permissions: WORKER_ACCESS,
      description: 'Replaced by Worker. Kept for reference.',
      provider: OPENAI.provider, model: 'gpt-mini', schema: 'WorkerReport.v1', disabled: true, limits: { max_instances: 4 } },
    { id: 'docs-writer', name: 'Docs writer', role: 'docs_writer', version: 1,
      permissions: { ...WORKER_ACCESS, filesystem: { ...WORKER_ACCESS.filesystem, allowed_paths: ['docs/**', '*.md'] } },
      description: 'A custom role that updates documentation.',
      ...SUBSCRIPTION_POLICY, custom: 'Follow the repository writing style guide.', schema: 'WorkerReport.v1' },
  ];
  return seeds.map((seed) => profile(seed, actor));
}

const DEFAULT_FLOW_SETTINGS: FlowSettings = {
  max_concurrency: 6,
  budget_usd: 25,
  max_rework_loops: 3,
  mode: 'recommended',
  default_on_failure: 'block',
};

function flowNode(
  id: string,
  kind: FlowNode['kind'],
  profile_id: string | null,
  depends_on: string[],
  options: Partial<Pick<FlowNode, 'spawn' | 'approval_required' | 'config'>> = {},
): FlowNode {
  return {
    id,
    kind,
    profile_id,
    depends_on,
    timeout_seconds: 1800,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: options.approval_required ?? false,
    write_override: false,
    config: options.config ?? {},
    spawn: options.spawn ?? { policy: 'fixed', min_instances: 1, max_instances: 1, concurrency_cap: 1 },
  };
}

function workflowDefinition(
  actor: string,
  seed: Pick<WorkflowDefinition, 'id' | 'name' | 'description' | 'version' | 'template' | 'nodes' | 'rework_edges'> & {
    settings?: Partial<FlowSettings>;
  },
): WorkflowDefinition {
  const day = (n: number) => `2026-09-${String(n + 1).padStart(2, '0')}T10:00:00Z`;
  const versions: WorkflowDefinitionVersion[] = Array.from({ length: seed.version }, (_, i) => ({
    version: i + 1,
    created_at: day(i * 2),
    actor,
  }));
  return {
    ...seed,
    settings: { ...DEFAULT_FLOW_SETTINGS, ...seed.settings },
    updated_at: versions[versions.length - 1].created_at,
    versions,
  };
}

function workflowDefinitions(actor: string, withData = true): WorkflowDefinition[] {
  const flows = [
    workflowDefinition(actor, {
      id: 'wf-software-change',
      name: 'Default flow',
      description: 'Triage, explore, plan, implement, test, review and open a pull request.',
      version: 1,
      template: true,
      nodes: [
        flowNode('manager', 'agent', 'manager-triage', []),
        flowNode('orchestrator', 'agent', 'orchestrator-core', ['manager']),
        flowNode('explorer', 'agent', 'explorer-readonly', ['orchestrator'], {
          spawn: { policy: 'orchestrator', min_instances: 1, max_instances: 3, concurrency_cap: 3 },
        }),
        flowNode('synthesizer', 'agent', 'synthesizer-context', ['explorer']),
        flowNode('planner', 'agent', 'planner-structured', ['synthesizer']),
        flowNode('plan_approval', 'human_approval', null, ['planner'], {
          approval_required: true,
          config: { approvers: ['owner', 'admin', 'reviewer'], expiry_hours: 24 },
        }),
        flowNode('worker', 'agent', 'worker-impl', ['plan_approval'], {
          spawn: { policy: 'per_plan_item', min_instances: 1, max_instances: 4, concurrency_cap: 4 },
        }),
        flowNode('integrator', 'agent', 'integrator-merge', ['worker']),
        flowNode('tests', 'test_pipeline', null, ['integrator'], { config: { commands: ['pnpm test', 'pnpm lint'] } }),
        flowNode('test_agent', 'agent', 'test-analyst', ['integrator']),
        flowNode('reviewer', 'agent', 'reviewer-security', ['tests', 'test_agent'], {
          spawn: { policy: 'orchestrator', min_instances: 1, max_instances: 2, concurrency_cap: 2 },
        }),
        flowNode('review_synthesizer', 'agent', 'review-synthesizer', ['reviewer']),
        flowNode('pull_request', 'source_control', null, ['review_synthesizer']),
      ],
      rework_edges: [{ from: 'reviewer', to: 'worker', max_loops: 2 }],
    }),
    workflowDefinition(actor, {
      id: 'wf-hotfix',
      name: 'Hotfix flow',
      description: 'Skips exploration and planning for urgent fixes.',
      version: 3,
      template: false,
      nodes: [
        flowNode('manager', 'agent', 'manager-triage', []),
        flowNode('worker', 'agent', 'worker-impl', ['manager'], {
          spawn: { policy: 'fixed', min_instances: 1, max_instances: 2, concurrency_cap: 2 },
        }),
        flowNode('integrator', 'agent', 'integrator-merge', ['worker']),
        flowNode('tests', 'test_pipeline', null, ['integrator'], { config: { commands: ['pnpm test'] } }),
        flowNode('reviewer', 'agent', 'reviewer-security', ['tests']),
      ],
      rework_edges: [{ from: 'reviewer', to: 'worker', max_loops: 2 }],
      settings: { max_concurrency: 4, max_rework_loops: 2, mode: 'manual' },
    }),
    workflowDefinition(actor, {
      id: 'wf-docs-only',
      name: 'Docs-only flow',
      description: 'Documentation changes only.',
      version: 1,
      template: false,
      nodes: [
        flowNode('manager', 'agent', 'manager-triage', []),
        flowNode('docs_writer', 'agent', 'docs-writer', ['manager']),
        flowNode('reviewer', 'agent', 'reviewer-security', ['docs_writer']),
      ],
      rework_edges: [],
      settings: { mode: 'automatic', max_rework_loops: 1 },
    }),
  ];
  return withData ? flows : flows.slice(0, 1);
}

type Diagnostics = Provider['diagnostics'];

const API_DIAGNOSTICS: Diagnostics = { installed: 'not_applicable', authenticated: 'pass', reachable: 'pass', quota_ok: 'pass' };
const CLIENT_DIAGNOSTICS: Diagnostics = { installed: 'pass', authenticated: 'pass', reachable: 'pass', quota_ok: 'pass' };

/** One connection per adapter boundary in architecture.md#providers-and-models. */
function providers(): Provider[] {
  return [
    { id: 'openai', name: OPENAI.provider, kind: 'api', auth_method: OPENAI.auth_method, status: 'authenticated',
      enabled: true, secret_ref: 'secret://providers/openai/default', last_checked_at: '2026-10-07T08:12:00Z',
      diagnostics: API_DIAGNOSTICS },
    { id: 'anthropic', name: ANTHROPIC.provider, kind: 'api', auth_method: ANTHROPIC.auth_method, status: 'rate_limited',
      enabled: true, secret_ref: 'secret://providers/anthropic/default', last_checked_at: '2026-10-07T08:24:00Z',
      diagnostics: { ...API_DIAGNOSTICS, quota_ok: 'fail' } },
    { id: 'codex', name: 'Codex (subscription)', kind: 'native_client', auth_method: 'NATIVE_SUBSCRIPTION',
      status: 'misconfigured', enabled: true, secret_ref: null, last_checked_at: '2026-10-07T07:58:00Z',
      diagnostics: { installed: 'pass', authenticated: 'fail', reachable: 'unknown', quota_ok: 'unknown' } },
    { id: 'claude-code', name: SUBSCRIPTION.provider, kind: 'native_client', auth_method: SUBSCRIPTION.auth_method,
      status: 'available', enabled: true, secret_ref: null, last_checked_at: '2026-10-07T08:20:00Z',
      diagnostics: CLIENT_DIAGNOSTICS },
  ];
}

const CAPS = { tools: true, structured_output: true, images: true, reasoning: false };

function models(): Model[] {
  const api = (id: string, provider_id: string, provider_model_id: string, context_limit: number, pricing: Model['pricing'],
    capabilities: Partial<Model['capabilities']> = {}, retires_at: string | null = null,
    availability: Model['availability'] = 'available'): Model =>
    ({ id, provider_id, provider_model_id, context_limit, capabilities: { ...CAPS, ...capabilities }, pricing, retires_at,
      availability });
  const price = (input_per_mtok: number, output_per_mtok: number) => ({ input_per_mtok, output_per_mtok });
  return [
    api('gpt-mini', 'openai', 'gpt-mini-2026-08', 1_000_000, price(0.4, 1.6)),
    api('gpt-large', 'openai', 'gpt-large-2026-05', 400_000, price(2.5, 10), { reasoning: true }),
    api('gpt-legacy', 'openai', 'gpt-legacy-2025-03', 128_000, price(1, 4),
      { structured_output: false, images: false }, '2026-12-31T00:00:00Z'),
    api('claude-opus', 'anthropic', 'claude-opus-2026-07', 200_000, price(12, 60), { reasoning: true }),
    api('claude-sonnet', 'anthropic', 'claude-sonnet-2026-07', 200_000, price(3, 15), { reasoning: true }),
    // A native client reports no prices, so the UI shows usage as provider-native or unknown.
    api('claude-opus', 'claude-code', 'opus (client alias)', 200_000, null, { structured_output: false, reasoning: true }),
    // The client's model list could not be read, so routing cannot rely on this alias (fails closed).
    api('claude-sonnet', 'claude-code', 'sonnet (client alias)', 200_000, null,
      { structured_output: false, reasoning: true }, '2027-01-15T00:00:00Z', 'unknown'),
    // The connection is misconfigured, so none of its models can be used.
    api('codex-default', 'codex', 'client default', 400_000, null,
      { structured_output: false, images: false, reasoning: true }, null, 'unavailable'),
  ];
}

function userNames(): Record<string, string> {
  return Object.fromEntries(Object.values(USERS).map((u) => [u.id, u.display_name]));
}

function team(actor: User): ScenarioData {
  const runs = structuredClone(TEAM_RUNS);
  const approvals = structuredClone(TEAM_APPROVALS);
  const agents = agentProfiles('p-beacon', USERS.admin.display_name);
  const members = structuredClone(TEAM_MEMBERS);
  const allProviders = providers();
  return {
    session: { user: actor, organization: TEAM_ORG, memberships: MEMBERSHIPS[actor.id] ?? [] },
    organizationMembers: structuredClone(TEAM_ORG_MEMBERS),
    invitations: teamInvitations(),
    projects: structuredClone(TEAM_PROJECTS),
    members,
    repositories: structuredClone(TEAM_REPOSITORIES),
    approvals,
    tasks: structuredClone(TEAM_TASKS),
    runs,
    agents,
    flows: workflowDefinitions(USERS.admin.display_name),
    providers: allProviders,
    models: models(),
    artifacts: artifactsFor(runs),
    audit: auditFor({
      organizationId: TEAM_ORG.id,
      runs,
      approvals,
      agents,
      members,
      names: userNames(),
      admin: { id: USERS.admin.id, label: USERS.admin.display_name },
    }),
    notifications: notificationsFor({ organizationId: TEAM_ORG.id, runs, approvals, providers: allProviders }),
    notificationPreferences: defaultPreferences(),
    platform: platformFor(allProviders, true),
  };
}

function solo(withData: boolean): ScenarioData {
  const runs = withData ? structuredClone(SOLO_RUNS) : [];
  const approvals = withData ? structuredClone(SOLO_APPROVALS) : [];
  const agents = withData ? agentProfiles('p-solo', USERS.solo.display_name) : [];
  const members = structuredClone(SOLO_MEMBERS);
  const soloProviders = withData ? providers() : [];
  return {
    session: { user: USERS.solo, organization: SOLO_ORG, memberships: [] },
    organizationMembers: structuredClone(SOLO_ORG_MEMBERS),
    invitations: [],
    projects: structuredClone(SOLO_PROJECTS),
    members,
    repositories: structuredClone(SOLO_REPOSITORIES),
    approvals,
    tasks: withData ? structuredClone(SOLO_TASKS) : [],
    runs,
    agents,
    flows: workflowDefinitions(USERS.solo.display_name, withData),
    providers: soloProviders,
    models: withData ? models() : [],
    artifacts: artifactsFor(runs),
    audit: auditFor({
      organizationId: SOLO_ORG.id,
      runs,
      approvals,
      agents,
      members,
      names: userNames(),
      admin: { id: USERS.solo.id, label: USERS.solo.display_name },
    }),
    notifications: notificationsFor({ organizationId: SOLO_ORG.id, runs, approvals, providers: soloProviders }),
    notificationPreferences: defaultPreferences(),
    platform: platformFor(soloProviders, withData),
  };
}

/** Fresh, mutable data for a scenario. `loading` and `error` reuse `solo` data. */
export function buildScenario(id: ScenarioId): ScenarioData {
  switch (id) {
    case 'team-admin':
      return team(USERS.admin);
    case 'team-developer-approver':
      return team(USERS.seniorDev);
    case 'team-developer':
      return team(USERS.juniorDev);
    case 'team-reviewer':
      return team(USERS.reviewer);
    case 'team-viewer':
      return team(USERS.viewer);
    case 'empty':
      return solo(false);
    default:
      return solo(true);
  }
}
