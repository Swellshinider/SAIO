import {
  Approval,
  Organization,
  Project,
  ProjectMember,
  Role,
  Session,
  User,
  WorkflowRun,
} from '../models';
import { ScenarioId } from '../saio-api';

// Fixtures for the simulated backend. Text inside records (project names, rationales)
// stands in for backend data and is intentionally not translated.

export interface ScenarioData {
  session: Session;
  projects: Project[];
  approvals: Approval[];
  runs: WorkflowRun[];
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

function project(id: string, name: string, description: string, org: Organization): Project {
  return {
    id,
    organization_id: org.id,
    name,
    description,
    repository_ids: [`repo-${id}`],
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
  role: Role,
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
    ...seed,
  };
}

function run(
  org: Organization,
  id: string,
  project_id: string,
  state: WorkflowRun['state'],
): WorkflowRun {
  return {
    id,
    organization_id: org.id,
    project_id,
    task_id: `t-${id}`,
    workflow_definition_id: 'wf-software-change',
    workflow_definition_version: 3,
    state,
    started_at: '2026-10-05T08:30:00Z',
    updated_at: '2026-10-05T09:15:00Z',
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
    decided_at: '2026-10-05T09:05:00Z', decision_reason: null,
  }, 2),
];

const TEAM_RUNS: WorkflowRun[] = [
  run(TEAM_ORG, 'r-1', 'p-atlas', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-2', 'p-atlas', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-3', 'p-beacon', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-4', 'p-cobalt', 'AWAITING_APPROVAL'),
  run(TEAM_ORG, 'r-5', 'p-atlas', 'AWAITING_APPROVAL'),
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
const SOLO_RUNS: WorkflowRun[] = [
  run(SOLO_ORG, 'r-s1', 'p-solo', 'AWAITING_APPROVAL'),
  run(SOLO_ORG, 'r-s2', 'p-solo', 'AWAITING_APPROVAL'),
];

function team(actor: User): ScenarioData {
  return {
    session: { user: actor, organization: TEAM_ORG, memberships: MEMBERSHIPS[actor.id] ?? [] },
    projects: structuredClone(TEAM_PROJECTS),
    approvals: structuredClone(TEAM_APPROVALS),
    runs: structuredClone(TEAM_RUNS),
  };
}

function solo(withData: boolean): ScenarioData {
  return {
    session: { user: USERS.solo, organization: SOLO_ORG, memberships: [] },
    projects: structuredClone(SOLO_PROJECTS),
    approvals: withData ? structuredClone(SOLO_APPROVALS) : [],
    runs: withData ? structuredClone(SOLO_RUNS) : [],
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
