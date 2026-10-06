import { ApiErrorCode, Task, TERMINAL_STATES, WorkflowRun, asApiError } from '../../core/models';

/** A failed action, ready to translate: `key` is a catalog key, `reference` the correlation id. */
export interface TaskActionError {
  code: ApiErrorCode;
  key: string;
  params?: { count: number };
  reference: string;
}

/** Unfinished tasks `task` waits on. A task the actor cannot see counts, as it does for the backend. */
export function openBlockers(task: Task, tasks: readonly Task[]): number {
  return task.blocked_by.filter((id) => tasks.find((t) => t.id === id)?.status !== 'done').length;
}

export function hasActiveRun(taskId: string, runs: readonly WorkflowRun[]): boolean {
  return runs.some((r) => r.task_id === taskId && !TERMINAL_STATES.includes(r.state));
}

/**
 * Turns a rejection into something to show. The backend only sends a code; when a CONFLICT
 * is the known consequence of what the loaded data shows, say which rule it was.
 * `intent` is the status the person asked for, or `start` for a new workflow run, or `sync`.
 */
export function taskActionError(
  error: unknown,
  task: Task,
  intent: Task['status'] | 'start' | 'sync',
  tasks: readonly Task[],
  runs: readonly WorkflowRun[],
): TaskActionError {
  const api = asApiError(error) ?? { code: 'INTERNAL_ERROR' as const, correlation_id: '-', retryable: false };
  const base = { code: api.code, reference: api.correlation_id };
  if (api.code === 'CONFLICT') {
    const blockers = openBlockers(task, tasks);
    if ((intent === 'done' || intent === 'start') && hasActiveRun(task.id, runs)) {
      return { ...base, key: 'tasks.errors.activeRun' };
    }
    if ((intent === 'in_progress' || intent === 'start') && blockers > 0) {
      return { ...base, key: 'tasks.errors.blocked', params: { count: blockers } };
    }
  }
  return { ...base, key: `errors.${api.code}` };
}
