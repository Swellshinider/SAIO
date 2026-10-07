import { FlowHistory, HISTORY_LIMIT, canRedo, canUndo, commit, createHistory, redo, undo } from './flow-history';

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.values(value as Record<string, unknown>).forEach((child) => deepFreeze(child));
    Object.freeze(value);
  }
  return value;
}

describe('flow history', () => {
  it('creates empty history for any value', () => {
    const value = deepFreeze({ value: 1 });
    expect(createHistory(value)).toEqual({ past: [], present: value, future: [] });
  });

  it('commits immutably, skips the same reference and clears redo history', () => {
    const start = deepFreeze<FlowHistory<string>>({ past: ['older'], present: 'now', future: ['next'] });
    expect(commit(start, 'now')).toBe(start);
    const committed = commit(start, 'new');
    expect(committed).toEqual({ past: ['older', 'now'], present: 'new', future: [] });
    expect(start).toEqual({ past: ['older'], present: 'now', future: ['next'] });
  });

  it('caps past history at HISTORY_LIMIT and drops the oldest value', () => {
    let history = deepFreeze(createHistory(0));
    for (let value = 1; value <= HISTORY_LIMIT + 1; value++) {
      history = deepFreeze(commit(history, value));
    }
    expect(history.present).toBe(HISTORY_LIMIT + 1);
    expect(history.past).toHaveLength(HISTORY_LIMIT);
    expect(history.past[0]).toBe(1);
    expect(history.past[HISTORY_LIMIT - 1]).toBe(HISTORY_LIMIT);
  });

  it('undoes and redoes without mutating the prior history', () => {
    const first = deepFreeze(createHistory('one'));
    const second = deepFreeze(commit(first, 'two'));
    const third = deepFreeze(commit(second, 'three'));
    const undone = deepFreeze(undo(third));
    expect(undone).toEqual({ past: ['one'], present: 'two', future: ['three'] });
    expect(third.present).toBe('three');
    const redone = redo(undone);
    expect(redone).toEqual({ past: ['one', 'two'], present: 'three', future: [] });
    expect(undone.present).toBe('two');
  });

  it('keeps identity when undo and redo are unavailable', () => {
    const empty = deepFreeze(createHistory('only'));
    expect(canUndo(empty)).toBe(false);
    expect(canRedo(empty)).toBe(false);
    expect(undo(empty)).toBe(empty);
    expect(redo(empty)).toBe(empty);
    const withPast = deepFreeze(commit(empty, 'next'));
    expect(canUndo(withPast)).toBe(true);
    expect(canRedo(withPast)).toBe(false);
  });
});
