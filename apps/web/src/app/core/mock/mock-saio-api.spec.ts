import { ApiError } from '../models';
import { ScenarioId } from '../saio-api';
import { MockSaioApi } from './mock-saio-api';

function api(scenario: ScenarioId): MockSaioApi {
  sessionStorage.setItem('saio.mock.scenario', scenario);
  const mock = new MockSaioApi();
  mock.latencyMs = 0;
  return mock;
}

async function rejection(promise: Promise<unknown>): Promise<ApiError> {
  try {
    await promise;
  } catch (error) {
    return error as ApiError;
  }
  throw new Error('expected the call to reject');
}

afterEach(() => sessionStorage.clear());

describe('MockSaioApi', () => {
  it('identifies itself as a simulation', () => {
    const mock = api('team-admin');
    expect(mock.simulation?.scenario).toBe('team-admin');
    expect(mock.simulation?.scenarios).toContain('empty');
  });

  it('defaults to the solo scenario', async () => {
    sessionStorage.clear();
    const mock = new MockSaioApi();
    mock.latencyMs = 0;
    expect((await mock.getSession()).user.id).toBe('u-solo');
    expect((await mock.listWorkflowRuns()).length).toBe(2);
  });

  it('only returns records from projects the actor can read', async () => {
    const reviewer = api('team-reviewer');
    const approvals = await reviewer.listApprovals();
    expect(approvals.length).toBeGreaterThan(0);
    expect(approvals.every((a) => a.project_id === 'p-atlas')).toBe(true);
    expect((await reviewer.listProjects()).map((p) => p.id)).toEqual(['p-atlas']);
  });

  it('approves a pending approval and records the actor', async () => {
    const admin = api('team-admin');
    const result = await admin.approve('ap-1');
    expect(result.status).toBe('approved');
    expect(result.decided_by_user_id).toBe('u-admin');
    expect((await admin.listApprovals()).find((a) => a.id === 'ap-1')?.status).toBe('approved');
  });

  it('rejects with the trimmed reason, or none', async () => {
    const admin = api('team-admin');
    expect((await admin.reject('ap-1', '  too risky ')).decision_reason).toBe('too risky');
    expect((await admin.reject('ap-2', '   ')).decision_reason).toBeNull();
  });

  it('enforces permissions like the backend, whatever the UI shows', async () => {
    const viewer = api('team-viewer');
    expect((await rejection(viewer.approve('ap-1'))).code).toBe('PERMISSION_DENIED');
    const developer = api('team-developer-approver');
    expect((await rejection(developer.approve('ap-4'))).code).toBe('PERMISSION_DENIED');
    expect((await developer.approve('ap-1')).status).toBe('approved');
  });

  it('hides approvals from projects the actor cannot read', async () => {
    const reviewer = api('team-reviewer');
    expect((await rejection(reviewer.approve('ap-4'))).code).toBe('NOT_FOUND');
  });

  it('reports a conflict for an already decided approval', async () => {
    const admin = api('team-admin');
    expect((await rejection(admin.approve('ap-7'))).code).toBe('CONFLICT');
  });

  it('returns nothing in the empty scenario', async () => {
    const mock = api('empty');
    expect(await mock.listApprovals()).toEqual([]);
    expect(await mock.listWorkflowRuns()).toEqual([]);
  });

  it('fails data calls in the error scenario but keeps the session', async () => {
    const mock = api('error');
    expect((await mock.getSession()).user.id).toBe('u-solo');
    const error = await rejection(mock.listApprovals());
    expect(error).toMatchObject({ code: 'INTERNAL_ERROR', retryable: true });
    expect(error.correlation_id).toMatch(/^sim-/);
  });

  it('never resolves data calls in the loading scenario', async () => {
    const mock = api('loading');
    const outcome = await Promise.race([
      mock.listApprovals().then(() => 'resolved'),
      new Promise((resolve) => setTimeout(() => resolve('pending'), 20)),
    ]);
    expect(outcome).toBe('pending');
  });
});
