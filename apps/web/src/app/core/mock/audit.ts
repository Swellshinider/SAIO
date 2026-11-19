import { AgentProfile, Approval, AuditEvent, ProjectMemberDetail, WorkflowRunDetail } from '../models';

// Audit fixtures are derived from the records the scenario already holds, so every run, task and
// approval an event points at exists. Details are stand-ins for backend data and are not translated.

export interface AuditSource {
  organizationId: string;
  runs: WorkflowRunDetail[];
  approvals: Approval[];
  agents: AgentProfile[];
  members: ProjectMemberDetail[];
  /** Display names by user id. */
  names: Record<string, string>;
  /** Who switched approval grants on in the fixtures. */
  admin: { id: string; label: string };
}

type Draft = Omit<AuditEvent, 'id'>;

const NO_LINKS = { task_id: null, workflow_run_id: null, agent_run_id: null, model: null, details: [] };

/** The decision on an approval. Shared with the mock, which records one when a person decides. */
export function approvalDecided(a: Approval, actorLabel: string): Draft {
  return {
    ...NO_LINKS,
    organization_id: a.organization_id,
    project_id: a.project_id,
    actor: { kind: 'user', id: a.decided_by_user_id ?? '', label: actorLabel },
    action: `approval.${a.status}`,
    result: 'success',
    occurred_at: a.decided_at ?? a.requested_at,
    target: { kind: 'approval', id: a.id, label: a.operation },
    permission: 'approval.grant',
    reason: a.decision_reason,
    workflow_run_id: a.workflow_run_id,
    correlation_id: `corr-${a.id}-decided`,
    details: a.granted_persistence ? [{ key: 'persistence', value: a.granted_persistence, redacted: false }] : [],
  };
}

/** The Owner or Admin changed a Developer's approval switch. */
export function grantChanged(
  organizationId: string,
  m: ProjectMemberDetail,
  actor: { id: string; label: string },
  occurred_at: string,
): Draft {
  return {
    ...NO_LINKS,
    organization_id: organizationId,
    project_id: m.project_id,
    actor: { kind: 'user', ...actor },
    action: 'approval_grant.changed',
    result: 'success',
    occurred_at,
    target: { kind: 'user', id: m.user_id, label: m.display_name },
    permission: 'project.manage',
    reason: null,
    correlation_id: `corr-grant-${m.project_id}-${m.user_id}-${Date.parse(occurred_at)}`,
    details: [{ key: 'approval_grant_enabled', value: String(m.approval_grant_enabled), redacted: false }],
  };
}

export function auditFor(s: AuditSource): AuditEvent[] {
  const org = s.organizationId;
  const name = (id: string) => s.names[id] ?? id;
  const drafts: Draft[] = [];

  for (const run of s.runs) {
    const last = run.transitions.length - 1;
    run.transitions.forEach((t, i) => {
      // A person's moves and the state the run is in now: the engine's routine steps add only noise.
      if (t.actor.kind !== 'user' && i !== last) return;
      drafts.push({
        ...NO_LINKS,
        organization_id: org,
        project_id: run.project_id,
        actor: { kind: t.actor.kind, id: t.actor.id, label: t.actor.kind === 'user' ? name(t.actor.id) : t.actor.id },
        action: `workflow_run.${t.new_state.toLowerCase()}`,
        result: t.new_state === 'FAILED' ? 'failure' : 'success',
        occurred_at: t.occurred_at,
        target: { kind: 'workflow_run', id: run.id, label: run.id },
        permission: t.actor.kind === 'user' ? 'workflow.execute' : null,
        reason: t.reason,
        task_id: run.task_id,
        workflow_run_id: run.id,
        agent_run_id: t.agent_run_id,
        correlation_id: t.correlation_id,
        details: t.previous_state ? [{ key: 'previous_state', value: t.previous_state, redacted: false }] : [],
      });
    });
  }

  for (const a of s.approvals) {
    const run = s.runs.find((r) => r.id === a.workflow_run_id);
    const agentRun = run?.agent_runs.find((r) => r.id === a.requested_by_agent_run_id);
    drafts.push({
      ...NO_LINKS,
      organization_id: org,
      project_id: a.project_id,
      actor: { kind: 'agent', id: a.requested_by_agent_run_id, label: a.requested_by_role },
      action: 'approval.requested',
      result: 'success',
      occurred_at: a.requested_at,
      target: { kind: 'approval', id: a.id, label: a.operation },
      permission: null,
      reason: a.rationale,
      task_id: run?.task_id ?? null,
      workflow_run_id: a.workflow_run_id,
      agent_run_id: a.requested_by_agent_run_id,
      model: agentRun?.model ?? null,
      correlation_id: `corr-${a.id}-requested`,
      details: [
        { key: 'operation', value: a.operation, redacted: false },
        { key: 'risk_level', value: a.risk_level, redacted: false },
      ],
    });
    if (a.status !== 'pending') {
      drafts.push({ ...approvalDecided(a, name(a.decided_by_user_id ?? '')), task_id: run?.task_id ?? null });
    }
  }

  for (const agent of s.agents) {
    for (const v of agent.versions) {
      drafts.push({
        ...NO_LINKS,
        organization_id: org,
        project_id: null,
        actor: { kind: 'user', id: v.actor, label: v.actor },
        action: `agent_profile.${v.change}`,
        result: 'success',
        occurred_at: v.created_at,
        target: { kind: 'agent_profile', id: agent.id, label: agent.name },
        permission: 'agent.manage',
        reason: null,
        correlation_id: `corr-${agent.id}-v${v.version}`,
        details: [{ key: 'version', value: String(v.version), redacted: false }],
      });
    }
  }

  for (const m of s.members.filter((x) => x.role === 'developer' && x.approval_grant_enabled)) {
    drafts.push(grantChanged(org, m, s.admin, '2026-10-04T16:00:00Z'));
  }

  // Organization-level and denied events, so the filters and the redaction have something to show.
  // Only when the scenario holds data: an empty workspace has been audited for nothing yet.
  const run = s.runs[0];
  if (run) {
    drafts.push({
      ...NO_LINKS,
      organization_id: org,
      project_id: null,
      actor: { kind: 'user', ...s.admin },
      action: 'provider.credential.updated',
      result: 'success',
      occurred_at: '2026-10-05T07:45:00Z',
      target: { kind: 'provider', id: 'openai', label: 'openai' },
      permission: 'provider.manage',
      reason: 'Rotated after the quarterly review.',
      correlation_id: 'corr-provider-openai-rotate',
      details: [
        { key: 'previous_secret_ref', value: null, redacted: true },
        { key: 'new_secret_ref', value: null, redacted: true },
      ],
    });
    drafts.push({
      ...NO_LINKS,
      organization_id: org,
      project_id: run.project_id,
      actor: { kind: 'agent', id: `ar-${run.id}-explorer`, label: 'explorer' },
      action: 'tool.call',
      result: 'denied',
      occurred_at: '2026-10-05T08:41:00Z',
      target: { kind: 'tool', id: 'fs.write', label: 'fs.write' },
      permission: 'filesystem.write',
      reason: 'The explorer role is read-only by policy.',
      task_id: run.task_id,
      workflow_run_id: run.id,
      agent_run_id: `ar-${run.id}-explorer`,
      correlation_id: 'corr-tool-denied',
      details: [{ key: 'path', value: 'src/api/orders.ts', redacted: false }],
    });
  }

  return drafts
    .sort((a, b) => a.occurred_at.localeCompare(b.occurred_at))
    .map((d, i): AuditEvent => ({ ...d, id: `evt-${String(i + 1).padStart(4, '0')}` }))
    .reverse();
}
