import { WorkflowState } from '../../core/models';

export type Tone = 'success' | 'warning' | 'danger' | 'info';

const TONES: Partial<Record<WorkflowState, Tone>> = {
  COMPLETED: 'success',
  AWAITING_APPROVAL: 'warning',
  AWAITING_USER_DECISION: 'warning',
  PAUSED: 'warning',
  REWORK_REQUIRED: 'warning',
  BLOCKED: 'danger',
  FAILED: 'danger',
  ABORTED: 'danger',
};

/** Colour is never the only signal: every badge also carries the translated state name. */
export function stateTone(state: WorkflowState): Tone {
  return TONES[state] ?? 'info';
}
