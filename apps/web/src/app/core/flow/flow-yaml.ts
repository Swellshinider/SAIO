import { FlowNode, WorkflowDefinitionInput } from '../models';

/**
 * A readable YAML document for the flow, for the "Show definition" panel. Deterministic: keys in
 * a fixed order (`id`, `version`, `name`, `description`, `settings`, `nodes`, `rework_edges`),
 * two-space indent, one list item per node with `id`, `kind`, `profile` (or omitted), `depends_on`,
 * `spawn`, `timeout_seconds`, `on_failure`, `approval_required`, and `config` only when not empty.
 * Strings are double-quoted only when plain scalars would be ambiguous (empty, colon, hash, leading
 * dash, or looks like a number, boolean or null). No dependency: hand-written serializer.
 */
export function flowToYaml(flow: WorkflowDefinitionInput, meta?: { id: string; version: number }): string {
  const lines: string[] = [];
  if (meta) lines.push(`id: ${yamlString(meta.id)}`, `version: ${meta.version}`);
  lines.push(`name: ${yamlString(flow.name)}`, `description: ${yamlString(flow.description)}`, 'settings:');
  lines.push(`  max_concurrency: ${flow.settings.max_concurrency}`);
  lines.push(`  budget_usd: ${flow.settings.budget_usd}`);
  lines.push(`  max_rework_loops: ${flow.settings.max_rework_loops}`);
  lines.push(`  mode: ${yamlString(flow.settings.mode)}`);
  lines.push(`  default_on_failure: ${yamlString(flow.settings.default_on_failure)}`);

  if (flow.nodes.length === 0) {
    lines.push('nodes: []');
  } else {
    lines.push('nodes:');
    for (const node of flow.nodes) writeNode(lines, node);
  }

  if (flow.rework_edges.length === 0) {
    lines.push('rework_edges: []');
  } else {
    lines.push('rework_edges:');
    for (const edge of flow.rework_edges) {
      lines.push(`  - from: ${yamlString(edge.from)}`);
      lines.push(`    to: ${yamlString(edge.to)}`);
      lines.push(`    max_loops: ${edge.max_loops}`);
    }
  }
  return `${lines.join('\n')}\n`;
}

function writeNode(lines: string[], node: FlowNode): void {
  lines.push(`  - id: ${yamlString(node.id)}`, `    kind: ${yamlString(node.kind)}`);
  if (node.profile_id !== null) lines.push(`    profile: ${yamlString(node.profile_id)}`);
  writeStringList(lines, 4, 'depends_on', node.depends_on);
  lines.push('    spawn:');
  lines.push(`      policy: ${yamlString(node.spawn.policy)}`);
  lines.push(`      min_instances: ${node.spawn.min_instances}`);
  lines.push(`      max_instances: ${node.spawn.max_instances}`);
  lines.push(`      concurrency_cap: ${node.spawn.concurrency_cap}`);
  lines.push(`    timeout_seconds: ${node.timeout_seconds}`);
  lines.push('    on_failure:');
  lines.push(`      action: ${yamlString(node.on_failure.action)}`);
  lines.push(`      max_retries: ${node.on_failure.max_retries}`);
  lines.push(`    approval_required: ${node.approval_required}`);

  const config = node.config;
  const fields: [string, number | readonly string[]][] = [];
  if (config.approvers !== undefined) fields.push(['approvers', config.approvers]);
  if (config.expiry_hours !== undefined) fields.push(['expiry_hours', config.expiry_hours]);
  if (config.commands !== undefined) fields.push(['commands', config.commands]);
  if (config.options !== undefined) fields.push(['options', config.options]);
  if (fields.length === 0) return;
  lines.push('    config:');
  for (const [field, value] of fields) {
    if (typeof value === 'number') lines.push(`      ${field}: ${value}`);
    else writeStringList(lines, 6, field, value);
  }
}

function writeStringList(lines: string[], indent: number, key: string, values: readonly string[]): void {
  const spaces = ' '.repeat(indent);
  if (values.length === 0) {
    lines.push(`${spaces}${key}: []`);
    return;
  }
  lines.push(`${spaces}${key}:`);
  for (const value of values) lines.push(`${spaces}  - ${yamlString(value)}`);
}

function yamlString(value: string): string {
  const ambiguous =
    value.length === 0 ||
    value.trim() !== value ||
    value.includes(':') ||
    value.includes('#') ||
    /^[-?:,[\]{}&*!|>'"%@`]/.test(value) ||
    /^(?:y|yes|n|no|true|false|on|off|null|~)$/i.test(value) ||
    /^[+-]?(?:0[xX][0-9a-fA-F_]+|0[oO][0-7_]+|0[bB][01_]+|(?:[0-9][0-9_]*(?:\.[0-9_]*)?|\.[0-9][0-9_]*)(?:[eE][+-]?[0-9]+)?)$/.test(value) ||
    /^[+-]?\.(?:inf|nan)$/i.test(value);
  return ambiguous ? JSON.stringify(value) ?? '""' : value;
}
