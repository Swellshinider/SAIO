import { AgentProfile, FlowNode, FlowNodeKind, WorkflowDefinitionInput } from '../models';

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
  const baseId = kind === 'agent' ? profile?.role || 'agent' : kind;
  let id = baseId;
  for (let suffix = 2; existingIds.includes(id); suffix++) id = `${baseId}-${suffix}`;

  const maxInstances = kind === 'agent' && profile && profile.limits.max_instances > 1
    ? profile.limits.max_instances
    : 1;
  const config: FlowNode['config'] =
    kind === 'human_approval'
      ? { approvers: ['owner', 'admin'], expiry_hours: 24 }
      : kind === 'test_pipeline'
        ? { commands: ['pnpm test'] }
        : kind === 'orchestrator_decision'
          ? { options: ['continue', 'rework'] }
          : {};

  return {
    id,
    kind,
    profile_id: kind === 'agent' ? profile?.id ?? null : null,
    depends_on: [],
    spawn: { policy: 'fixed', min_instances: 1, max_instances: maxInstances, concurrency_cap: maxInstances },
    timeout_seconds: 1800,
    on_failure: { action: 'block', max_retries: 0 },
    approval_required: false,
    write_override: false,
    config,
  };
}

/**
 * Appends `node`. With `afterId`, `node.depends_on` becomes `[afterId]`; other nodes are not rewired.
 * Without it, `node.depends_on` is kept as given. An unknown `afterId` leaves the flow unchanged.
 */
export function addNode(flow: FlowDraft, node: FlowNode, afterId: string | null = null): FlowDraft {
  if (afterId !== null && !flow.nodes.some((candidate) => candidate.id === afterId)) return flow;
  const added = afterId === null ? node : { ...node, depends_on: [afterId] };
  return { ...flow, nodes: [...flow.nodes, added] };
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
  const source = flow.nodes.find((node) => node.id === from);
  const target = flow.nodes.find((node) => node.id === to);
  if (!source || !target) return { flow, error: 'UNKNOWN_NODE' };
  if (from === to) return { flow, error: 'SELF' };

  if (options.rework) {
    if (flow.rework_edges.some((edge) => edge.from === from && edge.to === to)) {
      return { flow, error: 'DUPLICATE' };
    }
    if (!ancestorsOf(flow, from).has(to)) return { flow, error: 'NOT_BACK_EDGE' };
    return {
      flow: {
        ...flow,
        rework_edges: [...flow.rework_edges, { from, to, max_loops: options.max_loops ?? 2 }],
      },
      error: null,
    };
  }

  if (target.depends_on.includes(from)) return { flow, error: 'DUPLICATE' };
  if (ancestorsOf(flow, from).has(to)) return { flow, error: 'CYCLE' };
  return {
    flow: {
      ...flow,
      nodes: flow.nodes.map((node) =>
        node.id === to ? { ...node, depends_on: [...node.depends_on, from] } : node,
      ),
    },
    error: null,
  };
}

/**
 * Puts `node` on the forward edge `from -> to`: `to` stops depending on `from` and depends on
 * `node.id`, and `node.depends_on` becomes `[from]`. An unknown edge leaves the flow unchanged.
 */
export function insertOnEdge(flow: FlowDraft, from: string, to: string, node: FlowNode): FlowDraft {
  const sourceExists = flow.nodes.some((candidate) => candidate.id === from);
  const target = flow.nodes.find((candidate) => candidate.id === to);
  if (!sourceExists || !target?.depends_on.includes(from)) return flow;
  return {
    ...flow,
    nodes: [
      ...flow.nodes.map((candidate) => {
        if (candidate.id === to) {
          const dependsOn = candidate.depends_on.filter((id) => id !== from && id !== node.id);
          return { ...candidate, depends_on: [...dependsOn, node.id] };
        }
        return candidate;
      }),
      { ...node, depends_on: [from] },
    ],
  };
}

/**
 * Removes the node and any rework edge touching it. Its dependents inherit its own `depends_on`,
 * so the flow stays connected (no duplicates, no self reference).
 */
