import { AgentProfile, FlowNode, FlowNodeKind, WorkflowDefinitionInput } from '../models';
import { FlowDraft, addNode, ancestorsOf, connect, insertOnEdge, moveInStage, newNode, removeEdge, removeNode, updateNode } from './flow-ops';

function deepFreeze<T>(value: T): T {
  if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.values(value as Record<string, unknown>).forEach((child) => deepFreeze(child));
    Object.freeze(value);
  }
  return value;
}

const settings: WorkflowDefinitionInput['settings'] = {
  max_concurrency: 4,
  budget_usd: 10,
  max_rework_loops: 3,
  mode: 'manual',
  default_on_failure: 'block',
};

function node(id: string, depends_on: string[] = [], kind: FlowNodeKind = 'agent'): FlowNode {
  return {
    id,
    kind,
    profile_id: kind === 'agent' ? 'worker-profile' : null,
    depends_on,
    spawn: { policy: 'fixed', min_instances: 1, max_instances: 1, concurrency_cap: 1 },
    timeout_seconds: 1800,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: false,
    write_override: false,
    config: {},
  };
}

function flow(nodes: FlowNode[], rework_edges: FlowDraft['rework_edges'] = []): FlowDraft {
  return { name: 'Flow', description: '', nodes, rework_edges, settings: { ...settings } };
}

const profile: AgentProfile = {
  id: 'worker-profile',
  name: 'Worker',
  description: '',
  role: 'worker',
  version: 1,
  enabled: true,
  model_policy: { strategy: 'user_fixed', provider: 'openai', model: 'model', fallbacks: [] },
  instructions: { preset: 'worker', custom: null },
  permissions: {
    filesystem: { read: true, write: true, delete: false, allowed_paths: [] },
    shell: { execute: true },
    git: { read: true, commit: false, push: false },
    network: { mode: 'disabled' },
    secrets: { mode: 'none' },
  },
  limits: { max_turns: 10, max_runtime_seconds: 1800, max_tool_calls: 50, max_instances: 3 },
  output_schema: 'WorkerReport.v1',
  updated_at: '',
  versions: [],
  project_overrides: [],
};

