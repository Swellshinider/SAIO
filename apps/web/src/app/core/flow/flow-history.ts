// CONTRACT STUB. Task `flow-editing` replaces the bodies. Pure undo and redo for any value.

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
  void next;
  return history;
}

export function undo<T>(history: FlowHistory<T>): FlowHistory<T> {
  return history;
}

export function redo<T>(history: FlowHistory<T>): FlowHistory<T> {
  return history;
}

export function canUndo<T>(history: FlowHistory<T>): boolean {
  return history.past.length > 0;
}

export function canRedo<T>(history: FlowHistory<T>): boolean {
  return history.future.length > 0;
}
