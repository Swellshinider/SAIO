import type { FlowNode, WorkflowDefinitionInput } from '../models';
import {
  SIM_PLAN_ITEMS,
  SIM_TIMING,
  approve,
  canKill,
  canSpawn,
  cancel,
  killInstance,
  pause,
  resume,
  spawnInstance,
  startRun,
  tick,
} from './flow-simulation';

interface NodeOptions {
  depends_on?: string[];
  kind?: FlowNode['kind'];
  policy?: FlowNode['spawn']['policy'];
  min?: number;
  max?: number;
  cap?: number;
}

const node = (id: string, options: NodeOptions = {}): FlowNode => {
  const max = options.max ?? 1;
  return {
    id,
    kind: options.kind ?? 'agent',
    profile_id: options.kind === undefined || options.kind === 'agent' ? 'worker' : null,
    depends_on: options.depends_on ?? [],
    spawn: {
      policy: options.policy ?? 'fixed',
      min_instances: options.min ?? 1,
      max_instances: max,
      concurrency_cap: options.cap ?? max,
    },
    timeout_seconds: 60,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: false,
    write_override: false,
    config: {},
  };
};

const flow = (nodes: FlowNode[], max_concurrency = 4): WorkflowDefinitionInput => ({
  name: 'test',
  description: '',
  nodes,
  rework_edges: [],
  settings: {
    max_concurrency,
    budget_usd: 10,
    max_rework_loops: 3,
    mode: 'manual',
    default_on_failure: 'block',
  },
});

function deepFreeze<T>(value: T): T {
  if (value && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.freeze(value);
    Object.values(value).forEach((child) => deepFreeze(child));
  }
  return value;
}

function runToEnd(input: WorkflowDefinitionInput, taskIndex = 0) {
  const definition = deepFreeze(input);
  let run = deepFreeze(startRun(definition, taskIndex));
  for (let i = 0; i < 50 && run.state === 'running'; i++) run = deepFreeze(tick(run, definition, 600));
  return run;
}

