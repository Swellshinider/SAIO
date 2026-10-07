// Pure undo and redo for any value.

export interface FlowHistory<T> {
  past: T[];
  present: T;
  future: T[];
}

export const HISTORY_LIMIT = 100;

export function createHistory<T>(present: T): FlowHistory<T> {
  return { past: [], present, future: [] };
}

/**
 * Makes `next` the present and the old present the newest past entry; clears `future`.
 * Returns the same history when `next === present`. Keeps at most `HISTORY_LIMIT` past entries
 * (the oldest are dropped).
 */
export function commit<T>(history: FlowHistory<T>, next: T): FlowHistory<T> {
  if (next === history.present) return history;
  return {
    past: [...history.past, history.present].slice(-HISTORY_LIMIT),
    present: next,
    future: [],
  };
}

export function undo<T>(history: FlowHistory<T>): FlowHistory<T> {
  if (!canUndo(history)) return history;
  return {
    past: history.past.slice(0, -1),
    present: history.past[history.past.length - 1],
    future: [history.present, ...history.future],
  };
}

export function redo<T>(history: FlowHistory<T>): FlowHistory<T> {
  if (!canRedo(history)) return history;
  return {
    past: [...history.past, history.present].slice(-HISTORY_LIMIT),
    present: history.future[0],
    future: history.future.slice(1),
  };
}

export function canUndo<T>(history: FlowHistory<T>): boolean {
  return history.past.length > 0;
}

export function canRedo<T>(history: FlowHistory<T>): boolean {
  return history.future.length > 0;
}
