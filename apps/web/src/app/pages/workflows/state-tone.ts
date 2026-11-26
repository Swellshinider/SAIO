import { WorkflowNodeStatus, WorkflowState } from '../../core/models';
import { ContextLevel } from './context-usage';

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

/** Tone of a node status or context level; `neutral` is the quiet end of the scale. */
export type NodeTone = Tone | 'neutral';

const NODE_TONES: Record<WorkflowNodeStatus, NodeTone> = {
  pending: 'neutral',
  running: 'info',
  waiting: 'warning',
  succeeded: 'success',
  failed: 'danger',
  skipped: 'neutral',
};

export const nodeTone = (status: WorkflowNodeStatus): NodeTone => NODE_TONES[status];

const LEVEL_TONES: Record<ContextLevel, Tone> = { ok: 'success', warn: 'warning', crit: 'danger' };

export const levelTone = (level: ContextLevel): Tone => LEVEL_TONES[level];
