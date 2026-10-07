import { WorkflowDefinitionInput } from '../models';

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
  void flow;
  void taskIndex;
  return { state: 'running', elapsed_ms: 0, nodes: [], events: [], approval_node_id: null };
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
  void flow;
  void dt_ms;
  return run;
}

/** `running` to `paused`. Anything else is returned unchanged. */
export function pause(run: SimRun): SimRun {
  return run;
}

/** `paused` to `running`. Anything else is returned unchanged. */
export function resume(run: SimRun): SimRun {
  return run;
}

/** Any live state to `cancelled`; running and waiting nodes and instances become `cancelled`. */
export function cancel(run: SimRun): SimRun {
  return run;
}

/** Grants the pending gate: its node succeeds and the run goes back to `running`. No-op without a pending gate. */
export function approve(run: SimRun): SimRun {
  return run;
}

/** Whether `spawnInstance` may add an instance to `nodeId` now. `null` means yes. */
export function canSpawn(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimBlock | null {
  void run;
  void flow;
  void nodeId;
  return 'NOT_RUNNING';
}

/** Whether `killInstance` may cancel an instance of `nodeId` now. `null` means yes. AT_MIN when it would drop below `min_instances`. */
export function canKill(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimBlock | null {
  void run;
  void flow;
  void nodeId;
  return 'NOT_RUNNING';
}

/** Adds one running instance (and raises `target` when the node already created all of them). No-op when `canSpawn` is not null. */
export function spawnInstance(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimRun {
  void flow;
  void nodeId;
  return run;
}

/** Cancels the newest running instance. `target` drops by one so the node can still finish. No-op when `canKill` is not null. */
export function killInstance(run: SimRun, flow: WorkflowDefinitionInput, nodeId: string): SimRun {
  void flow;
  void nodeId;
  return run;
}
