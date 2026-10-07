import {
  AgentProfile,
  ORG_CONCURRENCY_CAP,
  READ_ONLY_ROLES,
  WorkflowDefinitionInput,
} from '../models';

// CONTRACT STUB. Task `flow-validation` replaces the body. The signature and types are fixed.

export type FlowIssueSeverity = 'error' | 'warning';

export type FlowIssueCode =
  /** Forward edges form a cycle. Loops must be rework edges. */
  | 'CYCLE'
  /** The flow has nodes but none of them is a final step. */
  | 'NO_TERMINAL'
  /** A rework edge has `max_loops` below 1 or above `settings.max_rework_loops`, or its target is not an ancestor of its source. */
  | 'REWORK_UNBOUNDED'
  /** Instances that can start in one stage exceed the flow limit or the organization cap. */
  | 'CONCURRENCY_EXCEEDED'
  /** A read-only role (planner, explorer, reviewer) has a profile that can write, delete, commit or push, without a confirmed override. */
  | 'READ_ONLY_VIOLATION'
  /** The flow has more than one connected component. */
  | 'DISCONNECTED'
  /** A worker agent is not preceded by a planner and a human approval gate. */
  | 'WORKER_WITHOUT_PLAN'
  /** An agent node has no profile, an unknown profile, or a disabled profile (warning). */
  | 'MISSING_PROFILE'
  /** `min_instances` is above `max_instances`, `max_instances` is above the profile limit, or a value is below 1. */
  | 'INVALID_SPAWN'
  /** Settings are out of range (`max_rework_loops` 1 to 10, `max_concurrency` 1 to the org cap, `budget_usd` above 0). */
  | 'INVALID_SETTINGS'
  /** The flow has no nodes. */
  | 'EMPTY_FLOW';

/** One finding. `params` feed the translated message; the validator never returns prose. */
export interface FlowIssue {
  code: FlowIssueCode;
  severity: FlowIssueSeverity;
  /** The node to focus, or `null` for a flow-level issue. */
  node_id: string | null;
  params: Record<string, string | number>;
}

/**
 * Pure validation shared by the UI and the mock backend. Never throws.
 * Issues are returned in a stable order: errors first, then warnings, then by node order.
 */
