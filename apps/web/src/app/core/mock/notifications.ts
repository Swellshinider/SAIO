import {
  Approval,
  Notification,
  NOTIFICATION_CHANNELS,
  NOTIFICATION_KINDS,
  NotificationPreference,
  Provider,
  WorkflowRunDetail,
} from '../models';

// Notification fixtures are derived from the records the scenario already holds, so every approval, run and
// provider a notification points at exists. Titles and descriptions stand in for backend data and are not translated.

export interface NotificationSource {
  organizationId: string;
  runs: WorkflowRunDetail[];
  approvals: Approval[];
  providers: Provider[];
}

const HOUR = 3_600_000;

/** In-app on for every kind; the other channels have no adapter yet. */
export function defaultPreferences(): NotificationPreference[] {
  return NOTIFICATION_KINDS.map((kind) => ({
    kind,
    channels: Object.fromEntries(NOTIFICATION_CHANNELS.map((c) => [c, c === 'in_app'])) as NotificationPreference['channels'],
  }));
}

const words = (value: string) => value.replace(/_/g, ' ');

/** Newest first. Ages are relative to now so the inbox always reads as recent. */
export function notificationsFor(s: NotificationSource): Notification[] {
  const items: Notification[] = [];
  const add = (hoursAgo: number, read: boolean, n: Omit<Notification, 'id' | 'organization_id' | 'created_at' | 'read_at'>) => {
    const created = Date.now() - hoursAgo * HOUR;
    items.push({
      ...n,
      id: `n-${String(items.length + 1).padStart(2, '0')}`,
      organization_id: s.organizationId,
      created_at: new Date(created).toISOString(),
      read_at: read ? new Date(created + HOUR / 2).toISOString() : null,
    });
  };

  s.approvals
    .filter((a) => a.status === 'pending')
    .forEach((a, i) =>
      add(1 + i * 2, false, {
        project_id: a.project_id,
        kind: 'approval_required',
        title: `Approval needed: ${words(a.operation)}`,
        description: a.rationale,
        target: { kind: 'approval', id: a.id, label: `Approval ${a.id}` },
      }),
    );

  s.providers
    .filter((p) => p.diagnostics.authenticated === 'fail')
    .forEach((p) =>
      add(3, false, {
        project_id: null,
        kind: 'provider_auth_required',
        title: `${p.name} needs authentication`,
        description: 'The connection is not signed in. Agents that use it will fail until it is.',
        target: { kind: 'provider', id: p.id, label: `Provider ${p.name}` },
      }),
    );

  let age = 14;
  for (const run of s.runs) {
    const reason = run.transitions.at(-1)?.reason ?? '';
    const target = { kind: 'workflow_run' as const, id: run.id, label: `Workflow run ${run.id}` };
    if (run.state === 'BLOCKED' || run.state === 'AWAITING_USER_DECISION') {
      add((age += 2), false, {
        project_id: run.project_id, kind: 'workflow_blocked', title: `Workflow run ${run.id} is blocked`, description: reason, target,
      });
    } else if (run.state === 'FAILED') {
      add((age += 2), false, {
        project_id: run.project_id, kind: 'workflow_failed', title: `Workflow run ${run.id} failed`, description: reason, target,
      });
      const conflict = run.failures.find((f) => f.category === 'MERGE_CONFLICT');
      if (conflict) {
        add(age + 1, true, {
          project_id: run.project_id, kind: 'merge_conflict', title: `Merge conflict in ${run.id}`, description: conflict.summary, target,
        });
      }
    } else if (run.state === 'COMPLETED') {
      add((age += 6), true, {
        project_id: run.project_id,
        kind: 'workflow_completed',
        title: `Workflow run ${run.id} completed`,
        description: 'All steps succeeded.',
        target,
      });
      add(age - 1, true, {
        project_id: run.project_id,
        kind: 'pull_request_created',
        title: `Pull request opened for ${run.task_id}`,
        description: 'The integrated branch was pushed and a pull request was created.',
        target,
      });
    }
  }

  const active = s.runs.find((r) => r.state === 'IMPLEMENTING' || r.state === 'TESTING');
  if (active) {
    const max = active.budget.max_cost_usd;
    add(26, false, {
      project_id: active.project_id,
      kind: 'budget_threshold',
      title: 'Run budget 80% reached',
      description: `Run ${active.id} has used $${(max * 0.8).toFixed(2)} of its $${max.toFixed(2)} budget.`,
      target: { kind: 'workflow_run', id: active.id, label: `Workflow run ${active.id}` },
    });
  }
  if (s.runs.length) {
    add(52, true, {
      project_id: null,
      kind: 'budget_threshold',
      title: 'Monthly budget 50% reached',
      description: 'The organization has used $412 of its $800 monthly budget.',
      target: { kind: 'organization', id: s.organizationId, label: 'Organization budget' },
    });
  }

  return items.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
}