describe('flow operations', () => {
  it('creates unique ids and kind defaults', () => {
    expect(newNode('agent', deepFreeze(profile), Object.freeze([])).id).toBe('worker');
    expect(newNode('agent', deepFreeze(profile), Object.freeze(['worker'])).id).toBe('worker-2');
    const worker = newNode('agent', deepFreeze(profile), Object.freeze(['worker', 'worker-2']));
    expect(worker.id).toBe('worker-3');
    expect(worker.profile_id).toBe(profile.id);
    expect(worker.spawn).toEqual({ policy: 'fixed', min_instances: 1, max_instances: 3, concurrency_cap: 3 });
    expect(worker.timeout_seconds).toBe(1800);
    expect(worker.on_failure).toEqual({ action: 'block', max_retries: 0 });
    expect(newNode('human_approval', null, Object.freeze([])).config).toEqual({ approvers: ['owner', 'admin'], expiry_hours: 24 });
    expect(newNode('test_pipeline', null, Object.freeze([])).config.commands).toHaveLength(1);
    expect(newNode('orchestrator_decision', null, Object.freeze([])).config.options).toHaveLength(2);
    expect(newNode('integration', null, Object.freeze([])).profile_id).toBeNull();
  });

  it('adds a node and replaces its dependencies only when afterId is supplied', () => {
    const input = deepFreeze(flow([node('first')]));
    const added = addNode(input, deepFreeze(node('next', ['old'])), 'first');
    expect(added).not.toBe(input);
    expect(added.nodes[1].depends_on).toEqual(['first']);
    expect(addNode(input, deepFreeze(node('next', ['old']))).nodes[1].depends_on).toEqual(['old']);
    expect(addNode(input, deepFreeze(node('next')), 'missing')).toBe(input);
  });

  it('connects forward edges and reports unknown, self, duplicate and cycle errors', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a']), node('c')]));
    const connected = connect(input, 'a', 'missing', deepFreeze({}));
    expect(connected.error).toBe('UNKNOWN_NODE');
    expect(connected.flow).toBe(input);
    expect(connect(input, 'a', 'a').error).toBe('SELF');
    expect(connect(input, 'a', 'b').error).toBe('DUPLICATE');
    expect(connect(input, 'b', 'a').error).toBe('CYCLE');

    const success = connect(input, 'b', 'c');
    expect(success.error).toBeNull();
    expect(success.flow.nodes[1].depends_on).toEqual(['a']);
  });

  it('adds bounded rework only to an ancestor', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a'])]));
    const result = connect(input, 'b', 'a', deepFreeze({ rework: true }));
    expect(result.error).toBeNull();
    expect(result.flow.rework_edges).toEqual([{ from: 'b', to: 'a', max_loops: 2 }]);
    expect(connect(deepFreeze(result.flow), 'b', 'a', deepFreeze({ rework: true })).error).toBe('DUPLICATE');
    expect(connect(input, 'a', 'b', deepFreeze({ rework: true })).error).toBe('NOT_BACK_EDGE');
  });

  it('inserts on an existing edge and leaves unknown edges alone', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a'])]));
    expect(insertOnEdge(input, 'missing', 'b', deepFreeze(node('x')))).toBe(input);
    expect(insertOnEdge(input, 'a', 'missing', deepFreeze(node('x')))).toBe(input);
    const inserted = insertOnEdge(input, 'a', 'b', deepFreeze(node('x', ['ignored'])));
    expect(inserted.nodes.map((item) => [item.id, item.depends_on])).toEqual([
      ['a', []], ['b', ['x']], ['x', ['a']],
    ]);
  });

  it('bridges dependents and drops rework edges touching a removed node', () => {
    const input = deepFreeze(flow(
      [node('a'), node('b', ['a']), node('c', ['a', 'b']), node('d', ['b', 'd'])],
      [{ from: 'b', to: 'a', max_loops: 2 }, { from: 'd', to: 'a', max_loops: 1 }],
    ));
    const result = removeNode(input, 'b');
    expect(result.nodes.map((item) => [item.id, item.depends_on])).toEqual([['a', []], ['c', ['a']], ['d', ['a']]]);
    expect(result.rework_edges).toEqual([{ from: 'd', to: 'a', max_loops: 1 }]);
    expect(removeNode(input, 'missing')).toBe(input);
  });

  it('removes forward or rework edges without changing the input', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a'])], [{ from: 'b', to: 'a', max_loops: 2 }]));
    expect(removeEdge(input, 'a', 'b').nodes[1].depends_on).toEqual([]);
    expect(removeEdge(input, 'b', 'a', true).rework_edges).toEqual([]);
    expect(removeEdge(input, 'x', 'y')).toBe(input);
  });

  it('shallow-merges node fields without allowing the id to change', () => {
    const input = deepFreeze(flow([node('a'), node('b')]));
    const updated = updateNode(input, 'a', deepFreeze({ timeout_seconds: 30, config: { options: ['yes'] } }));
    expect(updated.nodes[0].timeout_seconds).toBe(30);
    expect(updated.nodes[0].config).toEqual({ options: ['yes'] });
    expect(updateNode(input, 'missing', deepFreeze({ timeout_seconds: 30 }))).toBe(input);
  });

  it('moves only among same-stage nodes and stays put at stage boundaries', () => {
    const input = deepFreeze(flow([node('a'), node('c', ['a']), node('b'), node('d', ['b', 'ghost']), node('e', ['c'])]));
    expect(moveInStage(input, 'a', -1)).toBe(input);
    expect(moveInStage(input, 'e', 1)).toBe(input);
    expect(moveInStage(input, 'b', -1).nodes.map((item) => item.id)).toEqual(['b', 'c', 'a', 'd', 'e']);
    expect(moveInStage(input, 'c', 1).nodes.map((item) => item.id)).toEqual(['a', 'd', 'b', 'c', 'e']);
    const cycle = deepFreeze(flow([node('x', ['y']), node('y', ['x'])]));
    expect(() => moveInStage(cycle, 'x', -1)).not.toThrow();
    const unknownDependency = deepFreeze(flow([node('a'), node('u', ['ghost']), node('b')]));
    expect(moveInStage(unknownDependency, 'b', -1).nodes.map((item) => item.id)).toEqual(['a', 'b', 'u']);
  });

  it('returns all known ancestors, ignoring unknown ids and cycles', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a', 'missing']), node('c', ['b'])]));
    expect(ancestorsOf(input, 'c')).toEqual(new Set(['a', 'b']));
    expect(ancestorsOf(input, 'missing')).toEqual(new Set());
    const cycle = deepFreeze(flow([node('x', ['y']), node('y', ['x'])]));
    expect(ancestorsOf(cycle, 'x')).toEqual(new Set(['y']));
  });
});
