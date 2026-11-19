import {
  AgentPermissions,
  AgentProfile,
  FlowNode,
  FlowReworkEdge,
  FlowSettings,
  ORG_CONCURRENCY_CAP,
  WorkflowDefinitionInput,
} from '../models';
import { FlowIssue, hasErrors, validateFlow } from './flow-validation';

const defaultSettings: FlowSettings = {
  max_concurrency: ORG_CONCURRENCY_CAP,
  budget_usd: 10,
  max_rework_loops: 3,
  mode: 'manual',
  default_on_failure: 'block',
};

const defaultSpawn: FlowNode['spawn'] = {
  policy: 'fixed',
  min_instances: 1,
  max_instances: 1,
  concurrency_cap: 1,
};

type NodeOverrides = Partial<Omit<FlowNode, 'spawn'>> & { spawn?: Partial<FlowNode['spawn']> };

const node = (id: string, depends_on: string[] = [], overrides: NodeOverrides = {}): FlowNode => {
  const { spawn, ...fields } = overrides;
  return {
    kind: 'integration',
    profile_id: null,
    timeout_seconds: 60,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: false,
    write_override: false,
    config: {},
    ...fields,
    id,
    depends_on,
    spawn: { ...defaultSpawn, ...spawn },
  };
};

const flow = (
  nodes: FlowNode[],
  rework_edges: FlowReworkEdge[] = [],
  settings: Partial<FlowSettings> = {},
): WorkflowDefinitionInput => ({
  name: 'flow',
  description: '',
  nodes,
  rework_edges,
  settings: { ...defaultSettings, ...settings },
});

const permissions = (
  filesystem: Partial<AgentPermissions['filesystem']> = {},
  git: Partial<AgentPermissions['git']> = {},
): AgentPermissions => ({
  filesystem: { read: true, write: false, delete: false, allowed_paths: [], ...filesystem },
  shell: { execute: false },
  git: { read: true, commit: false, push: false, ...git },
  network: { mode: 'disabled' },
  secrets: { mode: 'none' },
});

const profile = (
  id: string,
  role = 'worker',
  overrides: Partial<AgentProfile> = {},
): AgentProfile => ({
  id,
  name: id,
  description: '',
  role,
  version: 1,
  enabled: true,
  model_policy: { strategy: 'fixed', provider: 'mock', model: 'test', fallbacks: [] },
  instructions: { preset: '', custom: null },
  permissions: permissions(),
  limits: { max_turns: 3, max_runtime_seconds: 60, max_tool_calls: 10, max_instances: 4 },
  output_schema: '',
  updated_at: '',
  versions: [],
  project_overrides: [],
  ...overrides,
});

