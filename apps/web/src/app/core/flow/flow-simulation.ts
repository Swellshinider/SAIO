import type { FlowNode, WorkflowDefinitionInput } from '../models';

// CONTRACT STUB. Task `flow-engine` replaces the bodies. Types and signatures are fixed.
// A deterministic, pure state machine. Nothing executes: it only animates a flow for the UI.
// Every function returns a new `SimRun` and never mutates its input. Time only moves through `tick`.

export type SimNodeStatus = 'pending' | 'running' | 'waiting' | 'succeeded' | 'failed' | 'skipped' | 'cancelled';
export type SimRunState = 'running' | 'paused' | 'waiting_approval' | 'completed' | 'cancelled';

export interface SimInstance {
  /** Zero-based and never reused: a killed instance keeps its slot. */
  index: number;
  status: 'running' | 'succeeded' | 'cancelled';
}

export interface SimNode {
  id: string;
  status: SimNodeStatus;
  /** Instances created so far. Empty until the node starts. */
  instances: SimInstance[];
  /** Instances this node will create in total. */
  target: number;
}

export type SimEventType =
  | 'run_started'
  | 'node_started'
  | 'instance_spawned'
  | 'instance_killed'
  | 'node_succeeded'
  | 'approval_requested'
  | 'approval_granted'
  | 'run_paused'
  | 'run_resumed'
  | 'run_cancelled'
  | 'run_completed';

/** `params` feed a translated log line, for example `{ instance: 3, count: 4 }`. */
export interface SimEvent {
  seq: number;
  at_ms: number;
  type: SimEventType;
  node_id: string | null;
  params: Record<string, string | number>;
}

export interface SimRun {
  state: SimRunState;
  elapsed_ms: number;
  nodes: SimNode[];
  events: SimEvent[];
  /** The approval gate the run is waiting on, `null` otherwise. */
  approval_node_id: string | null;
}

/** Why a spawn or kill is not allowed right now. `null` means allowed. */
export type SimBlock = 'NOT_RUNNING' | 'NOT_MULTIPLIED' | 'AT_MAX' | 'AT_MIN' | 'CONCURRENCY' | 'NO_INSTANCE';

/** Simulated durations in ms, at speed 1. */
export const SIM_TIMING = { spawn_ms: 600, node_ms: 1800, gate_ms: 400 } as const;
/** Plan items a task is assumed to have, for the `per_plan_item` policy (clamped to min and max). */
export const SIM_PLAN_ITEMS = 3;

/**
 * Starts a run: state `running`, every node `pending`, `target` per node from its spawn policy:
 * `fixed` = `max_instances`; `orchestrator` = `min + (taskIndex % (max - min + 1))`; `per_plan_item` =
 * `SIM_PLAN_ITEMS` clamped to `[min, max]`; `conditional` = `min_instances`. Non-agent kinds always 1.
 * First event is `run_started`. Entry nodes (no `depends_on`) start on the first `tick`.
 */
export function startRun(flow: WorkflowDefinitionInput, taskIndex: number): SimRun {
  const run: SimRun = {
    state: 'running',
    elapsed_ms: 0,
    nodes: flow.nodes.map((node) => ({ id: node.id, status: 'pending', instances: [], target: targetFor(node, taskIndex) })),
    events: [],
    approval_node_id: null,
  };
  return log(run, 'run_started');
}

/**
 * Advances simulated time by `dt_ms` (no-op unless `running`, or `waiting_approval` for elapsed time only).
 * A node starts when every dependency has succeeded; it spawns one instance per `SIM_TIMING.spawn_ms`, never
 * pushing the running instances of the whole run above `flow.settings.max_concurrency`, and succeeds
 * `SIM_TIMING.node_ms` after its last instance spawned. A `human_approval` node moves the run to
 * `waiting_approval` and waits for `approve`. When every node has succeeded the state is `completed`.
 * Rework edges are drawn but never taken by the simulation.
 */
export function tick(run: SimRun, flow: WorkflowDefinitionInput, dt_ms: number): SimRun {
  if (run.state === 'waiting_approval') {
    return { ...run, elapsed_ms: run.elapsed_ms + elapsed(dt_ms) };
  }
  if (run.state !== 'running') return run;

  const end = run.elapsed_ms + elapsed(dt_ms);
  let next = run;
  while (next.state === 'running') {
    next = startReady(next, flow);
    next = processAtTime(next, flow);
    if (next.state === 'waiting_approval') return { ...next, elapsed_ms: end };
    next = completeRunIfReady(next);
    if (next.state !== 'running') return next;

    const due = nextDueTime(next, flow);
    if (due === null || due > end) return { ...next, elapsed_ms: end };
    next = { ...next, elapsed_ms: Math.max(next.elapsed_ms, due) };
  }
  return next;
}

