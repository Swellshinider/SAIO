import { Priority, TaskStatus } from '../../core/models';
import { Tone } from '../workflows/state-tone';

/** `neutral` is an outlined badge with no colour of its own, for the quiet end of a scale. */
export type TaskTone = Tone | 'neutral';

const STATUS_TONES: Record<TaskStatus, TaskTone> = {
  open: 'neutral',
  in_progress: 'info',
  blocked: 'warning',
  done: 'success',
};

const PRIORITY_TONES: Record<Priority, TaskTone> = {
  low: 'neutral',
  medium: 'info',
  high: 'warning',
  critical: 'danger',
};

/** Colour is never the only signal: every badge also carries the translated name. */
export function statusTone(status: TaskStatus): TaskTone {
  return STATUS_TONES[status];
}

export function priorityTone(priority: Priority): TaskTone {
  return PRIORITY_TONES[priority];
}