describe('validateFlow', () => {
  it('returns no issues for a clean flow and does not mutate its inputs', () => {
    const input = flow([node('done')]);
    const profiles = [profile('worker')];
    const before = JSON.stringify([input, profiles]);

    expect(validateFlow(input, profiles)).toEqual([]);
    expect(JSON.stringify([input, profiles])).toBe(before);
  });

  it('reports an empty flow and each invalid setting, then stops', () => {
    const issues = validateFlow(
      flow([], [], { max_rework_loops: 1.5, max_concurrency: ORG_CONCURRENCY_CAP + 1, budget_usd: Infinity }),
      [],
    );

    expect(issues).toEqual([
      { code: 'EMPTY_FLOW', severity: 'error', node_id: null, params: {} },
      { code: 'INVALID_SETTINGS', severity: 'error', node_id: null, params: { field: 'max_rework_loops' } },
      { code: 'INVALID_SETTINGS', severity: 'error', node_id: null, params: { field: 'max_concurrency' } },
      { code: 'INVALID_SETTINGS', severity: 'error', node_id: null, params: { field: 'budget_usd' } },
    ]);
  });

  it('reports each distinct forward cycle once and guards cycle traversal', () => {
    const issues = validateFlow(
      flow([node('a', ['b']), node('b', ['a']), node('c', ['d']), node('d', ['c'])]),
      [],
    );

    expect(issues.filter((issue) => issue.code === 'CYCLE').map((issue) => [issue.node_id, issue.params['path']])).toEqual([
      ['a', 'a > b > a'],
      ['c', 'c > d > c'],
    ]);
    expect(issues.find((issue) => issue.code === 'NO_TERMINAL')).toMatchObject({ node_id: null, params: {} });
  });

  it('orders errors before warnings, with flow-level issues and nodes in input order', () => {
    const disabled = profile('disabled', 'custom', { enabled: false });
    const issues = validateFlow(
      flow([
        node('b', ['a'], { kind: 'agent', profile_id: 'disabled' }),
        node('a', ['b'], { kind: 'agent', profile_id: null }),
      ]),
      [disabled],
    );

    expect(issues).toEqual([
      { code: 'NO_TERMINAL', severity: 'error', node_id: null, params: {} },
      { code: 'CYCLE', severity: 'error', node_id: 'b', params: { path: 'b > a > b' } },
      { code: 'MISSING_PROFILE', severity: 'error', node_id: 'a', params: { profile: '' } },
      { code: 'MISSING_PROFILE', severity: 'warning', node_id: 'b', params: { profile: 'disabled' } },
    ]);
  });

  it('validates rework bounds, endpoint existence, and ancestor direction', () => {
    const issues = validateFlow(
      flow(
        [node('a'), node('b', ['a']), node('c', ['b']), node('d', ['c'])],
        [
          { from: 'c', to: 'a', max_loops: 3 },
          { from: 'c', to: 'a', max_loops: 0 },
          { from: 'c', to: 'a', max_loops: 1.5 },
          { from: 'ghost', to: 'a', max_loops: 1 },
          { from: 'c', to: 'ghost', max_loops: 1 },
          { from: 'a', to: 'c', max_loops: 1 },
        ],
      ),
      [],
    );

    expect(issues.filter((issue) => issue.code === 'REWORK_UNBOUNDED').map((issue) => [issue.node_id, issue.params])).toEqual([
      ['a', { from: 'a', to: 'c', max_loops: 1, limit: 3 }],
      ['c', { from: 'c', to: 'a', max_loops: 0, limit: 3 }],
      ['c', { from: 'c', to: 'a', max_loops: 1.5, limit: 3 }],
      ['c', { from: 'c', to: 'ghost', max_loops: 1, limit: 3 }],
      ['ghost', { from: 'ghost', to: 'a', max_loops: 1, limit: 3 }],
    ]);
  });

  it('counts agent instances by stage against the lower concurrency limit', () => {
    const profiles = [profile('first', 'custom'), profile('second', 'custom')];
    const issues = validateFlow(
      flow([
        node('root'),
        node('first-node', ['root'], { kind: 'agent', profile_id: 'first', spawn: { max_instances: 2 } }),
        node('second-node', ['root'], { kind: 'agent', profile_id: 'second', spawn: { max_instances: 2 } }),
        node('done', ['first-node', 'second-node']),
      ], [], { max_concurrency: 3 }),
      profiles,
      4,
    );

    expect(issues.find((issue) => issue.code === 'CONCURRENCY_EXCEEDED')).toEqual({
      code: 'CONCURRENCY_EXCEEDED',
      severity: 'error',
      node_id: 'first-node',
      params: { stage: 2, total: 4, limit: 3 },
    });
  });

  it('blocks write permissions on read-only roles without an override', () => {
    const dangerousProfiles = [
      profile('write', 'reviewer', { permissions: permissions({ write: true }) }),
      profile('delete', 'planner', { permissions: permissions({ delete: true }) }),
      profile('commit', 'explorer', { permissions: permissions({}, { commit: true }) }),
      profile('push', 'reviewer', { permissions: permissions({}, { push: true }) }),
    ];
    const issues = validateFlow(
      flow(dangerousProfiles.map((item) => node(item.id, [], { kind: 'agent', profile_id: item.id }))),
      dangerousProfiles,
    );

    expect(issues.filter((issue) => issue.code === 'READ_ONLY_VIOLATION').map((issue) => issue.node_id)).toEqual([
      'write',
      'delete',
      'commit',
      'push',
    ]);
    expect(validateFlow(flow([node('override', [], {
      kind: 'agent', profile_id: 'write', write_override: true,
    })]), dangerousProfiles).some((issue) => issue.code === 'READ_ONLY_VIOLATION')).toBe(false);
  });

  it('warns on disconnected components using the first node of each component', () => {
    const issues = validateFlow(
      flow([node('a'), node('b', ['a']), node('c'), node('d'), node('e', ['d'])]),
      [],
    );

    expect(issues.filter((issue) => issue.code === 'DISCONNECTED')).toEqual([
      { code: 'DISCONNECTED', severity: 'warning', node_id: 'c', params: { components: 3 } },
      { code: 'DISCONNECTED', severity: 'warning', node_id: 'd', params: { components: 3 } },
    ]);
  });

  it('warns workers missing a planner, approval, or both among their ancestors', () => {
    const workerProfile = profile('worker');
    const plannerProfile = profile('planner', 'planner');
    const profiles = [workerProfile, plannerProfile];
    const worker = (id: string, depends_on: string[] = []) =>
      node(id, depends_on, { kind: 'agent', profile_id: 'worker' });
    const planner = node('plan', [], { kind: 'agent', profile_id: 'planner' });
    const approval = node('approval', ['plan'], { kind: 'human_approval' });
    const missingFor = (nodes: FlowNode[], id: string): string | undefined =>
      validateFlow(flow(nodes), profiles).find((issue) => issue.code === 'WORKER_WITHOUT_PLAN' && issue.node_id === id)
        ?.params['missing'] as string | undefined;

    expect(missingFor([worker('worker')], 'worker')).toBe('both');
    expect(missingFor([planner, worker('worker', ['plan'])], 'worker')).toBe('approval');
    expect(missingFor([node('gate', [], { kind: 'human_approval' }), worker('worker', ['gate'])], 'worker')).toBe('planner');
    expect(missingFor([planner, approval, worker('worker', ['approval'])], 'worker')).toBeUndefined();
  });

  it('distinguishes missing and disabled agent profiles', () => {
    const disabled = profile('disabled', 'custom', { enabled: false });
    const issues = validateFlow(
      flow([
        node('null-profile', [], { kind: 'agent', profile_id: null }),
        node('unknown-profile', [], { kind: 'agent', profile_id: 'unknown' }),
        node('disabled-profile', [], { kind: 'agent', profile_id: 'disabled' }),
      ]),
      [disabled],
    );

    expect(issues.filter((issue) => issue.code === 'MISSING_PROFILE')).toEqual([
      { code: 'MISSING_PROFILE', severity: 'error', node_id: 'null-profile', params: { profile: '' } },
      { code: 'MISSING_PROFILE', severity: 'error', node_id: 'unknown-profile', params: { profile: 'unknown' } },
      { code: 'MISSING_PROFILE', severity: 'warning', node_id: 'disabled-profile', params: { profile: 'disabled' } },
    ]);
  });

  it('validates spawn integers and profile instance limits for every node', () => {
    const limited = profile('limited', 'custom', { limits: {
      max_turns: 3,
      max_runtime_seconds: 60,
      max_tool_calls: 10,
      max_instances: 2,
    } });
    const issues = validateFlow(
      flow([
        node('min', [], { spawn: { min_instances: 0 } }),
        node('max', [], { spawn: { min_instances: 2, max_instances: 1 } }),
        node('cap', [], { spawn: { concurrency_cap: 0 } }),
        node('integer', [], { spawn: { min_instances: 1.5, max_instances: 2.5 } }),
        node('profile-limit', [], {
          kind: 'agent',
          profile_id: 'limited',
          spawn: { max_instances: 3 },
        }),
      ]),
      [limited],
    );

    expect(issues.filter((issue) => issue.code === 'INVALID_SPAWN').map((issue) => [issue.node_id, issue.params])).toEqual([
      ['min', { min: 0, max: 1, limit: 0 }],
      ['max', { min: 2, max: 1, limit: 0 }],
      ['cap', { min: 1, max: 1, limit: 0 }],
      ['integer', { min: 1.5, max: 2.5, limit: 0 }],
      ['profile-limit', { min: 1, max: 3, limit: 2 }],
    ]);
  });
});

describe('hasErrors', () => {
  it('returns true only when at least one issue is an error', () => {
    const warning: FlowIssue = { code: 'DISCONNECTED', severity: 'warning', node_id: 'b', params: { components: 2 } };
    const error: FlowIssue = { code: 'CYCLE', severity: 'error', node_id: 'a', params: { path: 'a > a' } };

    expect(hasErrors([])).toBe(false);
    expect(hasErrors([warning])).toBe(false);
    expect(hasErrors([warning, error])).toBe(true);
  });
});
