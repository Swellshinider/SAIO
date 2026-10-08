import { Artifact } from '../../core/models';

/** 16x16 stroke icon paths. A badge is never colour alone: each also carries a translated name. */
export const ICONS = {
  check: 'M3.5 8.5l3 3 6-7',
  lock: 'M4.7 7h6.6a1.2 1.2 0 0 1 1.2 1.2v4.1a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V8.2A1.2 1.2 0 0 1 4.7 7z M5.5 7V5.2a2.5 2.5 0 0 1 5 0V7',
  copy: 'M6 6h6.5v7.5H6z M4 10.5H3.5v-8H10V3',
  download: 'M8 2.5v7M5 7l3 3 3-3M3 12.5h10',
  back: 'M9.5 3.5L5 8l4.5 4.5',
} as const;

/** `sha256:4c1e9a07d2b8` stays readable in a table; the full value is in the title and the detail. */
export const shortHash = (hash: string): string => hash.slice(0, 'sha256:'.length + 8);

/** Every version of the same artifact, oldest first. */
export const versionsOf = (artifacts: Artifact[], lineageId: string): Artifact[] =>
  artifacts.filter((a) => a.lineage_id === lineageId).sort((a, b) => a.version - b.version);