export function removeNode(flow: FlowDraft, id: string): FlowDraft {
  const removed = flow.nodes.find((node) => node.id === id);
  if (!removed) return flow;
  return {
    ...flow,
    nodes: flow.nodes
      .filter((node) => node.id !== id)
      .map((node) => {
        if (!node.depends_on.includes(id)) return node;
        const seen = new Set<string>();
        const depends_on: string[] = [];
        for (const dependency of node.depends_on) {
          const inherited = dependency === id ? removed.depends_on : [dependency];
          for (const ancestor of inherited) {
            if (ancestor !== id && ancestor !== node.id && !seen.has(ancestor)) {
              seen.add(ancestor);
              depends_on.push(ancestor);
            }
          }
        }
        return { ...node, depends_on };
      }),
    rework_edges: flow.rework_edges.filter((edge) => edge.from !== id && edge.to !== id),
  };
}

/** Removes the forward edge `from -> to`, or the rework edge when `rework` is true. */
export function removeEdge(flow: FlowDraft, from: string, to: string, rework = false): FlowDraft {
  if (rework) {
    const rework_edges = flow.rework_edges.filter((edge) => edge.from !== from || edge.to !== to);
    return rework_edges.length === flow.rework_edges.length ? flow : { ...flow, rework_edges };
  }
  const target = flow.nodes.find((node) => node.id === to);
  if (!target?.depends_on.includes(from)) return flow;
  return {
    ...flow,
    nodes: flow.nodes.map((node) =>
      node.id === to ? { ...node, depends_on: node.depends_on.filter((id) => id !== from) } : node,
    ),
  };
}

/** Shallow-merges `patch` into the node. `id` cannot change. `spawn`, `on_failure` and `config` in the patch replace the whole object. */
export function updateNode(flow: FlowDraft, id: string, patch: Partial<Omit<FlowNode, 'id'>>): FlowDraft {
  if (!flow.nodes.some((node) => node.id === id)) return flow;
  return {
    ...flow,
    nodes: flow.nodes.map((node) => (node.id === id ? { ...node, ...patch, id: node.id } : node)),
  };
}

/**
 * Moves the node one place up (`-1`) or down (`1`) among the nodes of its stage, by changing the
 * order of `nodes`. A node already first or last in its stage stays where it is.
 */
export function moveInStage(flow: FlowDraft, id: string, direction: -1 | 1): FlowDraft {
  const selectedIndex = flow.nodes.findIndex((node) => node.id === id);
  if (selectedIndex < 0) return flow;
  const stages = stageById(flow);
  const stage = stages.get(id);
  const peers = flow.nodes.flatMap((node, index) => (stages.get(node.id) === stage ? [index] : []));
  const position = peers.indexOf(selectedIndex);
  const neighborIndex = peers[position + direction];
  if (neighborIndex === undefined) return flow;
  const nodes = [...flow.nodes];
  [nodes[selectedIndex], nodes[neighborIndex]] = [nodes[neighborIndex], nodes[selectedIndex]];
  return { ...flow, nodes };
}

/** Ids of every node that `id` depends on, directly or not, following forward edges only. */
export function ancestorsOf(flow: FlowDraft, id: string): Set<string> {
  const byId = new Map(flow.nodes.map((node) => [node.id, node]));
  if (!byId.has(id)) return new Set();
  const ancestors = new Set<string>();
  const visit = (current: string): void => {
    for (const dependency of byId.get(current)?.depends_on ?? []) {
      if (!byId.has(dependency) || dependency === id || ancestors.has(dependency)) continue;
      ancestors.add(dependency);
      visit(dependency);
    }
  };
  visit(id);
  return ancestors;
}

function stageById(flow: FlowDraft): Map<string, number> {
  const byId = new Map(flow.nodes.map((node) => [node.id, node]));
  const stages = new Map<string, number>();
  const visiting = new Set<string>();
  const stageOf = (id: string): number => {
    const known = stages.get(id);
    if (known !== undefined) return known;
    const node = byId.get(id);
    if (!node || visiting.has(id)) return 0;
    visiting.add(id);
    let deepest = -1;
    for (const dependency of node.depends_on) {
      if (byId.has(dependency)) deepest = Math.max(deepest, stageOf(dependency));
    }
    visiting.delete(id);
    const stage = deepest < 0 ? 0 : deepest + 1;
    stages.set(id, stage);
    return stage;
  };
  flow.nodes.forEach((node) => stageOf(node.id));
  return stages;
}
