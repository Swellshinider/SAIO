import { ProjectRole, Role, Session, WorkflowRun } from './models';

// UI-only gating. This mirrors the PROPOSED matrix in docs/security.md#roles-and-permissions
// to decide what to show or disable. It is never authorization: the backend decides.

export type Permission =
  | 'project.read'
  | 'project.manage'
  | 'task.manage'
  | 'workflow.execute'
  | 'workflow.cancel'
  | 'approval.grant'
  | 'agent.manage'
  | 'provider.manage'
  | 'secret.manage'
  | 'audit.read'
  | 'organization.manage'
  | 'platform.manage';

/** Permissions a project member holds on projects where they are a member ("own"). */
const MEMBER_PERMISSIONS: Record<ProjectRole, readonly Permission[]> = {
  developer: ['project.read', 'task.manage', 'workflow.execute', 'workflow.cancel', 'audit.read'],
  reviewer: ['project.read', 'approval.grant', 'audit.read'],
  viewer: ['project.read'],
};

function hasOrganizationWideAccess(session: Session): boolean {
  return session.user.role === 'owner' || session.user.role === 'admin';
}

/** The role that applies on a project, or null when the user is not a member. */
export function effectiveRole(session: Session, projectId: string): Role | null {
  if (hasOrganizationWideAccess(session)) return session.user.role;
  return session.memberships.find((m) => m.project_id === projectId)?.role ?? null;
}

/**
 * Whether the session may use `permission`. Project-scoped permissions need a project id;
 * organization-level ones (agents, providers, secrets, members) ignore it.
 */
export function hasPermission(session: Session, permission: Permission, projectId?: string): boolean {
  if (hasOrganizationWideAccess(session)) return true;

  const organizationOnly: Permission[] = [
    'project.manage',
    'agent.manage',
    'provider.manage',
    'secret.manage',
    'organization.manage',
    'platform.manage',
  ];
  if (organizationOnly.includes(permission) || projectId === undefined) return false;

  const membership = session.memberships.find((m) => m.project_id === projectId);
  if (!membership) return false;

  // A Developer can approve only when an Owner or Admin switched it on for them.
  if (permission === 'approval.grant' && membership.role === 'developer') {
    return membership.approval_grant_enabled;
  }
  return MEMBER_PERMISSIONS[membership.role].includes(permission);
}

/**
 * A Developer cannot approve a gate in a run they started (they may reject it). Owners and Admins may, so a team of
 * one Owner still works. Runs the system started (`started_by_user_id` null) are nobody's own.
 */
export function isSelfApproval(session: Session, run: Pick<WorkflowRun, 'project_id' | 'started_by_user_id'>): boolean {
  return effectiveRole(session, run.project_id) === 'developer' && run.started_by_user_id === session.user.id;
}
