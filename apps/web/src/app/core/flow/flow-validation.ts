import { AgentProfile, ORG_CONCURRENCY_CAP, WorkflowDefinitionInput } from '../models';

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
  void flow;
  void profiles;
  void orgConcurrencyCap;
  return [];
}

export function hasErrors(issues: readonly FlowIssue[]): boolean {
  return issues.some((issue) => issue.severity === 'error');
}
