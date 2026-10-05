import { AgentRun } from '../../core/models';

export type ContextLevel = 'ok' | 'warn' | 'crit';

/** Share of the context window in use, rounded to a whole percent. */
export function contextPercent(run: Pick<AgentRun, 'context_used' | 'context_window'>): number {
  return run.context_window > 0 ? Math.round((run.context_used / run.context_window) * 100) : 0;
}

/** Thresholds shown as ticks in the UI: 70% is near the limit, 90% is critical. */
export function contextLevel(percent: number): ContextLevel {
  return percent >= 90 ? 'crit' : percent >= 70 ? 'warn' : 'ok';
}

/** Native subscription clients report no cost. The UI says so instead of showing a price. */
export function isCostReported(run: Pick<AgentRun, 'auth_method'>): boolean {
  return run.auth_method !== 'NATIVE_SUBSCRIPTION';
}