/** `running` to `paused`. Anything else is returned unchanged. */
export function pause(run: SimRun): SimRun {
  return run.state === 'running' ? log({ ...run, state: 'paused' }, 'run_paused') : run;
}

/** `paused` to `running`. Anything else is returned unchanged. */
export function resume(run: SimRun): SimRun {
  return run.state === 'paused' ? log({ ...run, state: 'running' }, 'run_resumed') : run;
}

/** Any live state to `cancelled`; running and waiting nodes and instances become `cancelled`. */
export function cancel(run: SimRun): SimRun {
  if (run.state === 'completed' || run.state === 'cancelled') return run;
  const next: SimRun = {
    ...run,
    state: 'cancelled',
    approval_node_id: null,
    nodes: run.nodes.map((node) => ({
      ...node,
      status: node.status === 'running' || node.status === 'waiting' ? 'cancelled' : node.status,
      instances: node.instances.map((instance) =>
        instance.status === 'running' ? { ...instance, status: 'cancelled' } : instance,
      ),
    })),
  };
  return log(next, 'run_cancelled');
}

/** Grants the pending gate: its node succeeds and the run goes back to `running`. No-op without a pending gate. */
export function approve(run: SimRun): SimRun {
  if (run.state !== 'waiting_approval' || run.approval_node_id === null) return run;
  const node = run.nodes.find(({ id }) => id === run.approval_node_id);
  if (!node) return run;
  let next = updateNode(run, node.id, (current) => ({
    ...current,
    status: 'succeeded',
    instances: current.instances.map((instance) =>
      instance.status === 'running' ? { ...instance, status: 'succeeded' } : instance,
    ),
  }));
  next = { ...next, state: 'running', approval_node_id: null };
  next = log(next, 'approval_granted', node.id);
  return log(next, 'node_succeeded', node.id);
}

