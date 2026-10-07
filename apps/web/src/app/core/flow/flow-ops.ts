import { AgentProfile, FlowNode, FlowNodeKind, WorkflowDefinitionInput } from '../models';

// CONTRACT STUB. Task `flow-editing` replaces the bodies. Signatures, types and semantics are fixed.
// Every function is pure and immutable: it returns a new flow and never mutates its input.

export type FlowDraft = WorkflowDefinitionInput;

export type ConnectError = 'UNKNOWN_NODE' | 'SELF' | 'DUPLICATE' | 'CYCLE' | 'NOT_BACK_EDGE';
/** On error `flow` is the unchanged input. */
export type ConnectResult = { flow: FlowDraft; error: null } | { flow: FlowDraft; error: ConnectError };

/**
 * A new node with sensible defaults for its kind. The id is unique among `existingIds`
 * (for example `worker`, `worker-2`). Agent nodes take `profile.id` as `profile_id` and
 * `profile.limits.max_instances` for `spawn.max_instances` (policy `fixed` when above 1, else `fixed` with 1/1).
 * Non-agent kinds get `profile_id: null` and kind-specific `config` (approval gate: approvers
 * `['owner', 'admin']`, expiry 24; test runner: one command; decision: two options).
 * Defaults: timeout 1800, on_failure `{ action: 'block', max_retries: 0 }`, concurrency_cap equal to max_instances.
 */
export function newNode(kind: FlowNodeKind, profile: AgentProfile | null, existingIds: readonly string[]): FlowNode {
  void kind;
  void profile;
  void existingIds;
  throw new Error('not implemented');
}

/**
 * Appends `node`. With `afterId`, `node.depends_on` becomes `[afterId]`; other nodes are not rewired.
 * Without it, `node.depends_on` is kept as given. An unknown `afterId` leaves the flow unchanged.
 */
export function addNode(flow: FlowDraft, node: FlowNode, afterId: string | null = null): FlowDraft {
  void node;
  void afterId;
  return flow;
}

/**
 * Forward edge (default): `to` starts waiting for `from`. Errors: UNKNOWN_NODE, SELF, DUPLICATE,
 * CYCLE (when `to` is already an ancestor of `from`).
 * Rework edge (`rework: true`): a back edge `from -> to` where `to` must be an ancestor of `from`
 * (else NOT_BACK_EDGE), `max_loops` defaults to 2, DUPLICATE when the pair exists.
 */
export function connect(
  flow: FlowDraft,
  from: string,
  to: string,
  options: { rework?: boolean; max_loops?: number } = {},
): ConnectResult {
  void from;
  void to;
  void options;
  return { flow, error: null };
}

/**
 * Puts `node` on the forward edge `from -> to`: `to` stops depending on `from` and depends on
 * `node.id`, and `node.depends_on` becomes `[from]`. An unknown edge leaves the flow unchanged.
 */
export function insertOnEdge(flow: FlowDraft, from: string, to: string, node: FlowNode): FlowDraft {
  void from;
  void to;
  void node;
  return flow;
}

/**
 * Removes the node and any rework edge touching it. Its dependents inherit its own `depends_on`,
 * so the flow stays connected (no duplicates, no self reference).
 */
export function removeNode(flow: FlowDraft, id: string): FlowDraft {
  void id;
  return flow;
}

/** Removes the forward edge `from -> to`, or the rework edge when `rework` is true. */
export function removeEdge(flow: FlowDraft, from: string, to: string, rework = false): FlowDraft {
  void from;
  void to;
  void rework;
  return flow;
}

/** Shallow-merges `patch` into the node. `id` cannot change. `spawn`, `on_failure` and `config` in the patch replace the whole object. */
export function updateNode(flow: FlowDraft, id: string, patch: Partial<Omit<FlowNode, 'id'>>): FlowDraft {
  void id;
  void patch;
  return flow;
}

/**
 * Moves the node one place up (`-1`) or down (`1`) among the nodes of its stage, by changing the
 * order of `nodes`. A node already first or last in its stage stays where it is.
 */
export function moveInStage(flow: FlowDraft, id: string, direction: -1 | 1): FlowDraft {
  void id;
  void direction;
  return flow;
}

/** Ids of every node that `id` depends on, directly or not, following forward edges only. */
export function ancestorsOf(flow: FlowDraft, id: string): Set<string> {
  void flow;
  void id;
  return new Set();
}
