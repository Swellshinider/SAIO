import { buildScenario } from './mock/scenarios';
import { effectiveRole, hasPermission, isSelfApproval } from './permissions';
import { ScenarioId } from './saio-api';

const session = (id: ScenarioId) => buildScenario(id).session;

describe('hasPermission (UI gating only)', () => {
  it('lets Owners and Admins do everything on every project', () => {
    for (const id of ['solo', 'team-admin'] as const) {
      const s = session(id);
      expect(hasPermission(s, 'approval.grant', 'p-cobalt')).toBe(true);
      expect(hasPermission(s, 'provider.manage')).toBe(true);
    }
  });

  it('denies a Developer approval unless the per-project switch is on', () => {
    const dev = session('team-developer-approver');
    expect(hasPermission(dev, 'approval.grant', 'p-atlas')).toBe(true);
    expect(hasPermission(dev, 'approval.grant', 'p-beacon')).toBe(false);
    expect(hasPermission(session('team-developer'), 'approval.grant', 'p-atlas')).toBe(false);
  });

  it('keeps Developers on their own projects', () => {
    const dev = session('team-developer');
    expect(hasPermission(dev, 'workflow.execute', 'p-atlas')).toBe(true);
    expect(hasPermission(dev, 'workflow.execute', 'p-cobalt')).toBe(false);
    expect(hasPermission(dev, 'project.read', 'p-cobalt')).toBe(false);
  });

  it('lets a Reviewer approve and read audit on own projects only', () => {
    const reviewer = session('team-reviewer');
    expect(hasPermission(reviewer, 'approval.grant', 'p-atlas')).toBe(true);
    expect(hasPermission(reviewer, 'audit.read', 'p-atlas')).toBe(true);
    expect(hasPermission(reviewer, 'approval.grant', 'p-beacon')).toBe(false);
    expect(hasPermission(reviewer, 'workflow.execute', 'p-atlas')).toBe(false);
  });

  it('lets a Viewer read but never act', () => {
    const viewer = session('team-viewer');
    expect(hasPermission(viewer, 'project.read', 'p-atlas')).toBe(true);
    expect(hasPermission(viewer, 'approval.grant', 'p-atlas')).toBe(false);
    expect(hasPermission(viewer, 'audit.read', 'p-atlas')).toBe(false);
  });

  it('reserves organization-level permissions for Owners and Admins', () => {
    const dev = session('team-developer-approver');
    expect(hasPermission(dev, 'provider.manage', 'p-atlas')).toBe(false);
    expect(hasPermission(dev, 'project.manage', 'p-atlas')).toBe(false);
    expect(hasPermission(dev, 'platform.manage', 'p-atlas')).toBe(false);
    expect(hasPermission(dev, 'platform.manage')).toBe(false);
    expect(hasPermission(session('team-admin'), 'platform.manage')).toBe(true);
  });

  it('reports the effective role per project', () => {
    expect(effectiveRole(session('team-reviewer'), 'p-atlas')).toBe('reviewer');
    expect(effectiveRole(session('team-reviewer'), 'p-beacon')).toBeNull();
    expect(effectiveRole(session('team-admin'), 'p-cobalt')).toBe('admin');
  });
});

describe('isSelfApproval', () => {
  const own = (s: ReturnType<typeof session>) => ({ project_id: 'p-atlas', started_by_user_id: s.user.id });

  it('flags a Developer approving a run they started', () => {
    const dev = session('team-developer-approver');
    expect(isSelfApproval(dev, own(dev))).toBe(true);
    expect(isSelfApproval(dev, { project_id: 'p-atlas', started_by_user_id: 'someone-else' })).toBe(false);
    expect(isSelfApproval(dev, { project_id: 'p-atlas', started_by_user_id: null })).toBe(false);
  });

  it('lets Owners and Admins approve their own runs', () => {
    for (const id of ['solo', 'team-admin'] as const) {
      const s = session(id);
      expect(isSelfApproval(s, { project_id: 'p-atlas', started_by_user_id: s.user.id })).toBe(false);
    }
  });
});