/** Whether `spawnInstance` may add an instance to `nodeId` now. `null` means yes. */
export function canSpawn(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimBlock | null {
  if (run.state !== 'running') return 'NOT_RUNNING';
  const definition = flow.nodes.find(({ id }) => id === nodeId);
  if (!definition) return 'NO_INSTANCE';
  if (definition.kind !== 'agent' || definition.spawn.max_instances <= 1) return 'NOT_MULTIPLIED';
  const node = run.nodes.find(({ id }) => id === nodeId);
  if (!node || node.status !== 'running') return 'NO_INSTANCE';
  if (node.instances.length >= node.target && node.target >= definition.spawn.max_instances) return 'AT_MAX';
  return hasCapacity(run, flow, nodeId) ? null : 'CONCURRENCY';
}

/** Whether `killInstance` may cancel an instance of `nodeId` now. `null` means yes. AT_MIN when it would drop below `min_instances`. */
export function canKill(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimBlock | null {
  if (run.state !== 'running') return 'NOT_RUNNING';
  const definition = flow.nodes.find(({ id }) => id === nodeId);
  if (!definition) return 'NO_INSTANCE';
  if (definition.kind !== 'agent' || definition.spawn.max_instances <= 1) return 'NOT_MULTIPLIED';
  const node = run.nodes.find(({ id }) => id === nodeId);
  if (!node || node.status !== 'running' || !node.instances.some(({ status }) => status === 'running')) {
    return 'NO_INSTANCE';
  }
  return node.target - 1 < definition.spawn.min_instances ? 'AT_MIN' : null;
}

/** Adds one running instance (and raises `target` when the node already created all of them). No-op when `canSpawn` is not null. */
export function spawnInstance(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimRun {
  if (canSpawn(run, flow, nodeId) !== null) return run;
  const node = run.nodes.find(({ id }) => id === nodeId)!;
  const target = node.instances.length >= node.target ? node.target + 1 : node.target;
  return addInstance(run, nodeId, target);
}

/** Cancels the newest running instance. `target` drops by one so the node can still finish. No-op when `canKill` is not null. */
export function killInstance(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimRun {
  if (canKill(run, flow, nodeId) !== null) return run;
  const node = run.nodes.find(({ id }) => id === nodeId)!;
  let index = -1;
  for (let i = node.instances.length - 1; i >= 0; i--) {
    if (node.instances[i].status === 'running') {
      index = i;
      break;
    }
  }
  if (index < 0) return run;
  const instance = node.instances[index];
  const target = node.target - 1;
  const next = updateNode(run, nodeId, (current) => ({
    ...current,
    target,
    instances: current.instances.map((item, i) => i === index ? { ...item, status: 'cancelled' } : item),
  }));
  return log(next, 'instance_killed', nodeId, { instance: instance.index + 1, count: target });
}

function elapsed(dt_ms: number): number {
  return Number.isFinite(dt_ms) ? Math.max(0, dt_ms) : 0;
}

function targetFor(node: FlowNode, taskIndex: number): number {
  if (node.kind !== 'agent') return 1;
  const { min_instances: min, max_instances: max, policy } = node.spawn;
  switch (policy) {
    case 'fixed': return max;
    case 'orchestrator': return min + (taskIndex % (max - min + 1));
    case 'per_plan_item': return Math.min(max, Math.max(min, SIM_PLAN_ITEMS));
    case 'conditional': return min;
  }
}

function log(
  run: SimRun,
  type: SimEventType,
  node_id: string | null = null,
  params: Record<string, string | number> = {},
): SimRun {
  return {
    ...run,
    events: [...run.events, { seq: run.events.length + 1, at_ms: run.elapsed_ms, type, node_id, params }],
  };
}

function updateNode(run: SimRun, id: string, update: (node: SimNode) => SimNode): SimRun {
  return { ...run, nodes: run.nodes.map((node) => node.id === id ? update(node) : node) };
}

function runningCount(run: SimRun): number {
  return run.nodes.reduce((count, node) => count + node.instances.filter(({ status }) => status === 'running').length, 0);
}

function hasCapacity(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): boolean {
  const definition = flow.nodes.find(({ id }) => id === nodeId);
  const node = run.nodes.find(({ id }) => id === nodeId);
  return !!definition && !!node &&
    runningCount(run) < flow.settings.max_concurrency &&
    node.instances.filter(({ status }) => status === 'running').length < definition.spawn.concurrency_cap;
}

function addInstance(run: SimRun, nodeId: string, target: number): SimRun {
  const node = run.nodes.find(({ id }) => id === nodeId)!;
  const index = (node.instances[node.instances.length - 1]?.index ?? -1) + 1;
  const next = updateNode(run, nodeId, (current) => ({
    ...current,
    target,
    instances: [...current.instances, { index, status: 'running' }],
  }));
  return log(next, 'instance_spawned', nodeId, { instance: index + 1, count: target });
}

function startReady(run: SimRun, flow: WorkflowDefinitionInput): SimRun {
  let next = run;
  for (const definition of flow.nodes) {
    const node = next.nodes.find(({ id }) => id === definition.id);
    if (!node || node.status !== 'pending' ||
      !definition.depends_on.every((id) => next.nodes.find((candidate) => candidate.id === id)?.status === 'succeeded')) {
      continue;
    }
    if (node.target > 0 && !hasCapacity(next, flow, node.id)) continue;
    next = updateNode(next, node.id, (current) => ({ ...current, status: 'running' }));
    next = log(next, 'node_started', node.id);
    if (node.target > 0) next = addInstance(next, node.id, node.target);
  }
  return next;
}

function completeRunIfReady(run: SimRun): SimRun {
  return run.state === 'running' && run.nodes.every(({ status }) => status === 'succeeded')
    ? log({ ...run, state: 'completed' }, 'run_completed')
    : run;
}

function nodeStartedAt(run: SimRun, nodeId: string): number {
  return run.events.find((event) => event.type === 'node_started' && event.node_id === nodeId)?.at_ms ?? run.elapsed_ms;
}

function lastSpawnedAt(run: SimRun, nodeId: string): number | null {
  let at: number | null = null;
  for (const event of run.events) {
    if (event.type === 'instance_spawned' && event.node_id === nodeId) at = event.at_ms;
  }
  return at;
}

function instanceSpawnedAt(run: SimRun, nodeId: string, index: number): number {
  return run.events.find((event) =>
    event.type === 'instance_spawned' && event.node_id === nodeId && event.params['instance'] === index + 1,
  )?.at_ms ?? nodeStartedAt(run, nodeId);
}

function activeElapsedSince(run: SimRun, since: number): number {
  // Keep timing in the event log so the fixed SimRun contract needs no private clock fields.
  let waitingSince: number | null = null;
  let paused = 0;
  for (const event of run.events) {
    if (event.type === 'approval_requested') waitingSince = event.at_ms;
    if (event.type === 'approval_granted' && waitingSince !== null) {
      paused += Math.max(0, event.at_ms - Math.max(since, waitingSince));
      waitingSince = null;
    }
  }
  return run.elapsed_ms - since - paused;
}

function dueAt(run: SimRun, since: number, duration: number): number {
  return run.elapsed_ms + Math.max(0, duration - activeElapsedSince(run, since));
}

function nextDueTime(run: SimRun, flow: WorkflowDefinitionInput): number | null {
  const due: number[] = [];
  for (const node of run.nodes) {
    if (node.status !== 'running') continue;
    const definition = flow.nodes.find(({ id }) => id === node.id);
    if (!definition) continue;
    const started = nodeStartedAt(run, node.id);
    if (definition.kind === 'human_approval') {
      due.push(dueAt(run, started, SIM_TIMING.gate_ms));
    } else if (definition.kind === 'agent') {
      for (const instance of node.instances) {
        if (instance.status === 'running') due.push(dueAt(run, instanceSpawnedAt(run, node.id, instance.index), SIM_TIMING.node_ms));
      }
      const lastSpawn = lastSpawnedAt(run, node.id) ?? started;
      if (node.instances.length < node.target) {
        if (hasCapacity(run, flow, node.id)) due.push(Math.max(run.elapsed_ms, dueAt(run, lastSpawn, SIM_TIMING.spawn_ms)));
      } else {
        due.push(dueAt(run, lastSpawn, SIM_TIMING.node_ms));
      }
    } else {
      due.push(dueAt(run, started, SIM_TIMING.node_ms));
    }
  }
  return due.length ? Math.min(...due) : null;
}

function processAtTime(run: SimRun, flow: WorkflowDefinitionInput): SimRun {
  let next = run;
  for (const definition of flow.nodes) {
    let node = next.nodes.find(({ id }) => id === definition.id);
    if (!node || node.status !== 'running') continue;
    const started = nodeStartedAt(next, node.id);

    if (definition.kind === 'human_approval') {
      if (activeElapsedSince(next, started) >= SIM_TIMING.gate_ms) {
        next = updateNode(next, node.id, (current) => ({ ...current, status: 'waiting' }));
        next = { ...next, state: 'waiting_approval', approval_node_id: node.id };
        return log(next, 'approval_requested', node.id);
      }
      continue;
    }

    if (definition.kind !== 'agent') {
      if (activeElapsedSince(next, started) >= SIM_TIMING.node_ms) next = succeedNode(next, node.id);
      continue;
    }

    const nodeId = node.id;
    // Finishing instances release slots individually, allowing larger targets to make progress.
    const instances = node.instances.map((instance) =>
      instance.status === 'running' && activeElapsedSince(next, instanceSpawnedAt(next, nodeId, instance.index)) >= SIM_TIMING.node_ms
        ? { ...instance, status: 'succeeded' as const }
        : instance,
    );
    if (instances.some((instance, index) => instance !== node!.instances[index])) {
      next = updateNode(next, node.id, (current) => ({ ...current, instances }));
      node = next.nodes.find(({ id }) => id === definition.id)!;
    }

    const lastSpawn = lastSpawnedAt(next, node.id) ?? started;
    if (node.instances.length >= node.target && activeElapsedSince(next, lastSpawn) >= SIM_TIMING.node_ms) {
      next = succeedNode(next, node.id);
    } else if (node.instances.length < node.target && hasCapacity(next, flow, node.id) &&
      activeElapsedSince(next, lastSpawn) >= SIM_TIMING.spawn_ms) {
      next = addInstance(next, node.id, node.target);
    }
  }
  return next;
}

function succeedNode(run: SimRun, nodeId: string): SimRun {
  const next = updateNode(run, nodeId, (node) => ({
    ...node,
    status: 'succeeded',
    instances: node.instances.map((instance) =>
      instance.status === 'running' ? { ...instance, status: 'succeeded' } : instance,
    ),
  }));
  return log(next, 'node_succeeded', nodeId);
}