export function validateFlow(
  flow: WorkflowDefinitionInput,
  profiles: readonly AgentProfile[],
  orgConcurrencyCap: number = ORG_CONCURRENCY_CAP,
): FlowIssue[] {
  const { nodes, rework_edges, settings } = flow;
  const issues: FlowIssue[] = [];
  const addIssue = (
    code: FlowIssueCode,
    severity: FlowIssueSeverity,
    node_id: string | null,
    params: Record<string, string | number>,
  ): void => {
    issues.push({ code, severity, node_id, params });
  };

  if (nodes.length === 0) addIssue('EMPTY_FLOW', 'error', null, {});
  if (!Number.isInteger(settings.max_rework_loops) || settings.max_rework_loops < 1 || settings.max_rework_loops > 10) {
    addIssue('INVALID_SETTINGS', 'error', null, { field: 'max_rework_loops' });
  }
  if (
    !Number.isInteger(settings.max_concurrency) ||
    settings.max_concurrency < 1 ||
    settings.max_concurrency > orgConcurrencyCap
  ) {
    addIssue('INVALID_SETTINGS', 'error', null, { field: 'max_concurrency' });
  }
  if (!Number.isFinite(settings.budget_usd) || settings.budget_usd <= 0) {
    addIssue('INVALID_SETTINGS', 'error', null, { field: 'budget_usd' });
  }
  if (nodes.length === 0) return issues;

  const nodesById = new Map(nodes.map((node) => [node.id, node]));
  const nodeOrder = new Map(nodes.map((node, index) => [node.id, index]));
  const dependencies = new Map(
    nodes.map((node) => [
      node.id,
      [...new Set(node.depends_on.filter((id) => nodesById.has(id)))],
    ]),
  );
  const profilesById = new Map(profiles.map((profile) => [profile.id, profile]));

  // ponytail: simple-path DFS can be exponential; use Johnson's algorithm if large flows make it slow.
  // Start each DFS at the earliest node in a cycle so rotations are reported once.
  for (const start of nodes) {
    const path = [start.id];
    const inPath = new Set(path);
    const startOrder = nodeOrder.get(start.id) ?? 0;
    const visit = (id: string): void => {
      for (const dependency of dependencies.get(id) ?? []) {
        if ((nodeOrder.get(dependency) ?? -1) < startOrder) continue;
        if (dependency === start.id) {
          addIssue('CYCLE', 'error', start.id, { path: [...path, start.id].join(' > ') });
        } else if (!inPath.has(dependency)) {
          path.push(dependency);
          inPath.add(dependency);
          visit(dependency);
          path.pop();
          inPath.delete(dependency);
        }
      }
    };
    visit(start.id);
  }

  const dependentCounts = new Map(nodes.map((node) => [node.id, 0]));
  for (const node of nodes) {
    for (const dependency of dependencies.get(node.id) ?? []) {
      dependentCounts.set(dependency, (dependentCounts.get(dependency) ?? 0) + 1);
    }
  }
  if (nodes.every((node) => (dependentCounts.get(node.id) ?? 0) > 0)) {
    addIssue('NO_TERMINAL', 'error', null, {});
  }

  const ancestorsOf = (nodeId: string): Set<string> => {
    const ancestors = new Set<string>();
    const pending = [...(dependencies.get(nodeId) ?? [])];
    for (const ancestor of pending) {
      if (ancestor === nodeId || ancestors.has(ancestor)) continue;
      ancestors.add(ancestor);
      pending.push(...(dependencies.get(ancestor) ?? []));
    }
    return ancestors;
  };

  for (const edge of rework_edges) {
    const fromExists = nodesById.has(edge.from);
    const toExists = nodesById.has(edge.to);
    const goesBack = fromExists && ancestorsOf(edge.from).has(edge.to);
    if (
      !Number.isInteger(edge.max_loops) ||
      edge.max_loops < 1 ||
      edge.max_loops > settings.max_rework_loops ||
      !fromExists ||
      !toExists ||
      !goesBack
    ) {
      addIssue('REWORK_UNBOUNDED', 'error', edge.from, {
        from: edge.from,
        to: edge.to,
        max_loops: edge.max_loops,
        limit: settings.max_rework_loops,
      });
    }
  }

  const stages = new Map<string, number>();
  const visiting = new Set<string>();
  const stageOf = (nodeId: string): number => {
    const known = stages.get(nodeId);
    if (known !== undefined) return known;
    if (visiting.has(nodeId)) return 0;
    visiting.add(nodeId);
    let deepest = -1;
    for (const dependency of dependencies.get(nodeId) ?? []) {
      deepest = Math.max(deepest, stageOf(dependency));
    }
    visiting.delete(nodeId);
    const stage = deepest < 0 ? 0 : deepest + 1;
    stages.set(nodeId, stage);
    return stage;
  };
  const stageTotals = new Map<number, { node_id: string; total: number }>();
  for (const node of nodes) {
    if (node.kind !== 'agent') continue;
    const stage = stageOf(node.id);
    const total = stageTotals.get(stage);
    if (total) total.total += node.spawn.max_instances;
    else stageTotals.set(stage, { node_id: node.id, total: node.spawn.max_instances });
  }
  const concurrencyLimit = Math.min(settings.max_concurrency, orgConcurrencyCap);
  for (const [stage, total] of stageTotals) {
    if (total.total > concurrencyLimit) {
      addIssue('CONCURRENCY_EXCEEDED', 'error', total.node_id, {
        stage: stage + 1,
        total: total.total,
        limit: concurrencyLimit,
      });
    }
  }

  const neighbours = new Map<string, Set<string>>(nodes.map((node) => [node.id, new Set<string>()]));
  for (const node of nodes) {
    for (const dependency of dependencies.get(node.id) ?? []) {
      neighbours.get(node.id)?.add(dependency);
      neighbours.get(dependency)?.add(node.id);
    }
  }
  const componentRoots: string[] = [];
  const visited = new Set<string>();
  for (const node of nodes) {
    if (visited.has(node.id)) continue;
    componentRoots.push(node.id);
    visited.add(node.id);
    const pending = [node.id];
    for (const current of pending) {
      for (const neighbour of neighbours.get(current) ?? []) {
        if (visited.has(neighbour)) continue;
        visited.add(neighbour);
        pending.push(neighbour);
      }
    }
  }
  if (componentRoots.length > 1) {
    for (const nodeId of componentRoots.slice(1)) {
      addIssue('DISCONNECTED', 'warning', nodeId, { components: componentRoots.length });
    }
  }

  for (const node of nodes) {
    const profile =
      node.kind === 'agent' && node.profile_id !== null ? profilesById.get(node.profile_id) : undefined;
    if (profile && READ_ONLY_ROLES.includes(profile.role) && node.write_override === false) {
      const canWrite =
        profile.permissions.filesystem.write ||
        profile.permissions.filesystem.delete ||
        profile.permissions.git.commit ||
        profile.permissions.git.push;
      if (canWrite) {
        addIssue('READ_ONLY_VIOLATION', 'error', node.id, { role: profile.role, profile: profile.id });
      }
    }

    if (node.kind === 'agent') {
      if (!profile) {
        addIssue('MISSING_PROFILE', 'error', node.id, { profile: node.profile_id ?? '' });
      } else {
        if (!profile.enabled) addIssue('MISSING_PROFILE', 'warning', node.id, { profile: profile.id });
        if (profile.role === 'worker') {
          let hasPlanner = false;
          let hasApproval = false;
          for (const ancestorId of ancestorsOf(node.id)) {
            const ancestor = nodesById.get(ancestorId);
            if (ancestor?.kind === 'human_approval') hasApproval = true;
            if (
              ancestor?.kind === 'agent' &&
              profilesById.get(ancestor.profile_id ?? '')?.role === 'planner'
            ) {
              hasPlanner = true;
            }
          }
          if (!hasPlanner || !hasApproval) {
            addIssue('WORKER_WITHOUT_PLAN', 'warning', node.id, {
              missing: !hasPlanner && !hasApproval ? 'both' : hasPlanner ? 'approval' : 'planner',
            });
          }
        }
      }
    }

    const { min_instances, max_instances, concurrency_cap } = node.spawn;
    const profileLimit = profile?.limits.max_instances ?? 0;
    if (
      !Number.isInteger(min_instances) ||
      !Number.isInteger(max_instances) ||
      !Number.isInteger(concurrency_cap) ||
      min_instances < 1 ||
      max_instances < min_instances ||
      concurrency_cap < 1 ||
      (node.kind === 'agent' && profile !== undefined && max_instances > profileLimit)
    ) {
      addIssue('INVALID_SPAWN', 'error', node.id, {
        min: min_instances,
        max: max_instances,
        limit: profileLimit,
      });
    }
  }

  return issues.sort((a, b) => {
    const severity = (a.severity === 'error' ? 0 : 1) - (b.severity === 'error' ? 0 : 1);
    const orderA = a.node_id === null ? -1 : (nodeOrder.get(a.node_id) ?? nodes.length);
    const orderB = b.node_id === null ? -1 : (nodeOrder.get(b.node_id) ?? nodes.length);
    return severity || orderA - orderB;
  });
}

export function hasErrors(issues: readonly FlowIssue[]): boolean {
  return issues.some((issue) => issue.severity === 'error');
}
