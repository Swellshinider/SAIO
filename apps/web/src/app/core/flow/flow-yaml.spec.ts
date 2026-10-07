import { FlowNode, WorkflowDefinitionInput } from '../models';
import { flowToYaml } from './flow-yaml';

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.values(value as Record<string, unknown>).forEach((child) => deepFreeze(child));
    Object.freeze(value);
  }
  return value;
}

function node(id: string, config: FlowNode['config'] = {}): FlowNode {
  return {
    id,
    kind: 'agent',
    profile_id: null,
    depends_on: [],
    spawn: { policy: 'fixed', min_instances: 1, max_instances: 1, concurrency_cap: 1 },
    timeout_seconds: 1800,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: false,
    write_override: false,
    config,
  };
}

function flow(nodes: FlowNode[]): WorkflowDefinitionInput {
  return {
    name: 'Simple',
    description: 'A flow',
    settings: {
      max_concurrency: 4,
      budget_usd: 12.5,
      max_rework_loops: 3,
      mode: 'manual',
      default_on_failure: 'block',
    },
    nodes,
    rework_edges: [],
  };
}

describe('flowToYaml', () => {
  it('serializes fields in a stable order with two-space indentation', () => {
    const input = deepFreeze(flow([{ ...node('start'), profile_id: 'worker' }]));
    expect(flowToYaml(input, deepFreeze({ id: 'demo', version: 2 }))).toBe(
      'id: demo\n' +
      'version: 2\n' +
      'name: Simple\n' +
      'description: A flow\n' +
      'settings:\n' +
      '  max_concurrency: 4\n' +
      '  budget_usd: 12.5\n' +
      '  max_rework_loops: 3\n' +
      '  mode: manual\n' +
      '  default_on_failure: block\n' +
      'nodes:\n' +
      '  - id: start\n' +
      '    kind: agent\n' +
      '    profile: worker\n' +
      '    depends_on: []\n' +
      '    spawn:\n' +
      '      policy: fixed\n' +
      '      min_instances: 1\n' +
      '      max_instances: 1\n' +
      '      concurrency_cap: 1\n' +
      '    timeout_seconds: 1800\n' +
      '    on_failure:\n' +
      '      action: block\n' +
      '      max_retries: 0\n' +
      '    approval_required: false\n' +
      'rework_edges: []\n',
    );
  });

  it('quotes ambiguous strings and omits empty metadata fields', () => {
    const values = ['yes', '123', '0x10', 'a: b', '#x', '-x', '', 'null'];
    const input = deepFreeze(flow([node('start', { options: values })]));
    const yaml = flowToYaml(input);
    expect(yaml).toContain('        - "yes"\n');
    expect(yaml).toContain('        - "123"\n');
    expect(yaml).toContain('        - "0x10"\n');
    expect(yaml).toContain('        - "a: b"\n');
    expect(yaml).toContain('        - "#x"\n');
    expect(yaml).toContain('        - "-x"\n');
    expect(yaml).toContain('        - ""\n');
    expect(yaml).toContain('        - "null"\n');
    expect(yaml.startsWith('name: Simple\n')).toBe(true);
    expect(yaml).not.toMatch(/^id: /m);
    expect(yaml).not.toMatch(/^version: /m);
  });

  it('emits populated rework edges and empty collections deterministically', () => {
    const input = deepFreeze({ ...flow([]), rework_edges: [{ from: 'review', to: 'worker', max_loops: 2 }] });
    expect(flowToYaml(input)).toContain(
      'nodes: []\nrework_edges:\n  - from: review\n    to: worker\n    max_loops: 2\n',
    );
  });
});