describe('flow simulation', () => {
  it('completes a linear flow through repeated immutable ticks', () => {
    const definition = deepFreeze(flow([
      node('a'),
      node('b', { kind: 'test_pipeline', depends_on: ['a'] }),
      node('c', { depends_on: ['b'] }),
    ]));
    let run = deepFreeze(startRun(definition, 0));
    for (let i = 0; i < 20 && run.state === 'running'; i++) run = deepFreeze(tick(run, definition, 600));

    expect(run.state).toBe('completed');
    expect(run.nodes.map(({ status }) => status)).toEqual(['succeeded', 'succeeded', 'succeeded']);
    expect(run.events[0]).toMatchObject({ seq: 1, at_ms: 0, type: 'run_started' });
    expect(run.events.at(-1)?.type).toBe('run_completed');
    expect(run.events.map(({ seq }) => seq)).toEqual(run.events.map((_, index) => index + 1));
    expect(run.events.map(({ at_ms }) => at_ms)).toEqual([...run.events.map(({ at_ms }) => at_ms)].sort((a, b) => a - b));
  });

  it('spawns at spawn_ms intervals when slots are free and keeps run-wide concurrency bounded', () => {
    const definition = deepFreeze(flow([node('worker', { max: 3 }), node('runner', { kind: 'test_pipeline' })], 2));
    let run = deepFreeze(startRun(definition, 0));
    run = deepFreeze(tick(run, definition, 0));
    let peak = run.nodes.reduce((count, item) => count + item.instances.filter(({ status }) => status === 'running').length, 0);
    for (let i = 0; i < 20 && run.state === 'running'; i++) {
      run = deepFreeze(tick(run, definition, 300));
      peak = Math.max(peak, run.nodes.reduce((count, item) => count + item.instances.filter(({ status }) => status === 'running').length, 0));
    }

    const spawns = run.events.filter(({ type, node_id }) => type === 'instance_spawned' && node_id === 'worker');
    expect(spawns.map(({ at_ms }) => at_ms)).toEqual([0, SIM_TIMING.node_ms, SIM_TIMING.node_ms + SIM_TIMING.spawn_ms]);
    expect(peak).toBeLessThanOrEqual(definition.settings.max_concurrency);
    expect(run.state).toBe('completed');
  });

  it('chooses targets from every spawn policy and forces non-agent nodes to one', () => {
    const definition = deepFreeze(flow([
      node('fixed', { policy: 'fixed', min: 1, max: 4 }),
      node('orchestrated', { policy: 'orchestrator', min: 2, max: 4 }),
      node('per_plan', { policy: 'per_plan_item', min: 1, max: 2 }),
      node('per_plan_min', { policy: 'per_plan_item', min: 4, max: 6 }),
      node('conditional', { policy: 'conditional', min: 2, max: 4 }),
      node('control', { kind: 'join', policy: 'fixed', min: 1, max: 4 }),
    ]));
    const targets = (taskIndex: number) => startRun(definition, taskIndex).nodes.map(({ target }) => target);

    expect(targets(1)).toEqual([4, 3, Math.min(SIM_PLAN_ITEMS, 2), 4, 2, 1]);
    expect(targets(2)[1]).toBe(4);
  });

  it('waits at an approval gate, then resumes its dependent node after approval', () => {
    const definition = deepFreeze(flow([
      node('approval', { kind: 'human_approval' }),
      node('worker', { depends_on: ['approval'] }),
    ]));
    let run = deepFreeze(startRun(definition, 0));
    run = deepFreeze(tick(run, definition, SIM_TIMING.gate_ms - 1));
    expect(run.state).toBe('running');
    run = deepFreeze(tick(run, definition, 1));
    expect(run.state).toBe('waiting_approval');
    expect(run.approval_node_id).toBe('approval');
    expect(run.events.at(-1)?.type).toBe('approval_requested');

    run = deepFreeze(approve(run));
    expect(run.state).toBe('running');
    expect(run.nodes[0].status).toBe('succeeded');
    run = deepFreeze(tick(run, definition, 0));
    run = deepFreeze(tick(run, definition, SIM_TIMING.node_ms));
    expect(run.state).toBe('completed');
    expect(run.nodes[1].status).toBe('succeeded');
  });

  it('pauses time-driven progress and resumes from the same elapsed time', () => {
    const definition = deepFreeze(flow([node('worker')]));
    let run = deepFreeze(tick(deepFreeze(startRun(definition, 0)), definition, 0));
    const pausedAt = run.elapsed_ms;
    run = deepFreeze(pause(run));
    run = deepFreeze(tick(run, definition, SIM_TIMING.node_ms * 2));
    expect(run.state).toBe('paused');
    expect(run.elapsed_ms).toBe(pausedAt);
    run = deepFreeze(resume(run));
    run = deepFreeze(tick(run, definition, SIM_TIMING.node_ms));
    expect(run.state).toBe('completed');
  });

  it('cancels live nodes and instances while leaving pending nodes alone', () => {
    const definition = deepFreeze(flow([node('worker'), node('later', { depends_on: ['worker'] })]));
    let run = deepFreeze(tick(deepFreeze(startRun(definition, 0)), definition, 0));
    run = deepFreeze(cancel(run));

    expect(run.state).toBe('cancelled');
    expect(run.nodes.map(({ status }) => status)).toEqual(['cancelled', 'pending']);
    expect(run.nodes[0].instances[0].status).toBe('cancelled');
    expect(run.events.at(-1)?.type).toBe('run_cancelled');
  });

  it('reports spawn and kill blocks and logs manual instance changes', () => {
    const definition = deepFreeze(flow([node('worker', { policy: 'conditional', min: 1, max: 3 })], 3));
    const untouched = deepFreeze(startRun(definition, 0));
    expect(canKill(untouched, definition, 'worker')).toBe('NO_INSTANCE');
    expect(canSpawn(deepFreeze(pause(untouched)), definition, 'worker')).toBe('NOT_RUNNING');
    expect(canSpawn(untouched, definition, 'missing')).toBe('NO_INSTANCE');

    let run = deepFreeze(tick(untouched, definition, 0));
    expect(canSpawn(run, definition, 'worker')).toBeNull();
    expect(canKill(run, definition, 'worker')).toBe('AT_MIN');
    run = deepFreeze(spawnInstance(run, definition, 'worker'));
    expect(run.nodes[0].target).toBe(2);
    expect(run.nodes[0].instances.map(({ index }) => index)).toEqual([0, 1]);
    expect(run.events.at(-1)).toMatchObject({ type: 'instance_spawned', params: { instance: 2, count: 2 } });
    expect(canKill(run, definition, 'worker')).toBeNull();

    run = deepFreeze(spawnInstance(run, definition, 'worker'));
    expect(run.nodes[0].target).toBe(3);
    expect(run.events.at(-1)).toMatchObject({ type: 'instance_spawned', params: { instance: 3, count: 3 } });
    run = deepFreeze(killInstance(run, definition, 'worker'));
    expect(run.nodes[0].target).toBe(2);
    expect(run.nodes[0].instances[2].status).toBe('cancelled');
    expect(run.events.at(-1)).toMatchObject({ type: 'instance_killed', params: { instance: 3, count: 2 } });
    run = deepFreeze(killInstance(run, definition, 'worker'));
    expect(canKill(run, definition, 'worker')).toBe('AT_MIN');
  });

  it('returns each remaining block reason and null when the operation is allowed', () => {
    const single = deepFreeze(flow([node('single')]));
    const multiplied = deepFreeze(flow([node('worker', { min: 2, max: 2 })], 2));
    const capped = deepFreeze(flow([node('worker', { min: 1, max: 2 })], 1));
    const atMax = deepFreeze(flow([node('worker', { min: 1, max: 2 })], 2));

    let run = deepFreeze(tick(deepFreeze(startRun(single, 0)), single, 0));
    expect(canSpawn(run, single, 'single')).toBe('NOT_MULTIPLIED');
    run = deepFreeze(tick(deepFreeze(startRun(multiplied, 0)), multiplied, SIM_TIMING.spawn_ms));
    expect(canKill(run, multiplied, 'worker')).toBe('AT_MIN');
    run = deepFreeze(tick(deepFreeze(startRun(capped, 0)), capped, 0));
    expect(canSpawn(run, capped, 'worker')).toBe('CONCURRENCY');
    run = deepFreeze(tick(deepFreeze(startRun(atMax, 0)), atMax, SIM_TIMING.spawn_ms));
    expect(canSpawn(run, atMax, 'worker')).toBe('AT_MAX');
  });

  it('produces identical output for identical inputs', () => {
    const definition = deepFreeze(flow([node('a'), node('b', { depends_on: ['a'] })]));
    expect(runToEnd(definition, 3)).toEqual(runToEnd(definition, 3));
  });
});
