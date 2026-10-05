import { Injectable } from '@angular/core';
import { Approval, ApiError, ApiErrorCode, Project, Session, WorkflowRun } from '../models';
import { hasPermission } from '../permissions';
import { SaioApi, ScenarioId, SimulationInfo } from '../saio-api';
import { buildScenario, ScenarioData } from './scenarios';

const STORAGE_KEY = 'saio.mock.scenario';

const SCENARIOS: readonly ScenarioId[] = [
  'solo',
  'team-admin',
  'team-developer-approver',
  'team-developer',
  'team-reviewer',
  'team-viewer',
  'empty',
  'loading',
  'error',
];

function storedScenario(): ScenarioId {
  try {
    const value = sessionStorage.getItem(STORAGE_KEY) as ScenarioId | null;
    if (value && SCENARIOS.includes(value)) return value;
  } catch {
    // Storage can be blocked; fall through to the default scenario.
  }
  return 'solo';
}

function apiError(code: ApiErrorCode, retryable = false): ApiError {
  return { code, retryable, correlation_id: `sim-${crypto.randomUUID().slice(0, 8)}` };
}

/**
 * Simulated backend. It enforces permissions and conflicts the way the real backend
 * must, so the UI is exercised against realistic failures. Nothing here talks to a
 * network, a provider or a runner. State lives in memory and resets on reload.
 */
@Injectable()
export class MockSaioApi extends SaioApi {
  /** Simulated network delay. Tests set this to 0. */
  latencyMs = 250;

  readonly simulation: SimulationInfo;
  private readonly scenario = storedScenario();
  private readonly data: ScenarioData = buildScenario(this.scenario);

  constructor() {
    super();
    this.simulation = {
      scenario: this.scenario,
      scenarios: SCENARIOS,
      selectScenario: (id) => {
        try {
          sessionStorage.setItem(STORAGE_KEY, id);
        } catch {
          // Without storage the scenario cannot persist across the reload.
        }
        location.reload();
      },
    };
  }

  getSession(): Promise<Session> {
    return this.respond(() => structuredClone(this.data.session), { gated: false });
  }

  listProjects(): Promise<Project[]> {
    return this.respond(() => structuredClone(this.visible(this.data.projects, (p) => p.id)));
  }

  listApprovals(): Promise<Approval[]> {
    return this.respond(() =>
      structuredClone(this.visible(this.data.approvals, (a) => a.project_id)),
    );
  }

  listWorkflowRuns(): Promise<WorkflowRun[]> {
    return this.respond(() =>
      structuredClone(this.visible(this.data.runs, (r) => r.project_id)),
    );
  }

  approve(id: string): Promise<Approval> {
    return this.decide(id, 'approved', null);
  }

  reject(id: string, reason: string | null): Promise<Approval> {
    return this.decide(id, 'rejected', reason?.trim() || null);
  }

  private decide(id: string, status: 'approved' | 'rejected', reason: string | null) {
    return this.respond(() => {
      const approval = this.data.approvals.find((a) => a.id === id);
      const { session } = this.data;
      // An approval in a project the actor cannot read looks the same as a missing one.
      if (!approval || !hasPermission(session, 'project.read', approval.project_id)) {
        throw apiError('NOT_FOUND');
      }
      if (!hasPermission(session, 'approval.grant', approval.project_id)) {
        throw apiError('PERMISSION_DENIED');
      }
      if (approval.status !== 'pending') throw apiError('CONFLICT');

      approval.status = status;
      approval.decided_by_user_id = session.user.id;
      approval.decided_at = new Date().toISOString();
      approval.decision_reason = reason;
      return structuredClone(approval);
    });
  }

  /** Records visible to the session: the mock's stand-in for backend tenancy checks. */
  private visible<T>(items: T[], projectId: (item: T) => string): T[] {
    return items.filter((item) => hasPermission(this.data.session, 'project.read', projectId(item)));
  }

  /** Applies the scenario's loading and error behaviour around a simulated call. */
  private respond<T>(produce: () => T, options: { gated: boolean } = { gated: true }): Promise<T> {
    if (options.gated && this.scenario === 'loading') return new Promise<T>(() => undefined);
    return new Promise<T>((resolve, reject) => {
      setTimeout(() => {
        try {
          if (options.gated && this.scenario === 'error') throw apiError('INTERNAL_ERROR', true);
          resolve(produce());
        } catch (error) {
          reject(error);
        }
      }, this.latencyMs);
    });
  }
}
