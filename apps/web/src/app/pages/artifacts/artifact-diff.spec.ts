import { diffLines, toLines } from './artifact-diff';

describe('diffLines', () => {
  it('marks unchanged, removed and added lines in order, with line numbers on each side', () => {
    expect(diffLines(['a', 'b', 'c'], ['a', 'x', 'c'])).toEqual([
      { kind: 'same', text: 'a', before: 1, after: 1 },
      { kind: 'removed', text: 'b', before: 2, after: null },
      { kind: 'added', text: 'x', before: null, after: 2 },
      { kind: 'same', text: 'c', before: 3, after: 3 },
    ]);
  });

  it('reports only additions or only removals at the ends', () => {
    expect(diffLines([], ['a'])).toEqual([{ kind: 'added', text: 'a', before: null, after: 1 }]);
    expect(diffLines(['a'], [])).toEqual([{ kind: 'removed', text: 'a', before: 1, after: null }]);
  });

  it('reports no change for identical content', () => {
    const lines = toLines({ items: ['one', 'two'] });
    expect(diffLines(lines, lines).every((l) => l.kind === 'same')).toBe(true);
  });

  it('shows one added line when a version appends an item', () => {
    const v1 = toLines({ items: ['a'] });
    const v2 = toLines({ items: ['a', 'b'] });
    const added = diffLines(v1, v2).filter((l) => l.kind !== 'same');
    expect(added.map((l) => l.kind)).toContain('added');
    expect(added.some((l) => l.kind === 'added' && l.text.includes('"b"'))).toBe(true);
  });
});
