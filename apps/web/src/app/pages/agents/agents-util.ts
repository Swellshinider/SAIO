import { AgentPermissions, AgentProfile, FlowNode, Session } from '../../core/models';
import { hasPermission } from '../../core/permissions';

// UI gating only. The backend decides on every operation.

/** Owners and admins manage profiles and flows. */
export const canManageAgents = (session: Session): boolean => hasPermission(session, 'agent.manage');

/** Whoever may execute workflows, on any project, may run a simulation. */
export const canSimulate = (session: Session): boolean =>
  hasPermission(session, 'workflow.execute') ||
  session.memberships.some((m) => hasPermission(session, 'workflow.execute', m.project_id));

export interface SummaryText {
  key: string;
  params: Record<string, string>;
}

/** What an agent may do, in one line: a translation key plus its parameters. */
export function permissionSummary(p: AgentPermissions): SummaryText {
  const writes = p.filesystem.write || p.filesystem.delete || p.git.commit || p.git.push;
  if (!p.filesystem.read && !writes && !p.shell.execute) return { key: 'agents.summary.none', params: {} };
  if (!writes && !p.shell.execute) return { key: 'agents.summary.readOnly', params: {} };
  const paths = p.filesystem.allowed_paths.slice(0, 2).join(', ') || '—';
  return { key: p.shell.execute ? 'agents.summary.writesShell' : 'agents.summary.writes', params: { paths } };
}

/** The profile a node runs, or `null` for a control step, an unset profile or an unknown one. */
export function profileOf(node: FlowNode, profiles: readonly AgentProfile[]): AgentProfile | null {
  return node.kind === 'agent' ? (profiles.find((p) => p.id === node.profile_id) ?? null) : null;
}

/** A node that runs more than one instance in parallel. */
export const isMultiplied = (node: FlowNode): boolean => node.spawn.max_instances > 1;

/** "A", "B", ... "Z", "AA": the letter shown for the instance at `index`. */
export function instanceLetter(index: number): string {
  let n = index;
  let out = '';
  do {
    out = String.fromCharCode(65 + (n % 26)) + out;
    n = Math.floor(n / 26) - 1;
  } while (n >= 0);
  return out;
}
