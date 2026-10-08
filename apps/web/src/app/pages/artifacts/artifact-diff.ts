export interface DiffLine {
  kind: 'same' | 'added' | 'removed';
  text: string;
  /** 1-based line number in the older version, `null` for an added line. */
  before: number | null;
  /** 1-based line number in the newer version, `null` for a removed line. */
  after: number | null;
}

/** Pretty-printed content, one line per entry, so a diff reads like the structured view. */
export function toLines(content: unknown): string[] {
  return JSON.stringify(content, null, 2).split('\n');
}

// ponytail: O(n*m) table, fine for artifact-sized content. Swap for a diff library if artifacts grow large.
/** Line diff between two versions, as the longest common subsequence. */
export function diffLines(before: string[], after: string[]): DiffLine[] {
  const table = Array.from({ length: before.length + 1 }, () => new Array<number>(after.length + 1).fill(0));
  for (let i = before.length - 1; i >= 0; i--) {
    for (let j = after.length - 1; j >= 0; j--) {
      table[i][j] = before[i] === after[j] ? table[i + 1][j + 1] + 1 : Math.max(table[i + 1][j], table[i][j + 1]);
    }
  }

  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < before.length || j < after.length) {
    if (i < before.length && j < after.length && before[i] === after[j]) {
      out.push({ kind: 'same', text: before[i], before: i + 1, after: j + 1 });
      i++;
      j++;
    } else if (j >= after.length || (i < before.length && table[i + 1][j] >= table[i][j + 1])) {
      out.push({ kind: 'removed', text: before[i], before: i + 1, after: null });
      i++;
    } else {
      out.push({ kind: 'added', text: after[j], before: null, after: j + 1 });
      j++;
    }
  }
  return out;
}
