import { WorkflowDefinitionInput } from '../models';

// CONTRACT STUB. Task `flow-editing` replaces the body.

/**
 * A readable YAML document for the flow, for the "Show definition" panel. Deterministic: keys in
 * a fixed order (`id`, `version`, `name`, `description`, `settings`, `nodes`, `rework_edges`),
 * two-space indent, one list item per node with `id`, `kind`, `profile` (or omitted), `depends_on`,
 * `spawn`, `timeout_seconds`, `on_failure`, `approval_required`, and `config` only when not empty.
 * Strings are double-quoted only when plain scalars would be ambiguous (empty, colon, hash, leading
 * dash, or looks like a number, boolean or null). No dependency: hand-written serializer.
 */
export function flowToYaml(flow: WorkflowDefinitionInput, meta?: { id: string; version: number }): string {
  void flow;
  void meta;
  return '';
}
