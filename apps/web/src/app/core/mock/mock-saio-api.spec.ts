import { AgentProfileInput, ApiError, ORGANIZATION, WorkflowDefinitionInput } from '../models';
import { validateFlow } from '../flow/flow-validation';
import { ScenarioId } from '../saio-api';
import { allAudit, allNotifications } from '../../../testing/page';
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
    expect((await mock.listWorkflowRuns()).length).toBe(4);
  });

  it('lists run summaries without the detail records', async () => {
    const [first] = await api('team-admin').listWorkflowRuns();
    expect(first).not.toHaveProperty('nodes');
    expect(first).toHaveProperty('state');
  });

  it('returns a run with its DAG, transitions, agent runs and failures', async () => {
    const mock = api('team-admin');
    const running = await mock.getWorkflowRun('r-6');
    expect(running.nodes.filter((n) => n.status === 'running').map((n) => n.id)).toEqual(['worker_a', 'worker_b']);
    expect(running.transitions.at(-1)?.new_state).toBe('IMPLEMENTING');
    // A subscription client reports no cost; an API key does.
    const explorer = running.agent_runs.find((a) => a.node_id === 'explore_api');
    expect(explorer).toMatchObject({ auth_method: 'NATIVE_SUBSCRIPTION', cost_usd: null });
    expect(running.agent_runs.find((a) => a.role === 'planner')?.cost_usd).toBeGreaterThan(0);
    expect((await mock.getWorkflowRun('r-10')).failures[0].category).toBe('MERGE_CONFLICT');
  });

  it('keeps every agent run consistent with its node and context window', async () => {
    const detail = await api('team-admin').getWorkflowRun('r-6');
    expect(detail.agent_runs.map((a) => a.node_id).sort()).toEqual(
      detail.nodes.filter((n) => n.role && n.status !== 'pending').map((n) => n.id).sort(),
    );
    for (const agentRun of detail.agent_runs) {
      const spent = Object.values(agentRun.context_breakdown).reduce((sum, n) => sum + n, 0);
      expect(agentRun.context_used, agentRun.node_id).toBe(spent);
      expect(agentRun.context_used).toBeLessThanOrEqual(agentRun.context_window);
    }
    // Running agents have not finished; the workers hold an isolated worktree.
    const worker = detail.agent_runs.find((a) => a.node_id === 'worker_a');
    expect(worker?.finished_at).toBeNull();
    expect(worker?.workspace).toMatchObject({ path: 'worktrees/t-r-6/worker_a', sandbox_status: 'active' });
  });

  it('hides runs from projects the actor cannot read', async () => {
    expect((await rejection(api('team-reviewer').getWorkflowRun('r-10'))).code).toBe('NOT_FOUND');
    expect((await rejection(api('team-admin').getWorkflowRun('nope'))).code).toBe('NOT_FOUND');
  });

  it('pauses and resumes a run back to the state it left, recording the actor', async () => {
    const admin = api('team-admin');
    const paused = await admin.controlWorkflowRun('r-6', 'pause');
    expect(paused.state).toBe('PAUSED');
    expect(paused.nodes.some((n) => n.status === 'running')).toBe(false);
    expect(paused.transitions.at(-1)?.actor).toEqual({ kind: 'user', id: 'u-admin' });
    const resumed = await admin.controlWorkflowRun('r-6', 'resume');
    expect(resumed.state).toBe('IMPLEMENTING');
    expect(resumed.nodes.filter((n) => n.status === 'running').length).toBe(2);
  });

  it('cancels an active run and refuses to cancel a finished one', async () => {
    const admin = api('team-admin');
    const cancelled = await admin.controlWorkflowRun('r-6', 'cancel');
    expect(cancelled.state).toBe('CANCELLED');
    expect(cancelled.nodes.some((n) => n.status === 'running')).toBe(false);
    expect((await rejection(admin.controlWorkflowRun('r-9', 'cancel'))).code).toBe('CONFLICT');
  });

  it('refuses commands the run state does not allow', async () => {
    const admin = api('team-admin');
    expect((await rejection(admin.controlWorkflowRun('r-6', 'resume'))).code).toBe('CONFLICT');
    expect((await rejection(admin.controlWorkflowRun('r-11', 'pause'))).code).toBe('CONFLICT');
    expect((await rejection(admin.controlWorkflowRun('r-9', 'pause'))).code).toBe('CONFLICT');
  });

  it('enforces run permissions like the backend', async () => {
    expect((await rejection(api('team-viewer').controlWorkflowRun('r-6', 'pause'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(api('team-reviewer').controlWorkflowRun('r-6', 'cancel'))).code).toBe('PERMISSION_DENIED');
    const developer = api('team-developer');
    expect((await developer.controlWorkflowRun('r-6', 'pause')).state).toBe('PAUSED');
    // Cobalt is not one of this developer's projects.
    expect((await rejection(developer.controlWorkflowRun('r-4', 'cancel'))).code).toBe('NOT_FOUND');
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
    expect((await rejection(viewer.reject('ap-1', null))).code).toBe('PERMISSION_DENIED');
    const developer = api('team-developer-approver');
    expect((await rejection(developer.approve('ap-4'))).code).toBe('PERMISSION_DENIED');
    expect((await developer.approve('ap-1')).status).toBe('approved');
  });

  it('hides approvals from projects the actor cannot read', async () => {
    const reviewer = api('team-reviewer');
    expect((await rejection(reviewer.approve('ap-4'))).code).toBe('NOT_FOUND');
    expect((await rejection(reviewer.reject('ap-4', null))).code).toBe('NOT_FOUND');
  });

  it('reports a conflict for an already decided approval', async () => {
    const admin = api('team-admin');
    expect((await rejection(admin.approve('ap-7'))).code).toBe('CONFLICT');
  });

  it('records what a decision granted: once by default, a scope when asked, nothing when denied', async () => {
    const admin = api('team-admin');
    expect((await admin.approve('ap-1')).granted_persistence).toBe('one_time');
    expect((await admin.approve('ap-3', 'persistent')).granted_persistence).toBe('persistent');
    expect((await admin.reject('ap-2', null)).granted_persistence).toBeNull();
    expect((await admin.listApprovals()).find((a) => a.id === 'ap-5')?.granted_persistence).toBeNull();
    const decision = async (id: string, action: string) =>
      (await allAudit(admin)).find((e) => e.target?.id === id && e.action === action)?.details;
    expect(await decision('ap-1', 'approval.approved')).toEqual([{ key: 'persistence', value: 'one_time', redacted: false }]);
    expect(await decision('ap-3', 'approval.approved')).toEqual([{ key: 'persistence', value: 'persistent', redacted: false }]);
    expect(await decision('ap-2', 'approval.rejected')).toEqual([]);
  });

  it('grants a persistent scope only for a request that asked for one, to someone who can manage the project', async () => {
    const admin = api('team-admin');
    // ap-1 asked for a one-time approval.
    expect((await rejection(admin.approve('ap-1', 'persistent'))).code).toBe('PERMISSION_DENIED');
    expect((await admin.listApprovals()).find((a) => a.id === 'ap-1')?.status).toBe('pending');
    // A Reviewer holds approval.grant but not project.manage; the request stays pending.
    const reviewer = api('team-reviewer');
    expect((await reviewer.approve('ap-3')).granted_persistence).toBe('one_time');
    const developer = api('team-developer-approver');
    expect((await rejection(developer.approve('ap-3', 'persistent'))).code).toBe('PERMISSION_DENIED');
    expect((await developer.listApprovals()).find((a) => a.id === 'ap-3')?.status).toBe('pending');
  });

  it('only lists tasks from projects the actor can read', async () => {
    const tasks = await api('team-reviewer').listTasks();
    expect(tasks.length).toBeGreaterThan(0);
    expect(tasks.every((t) => t.project_id === 'p-atlas')).toBe(true);
    expect((await rejection(api('team-reviewer').getTask('t-r-3'))).code).toBe('NOT_FOUND');
  });

  it('aligns seeded tasks with the runs that point at them', async () => {
    const mock = api('team-admin');
    const ids = new Set((await mock.listTasks()).map((t) => t.id));
    for (const run of await mock.listWorkflowRuns()) expect(ids.has(run.task_id), run.task_id).toBe(true);
  });

  it('creates an open SAIO task for a member who can manage tasks', async () => {
    const developer = api('team-developer');
    const input = {
      project_id: 'p-atlas', title: 'New thing', description: '', acceptance_criteria: ['It works'],
      priority: 'high' as const, labels: ['api'],
    };
    const created = await developer.createTask(input);
    expect(created).toMatchObject({ source: 'saio', status: 'open', external_id: null, title: 'New thing' });
    expect((await developer.getTask(created.id)).acceptance_criteria).toEqual(['It works']);
    expect((await rejection(api('team-viewer').createTask(input))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(developer.createTask({ ...input, project_id: 'p-cobalt' }))).code).toBe('NOT_FOUND');
  });

  it('lets an external task change status but not its content', async () => {
    const admin = api('team-admin');
    expect((await admin.updateTask('t-b-2', { status: 'in_progress' })).status).toBe('in_progress');
    expect((await rejection(admin.updateTask('t-b-2', { title: 'Renamed' }))).code).toBe('CONFLICT');
    expect((await admin.updateTask('t-a-1', { title: 'Renamed' })).title).toBe('Renamed');
  });

  it('refuses status moves the task state does not allow', async () => {
    const admin = api('team-admin');
    // An active run must finish before its task is done.
    expect((await rejection(admin.updateTask('t-r-6', { status: 'done' }))).code).toBe('CONFLICT');
    // A task that waits on an unfinished task cannot start.
    expect((await rejection(admin.updateTask('t-a-2', { status: 'in_progress' }))).code).toBe('CONFLICT');
    expect((await admin.updateTask('t-a-1', { status: 'done' })).status).toBe('done');
    expect((await rejection(api('team-viewer').updateTask('t-a-1', { status: 'done' }))).code).toBe('PERMISSION_DENIED');
  });

  it('syncs external tasks only', async () => {
    const admin = api('team-admin');
    const before = (await admin.getTask('t-b-2')).metadata['synced_at'];
    const synced = await admin.syncTask('t-b-2');
    expect(synced.metadata['synced_at']).not.toBe(before);
    expect(synced.metadata['url']).toBeDefined();
    expect((await rejection(admin.syncTask('t-a-1'))).code).toBe('CONFLICT');
    expect((await rejection(api('team-reviewer').syncTask('t-b-2'))).code).toBe('NOT_FOUND');
    expect((await rejection(api('team-viewer').syncTask('t-b-2'))).code).toBe('PERMISSION_DENIED');
  });

  it('audits a sync, a started run and a real task change, but not a no-op update', async () => {
    const admin = api('team-admin');
    const actions = async () => (await allAudit(admin)).map((e) => e.action);
    const count = async (action: string) => (await actions()).filter((a) => a === action).length;
    const [synced, created, updated] = [await count('task.synced'), await count('workflow_run.created'), await count('task.updated')];
    await admin.syncTask('t-b-2');
    await admin.startWorkflowRun('t-a-1');
    expect([await count('task.synced'), await count('workflow_run.created')]).toEqual([synced + 1, created + 1]);
    await admin.updateTask('t-a-1', {});
    await admin.updateTask('t-a-1', { status: 'in_progress' });
    expect(await count('task.updated')).toBe(updated);
    await admin.updateTask('t-a-1', { title: 'Renamed' });
    expect(await count('task.updated')).toBe(updated + 1);
  });

  it('starts a workflow run for a task and moves it to in progress', async () => {
    const developer = api('team-developer');
    const started = await developer.startWorkflowRun('t-a-1');
    expect(started).toMatchObject({ task_id: 't-a-1', project_id: 'p-atlas', state: 'CREATED' });
    expect((await developer.getTask('t-a-1')).status).toBe('in_progress');
    expect((await developer.getWorkflowRun(started.id)).transitions[0].actor.kind).toBe('user');
    expect((await developer.listWorkflowRuns()).some((r) => r.id === started.id)).toBe(true);
    // The first run is still active.
    expect((await rejection(developer.startWorkflowRun('t-a-1'))).code).toBe('CONFLICT');
  });

  it('refuses to start a run for a done or blocked task, or without permission', async () => {
    const admin = api('team-admin');
    expect((await rejection(admin.startWorkflowRun('t-r-9'))).code).toBe('CONFLICT');
    expect((await rejection(admin.startWorkflowRun('t-r-7'))).code).toBe('CONFLICT');
    expect((await rejection(api('team-reviewer').startWorkflowRun('t-a-1'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(api('team-viewer').startWorkflowRun('t-a-1'))).code).toBe('PERMISSION_DENIED');
  });

  it('lists the members and repositories of a project the actor can read', async () => {
    const mock = api('team-viewer');
    expect((await mock.getProject('p-atlas')).repository_ids).toHaveLength(2);
    expect((await mock.listRepositories('p-atlas')).map((r) => r.name)).toEqual(['atlas-api', 'atlas-sdk']);
    const members = await mock.listProjectMembers('p-atlas');
    expect(members.map((m) => m.role)).toEqual(expect.arrayContaining(['developer', 'reviewer', 'viewer']));
    // Owners and Admins reach the project through the organization, so they hold no project role.
    const orgWide = members.filter((m) => m.role === null);
    expect(orgWide.map((m) => m.organization_role).sort()).toEqual(['admin', 'owner']);
  });

  it('treats a project the actor is not a member of like a missing one', async () => {
    const viewer = api('team-viewer');
    for (const call of [viewer.getProject('p-cobalt'), viewer.listProjectMembers('p-cobalt'), viewer.listRepositories('p-cobalt')]) {
      expect((await rejection(call)).code).toBe('NOT_FOUND');
    }
    expect((await rejection(viewer.getProject('p-nope'))).code).toBe('NOT_FOUND');
  });

  it('creates a project only for an Owner or Admin and lists the creator as a member', async () => {
    const admin = api('team-admin');
    const created = await admin.createProject({ name: ' Delta ', description: ' New ' });
    expect(created).toMatchObject({ name: 'Delta', description: 'New', repository_ids: [] });
    expect((await admin.listProjects()).map((p) => p.id)).toContain(created.id);
    expect((await admin.listProjectMembers(created.id)).map((m) => m.user_id)).toEqual(['u-admin']);
    expect((await rejection(api('team-developer').createProject({ name: 'X', description: '' }))).code).toBe('PERMISSION_DENIED');
  });

  it('lets an Admin switch approval.grant for a Developer only', async () => {
    const admin = api('team-admin');
    const on = await admin.setApprovalGrant('p-atlas', 'u-junior', true);
    expect(on.approval_grant_enabled).toBe(true);
    expect((await admin.listProjectMembers('p-atlas')).find((m) => m.user_id === 'u-junior')?.approval_grant_enabled).toBe(true);
    // Reviewers and Owners have fixed permissions and Admins never manage an Owner.
    expect((await rejection(admin.setApprovalGrant('p-atlas', 'u-reviewer', true))).code).toBe('CONFLICT');
    expect((await rejection(admin.setApprovalGrant('p-atlas', 'u-owner', true))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(admin.setApprovalGrant('p-atlas', 'u-ghost', true))).code).toBe('NOT_FOUND');
  });

  it('refuses approval.grant changes from anyone but an Owner or Admin', async () => {
    const senior = api('team-developer-approver');
    expect((await rejection(senior.setApprovalGrant('p-atlas', 'u-junior', true))).code).toBe('PERMISSION_DENIED');
  });

  it('returns nothing in the empty scenario', async () => {
    const mock = api('empty');
    expect(await mock.listApprovals()).toEqual([]);
    expect(await mock.listWorkflowRuns()).toEqual([]);
    expect(await mock.listTasks()).toEqual([]);
  });

  it('fails data calls in the error scenario but keeps the session', async () => {
    const mock = api('error');
    expect((await mock.getSession()).user.id).toBe('u-solo');
    const error = await rejection(mock.listApprovals());
    expect(error).toMatchObject({ code: 'INTERNAL_ERROR', retryable: true });
    expect(error.correlation_id).toMatch(/^sim-/);
  });

  describe('agent profiles', () => {
    const input = async (mock: MockSaioApi): Promise<AgentProfileInput> => {
      const { name, description, role, model_policy, instructions, permissions, limits, output_schema } =
        await mock.getAgentProfile('worker-impl');
      return { name, description, role, model_policy, instructions, permissions, limits, output_schema };
    };

    it('lists the profiles for every role and none when empty', async () => {
      const profiles = await api('team-viewer').listAgentProfiles();
      expect(profiles.map((p) => p.id)).toContain('worker-impl');
      expect(profiles.find((p) => p.id === 'worker-legacy')?.enabled).toBe(false);
      expect(await api('empty').listAgentProfiles()).toEqual([]);
    });

    it('seeds the profile instance limits and keeps added profiles after the reviewer', async () => {
      const profiles = await api('team-admin').listAgentProfiles();
      expect(profiles.map((p) => [p.id, p.limits.max_instances])).toEqual([
        ['manager-triage', 1],
        ['orchestrator-core', 1],
        ['explorer-readonly', 3],
        ['synthesizer-context', 1],
        ['planner-structured', 1],
        ['worker-impl', 4],
        ['worker-impl-gpt', 4],
        ['integrator-merge', 1],
        ['reviewer-security', 2],
        ['test-analyst', 1],
        ['review-synthesizer', 1],
        ['worker-legacy', 4],
        ['docs-writer', 1],
      ]);
    });

    it('matches the profile ids and versions the runs point to', async () => {
      const mock = api('team-admin');
      const detail = await mock.getWorkflowRun('r-6');
      for (const agentRun of detail.agent_runs) {
        const profile = await mock.getAgentProfile(agentRun.agent_profile_id);
        expect(profile.version, agentRun.agent_profile_id).toBe(agentRun.agent_profile_version);
      }
    });

    it('reports a missing profile as not found', async () => {
      expect((await rejection(api('team-admin').getAgentProfile('nope'))).code).toBe('NOT_FOUND');
    });

    it('creates a profile at version 1 and lets an admin duplicate one', async () => {
      const mock = api('team-admin');
      const created = await mock.createAgentProfile({ ...(await input(mock)), name: ' Worker copy ' });
      expect(created).toMatchObject({ name: 'Worker copy', version: 1, enabled: true });
      expect(created.id).toMatch(/^worker-copy-/);
      expect(created.versions).toEqual([expect.objectContaining({ change: 'created', actor: 'Adam Admin' })]);
      expect((await mock.listAgentProfiles()).map((p) => p.id)).toContain(created.id);
    });

    it('creates a new version on edit and on enable or disable, and ignores a no-op', async () => {
      const mock = api('team-admin');
      const before = await mock.getAgentProfile('worker-impl');
      expect((await mock.updateAgentProfile('worker-impl', { name: before.name })).version).toBe(before.version);

      const edited = await mock.updateAgentProfile('worker-impl', { limits: { ...before.limits, max_turns: 10 } });
      expect(edited).toMatchObject({ version: before.version + 1 });
      expect(edited.versions.at(-1)).toMatchObject({ change: 'edited' });

      const disabled = await mock.updateAgentProfile('worker-impl', { enabled: false });
      expect(disabled).toMatchObject({ enabled: false, version: before.version + 2 });
      expect(disabled.versions.at(-1)).toMatchObject({ change: 'disabled' });
      expect((await mock.updateAgentProfile('worker-impl', { enabled: true })).versions.at(-1)).toMatchObject({
        change: 'enabled',
      });
    });

    it('lets only owners and admins manage profiles', async () => {
      for (const scenario of ['team-developer-approver', 'team-reviewer', 'team-viewer'] as const) {
        const mock = api(scenario);
        expect((await rejection(mock.createAgentProfile(await input(mock)))).code).toBe('PERMISSION_DENIED');
        expect((await rejection(mock.updateAgentProfile('worker-impl', { enabled: false }))).code).toBe(
          'PERMISSION_DENIED',
        );
      }
    });
  });

  describe('workflow definitions', () => {
    const input = async (mock: MockSaioApi, id = 'wf-software-change'): Promise<WorkflowDefinitionInput> => {
      const { name, description, nodes, rework_edges, settings } = await mock.getWorkflowDefinition(id);
      return { name, description, nodes, rework_edges, settings };
    };

    it('lists the three team flows and only the default template when empty', async () => {
      expect((await api('team-admin').listWorkflowDefinitions()).map((flow) => flow.id)).toEqual([
        'wf-software-change',
        'wf-hotfix',
        'wf-docs-only',
      ]);
      expect(await api('empty').listWorkflowDefinitions()).toMatchObject([
        { id: 'wf-software-change', template: true },
      ]);
      expect((await api('solo').listWorkflowDefinitions())[0].versions[0].actor).toBe('Sam Solo');
    });

    it('gets a flow and reports an unknown id as not found', async () => {
      expect(await api('team-admin').getWorkflowDefinition('wf-software-change')).toMatchObject({
        id: 'wf-software-change',
        template: true,
      });
      expect((await rejection(api('team-admin').getWorkflowDefinition('nope'))).code).toBe('NOT_FOUND');
    });

    it('duplicates template content as a version 1 editable flow', async () => {
      const mock = api('team-admin');
      const created = await mock.createWorkflowDefinition({
        ...(await input(mock)),
        name: ' Default flow copy ',
        description: ' copied template ',
      });
      expect(created).toMatchObject({
        name: 'Default flow copy',
        description: 'copied template',
        version: 1,
        template: false,
      });
      expect(created.id).toMatch(/^wf-default-flow-copy-/);
      expect(created.versions).toEqual([{ version: 1, actor: 'Adam Admin', created_at: created.updated_at }]);
    });

    it('creates versions and history entries only when content changes', async () => {
      const mock = api('team-admin');
      const before = await mock.getWorkflowDefinition('wf-hotfix');
      expect((await mock.saveWorkflowDefinition(before.id, await input(mock, before.id))).version).toBe(before.version);

      const saved = await mock.saveWorkflowDefinition(before.id, {
        ...(await input(mock, before.id)),
        description: 'Urgent fixes.',
      });
      expect(saved).toMatchObject({ version: before.version + 1, description: 'Urgent fixes.' });
      expect(saved.versions).toHaveLength(before.versions.length + 1);
      expect(saved.versions.at(-1)).toMatchObject({ version: before.version + 1, actor: 'Adam Admin' });
    });

    it('refuses template edits and reports missing or unauthorized saves', async () => {
      const admin = api('team-admin');
      const templateInput = await input(admin);
      expect((await rejection(admin.saveWorkflowDefinition('wf-software-change', templateInput))).code).toBe('CONFLICT');
      expect((await rejection(admin.saveWorkflowDefinition('nope', templateInput))).code).toBe('NOT_FOUND');
      expect(
        (await rejection(api('team-developer').saveWorkflowDefinition('wf-hotfix', await input(admin, 'wf-hotfix')))).code,
      ).toBe('PERMISSION_DENIED');
    });

    it('lets only owners and admins create flows', async () => {
      const source = api('team-admin');
      const templateInput = await input(source);
      for (const scenario of ['team-developer', 'team-reviewer', 'team-viewer'] as const) {
        expect((await rejection(api(scenario).createWorkflowDefinition(templateInput))).code).toBe('PERMISSION_DENIED');
      }
    });

    it('references existing profiles and node ids in every shipped flow', async () => {
      const mock = api('team-admin');
      const profileIds = new Set((await mock.listAgentProfiles()).map((profile) => profile.id));
      for (const flow of await mock.listWorkflowDefinitions()) {
        const nodeIds = new Set(flow.nodes.map((node) => node.id));
        for (const node of flow.nodes) {
          if (node.kind === 'agent') expect(node.profile_id !== null && profileIds.has(node.profile_id)).toBe(true);
          for (const dependency of node.depends_on) expect(nodeIds.has(dependency)).toBe(true);
        }
        for (const edge of flow.rework_edges) {
          expect(nodeIds.has(edge.from)).toBe(true);
          expect(nodeIds.has(edge.to)).toBe(true);
        }
      }
    });

    it('ships flows that validate: the template and the docs flow are clean, the hotfix flow has one warning', async () => {
      const mock = api('team-admin');
      const profiles = await mock.listAgentProfiles();
      const issuesOf = async (id: string) => validateFlow(await input(mock, id), profiles);
      expect(await issuesOf('wf-software-change')).toEqual([]);
      expect(await issuesOf('wf-docs-only')).toEqual([]);
      expect(await issuesOf('wf-hotfix')).toMatchObject([{ code: 'WORKER_WITHOUT_PLAN', severity: 'warning', node_id: 'worker' }]);
    });

    it('rejects a flow with blocking validation errors on create and on save', async () => {
      const mock = api('team-admin');
      const broken = { ...(await input(mock, 'wf-hotfix')), nodes: [] };
      expect((await rejection(mock.createWorkflowDefinition(broken))).code).toBe('VALIDATION_FAILED');
      expect((await rejection(mock.saveWorkflowDefinition('wf-hotfix', broken))).code).toBe('VALIDATION_FAILED');
      // Nothing was stored.
      expect((await mock.getWorkflowDefinition('wf-hotfix')).version).toBe(3);
      expect((await mock.listWorkflowDefinitions()).length).toBe(3);
    });

    it('accepts a flow that only has warnings', async () => {
      const mock = api('team-admin');
      const saved = await mock.createWorkflowDefinition({ ...(await input(mock, 'wf-hotfix')), name: 'Hotfix copy' });
      expect(saved).toMatchObject({ version: 1, template: false });
    });
  });

  describe('providers', () => {
    it('lists the four connections and their models to every role, and none when empty', async () => {
      const providers = await api('team-viewer').listProviders();
      expect(providers.map((p) => [p.id, p.kind, p.status])).toEqual([
        ['openai', 'api', 'authenticated'],
        ['anthropic', 'api', 'rate_limited'],
        ['codex', 'native_client', 'misconfigured'],
        ['claude-code', 'native_client', 'available'],
      ]);
      expect(providers.every((p) => p.secret_ref === null || p.secret_ref.startsWith('secret://'))).toBe(true);
      const models = await api('team-viewer').listModels();
      expect(models.every((m) => providers.some((p) => p.id === m.provider_id))).toBe(true);
      expect(models.filter((m) => m.provider_id === 'claude-code').every((m) => m.pricing === null)).toBe(true);
      expect(await api('empty').listProviders()).toEqual([]);
      expect(await api('empty').listModels()).toEqual([]);
    });

    it('names the connections the way agent profiles name their provider', async () => {
      const mock = api('team-admin');
      const names = (await mock.listProviders()).map((p) => p.name);
      const used = (await mock.listAgentProfiles()).map((a) => a.model_policy.provider);
      expect(used.every((name) => names.includes(name))).toBe(true);
    });

    it('answers NOT_FOUND for an unknown connection', async () => {
      expect((await rejection(api('team-admin').getProvider('nope'))).code).toBe('NOT_FOUND');
    });

    it('lets an Admin test a connection: a healthy one becomes available, a failing one keeps its status', async () => {
      const mock = api('team-admin');
      const before = (await mock.getProvider('openai')).last_checked_at;
      const healthy = await mock.testProvider('openai');
      expect(healthy.status).toBe('available');
      expect(healthy.last_checked_at > before).toBe(true);
      expect((await mock.testProvider('anthropic')).status).toBe('rate_limited');
      expect((await mock.testProvider('codex')).status).toBe('misconfigured');
    });

    it('enables, disables and rotates the secret reference of an API connection', async () => {
      const mock = api('team-admin');
      expect((await mock.updateProvider('openai', { enabled: false })).enabled).toBe(false);
      const rotated = await mock.updateProvider('openai', { secret_ref: 'secret://providers/openai/rotated' });
      expect(rotated.secret_ref).toBe('secret://providers/openai/rotated');
      expect((await mock.getProvider('openai')).enabled).toBe(false);
    });

    it('refuses a pasted key and a secret on a native client', async () => {
      const mock = api('team-admin');
      expect((await rejection(mock.updateProvider('openai', { secret_ref: 'sk-live-123' }))).code).toBe('VALIDATION_FAILED');
      expect((await rejection(mock.updateProvider('claude-code', { secret_ref: 'secret://x/y' }))).code).toBe('CONFLICT');
      expect((await mock.getProvider('openai')).secret_ref).toBe('secret://providers/openai/default');
    });

    it('lets only Owners and Admins change a connection', async () => {
      for (const scenario of ['team-developer', 'team-reviewer', 'team-viewer'] as const) {
        const mock = api(scenario);
        expect((await rejection(mock.testProvider('openai'))).code).toBe('PERMISSION_DENIED');
        expect((await rejection(mock.updateProvider('openai', { enabled: false }))).code).toBe('PERMISSION_DENIED');
      }
      expect((await api('solo').updateProvider('openai', { enabled: false })).enabled).toBe(false);
    });
  });

  describe('artifacts', () => {
    it('lists every version newest first, without content', async () => {
      const artifacts = await api('team-admin').listArtifacts();
      expect(artifacts.length).toBeGreaterThan(0);
      expect(artifacts.some((a) => 'content' in a || 'markdown' in a)).toBe(false);
      const dates = artifacts.map((a) => a.created_at);
      expect(dates).toEqual([...dates].sort().reverse());
    });

    it('keeps an earlier attempt as an older version of the same lineage', async () => {
      const artifacts = await api('team-admin').listArtifacts();
      const plans = artifacts.filter((a) => a.workflow_run_id === 'r-9' && a.schema === 'implementation_plan.v1');
      expect(plans.map((a) => a.version).sort()).toEqual([1, 2]);
      expect(new Set(plans.map((a) => a.lineage_id)).size).toBe(1);
      expect(new Set(plans.map((a) => a.content_hash)).size).toBe(2);
    });

    it('resolves every hash an agent run lists, and every source it names', async () => {
      const mock = api('team-admin');
      const [artifacts, run] = await Promise.all([mock.listArtifacts(), mock.getWorkflowRun('r-9')]);
      const hashes = run.agent_runs.flatMap((r) => r.artifacts.map((a) => a.content_hash));
      expect(hashes.length).toBeGreaterThan(0);
      for (const hash of hashes) expect(artifacts.some((a) => a.content_hash === hash)).toBe(true);
      const ids = new Set(artifacts.map((a) => a.id));
      for (const source of artifacts.flatMap((a) => a.provenance.source_artifact_ids)) expect(ids.has(source)).toBe(true);
    });

    it('returns the structured and the Markdown view for one version', async () => {
      const mock = api('team-admin');
      const [meta] = await mock.listArtifacts();
      const detail = await mock.getArtifact(meta.id);
      expect(detail.content['schema']).toBe(meta.schema);
      expect(detail.markdown.startsWith('# ')).toBe(true);
    });

    it('hides artifacts from projects the actor cannot read', async () => {
      const all = await api('team-admin').listArtifacts();
      const viewer = api('team-viewer');
      const visible = await viewer.listArtifacts();
      expect(visible.length).toBeLessThan(all.length);
      const hidden = all.find((a) => !visible.some((v) => v.id === a.id))!;
      expect((await rejection(viewer.getArtifact(hidden.id))).code).toBe('NOT_FOUND');
      expect((await rejection(viewer.getArtifact('missing'))).code).toBe('NOT_FOUND');
    });

    it('is empty in the empty scenario', async () => {
      expect(await api('empty').listArtifacts()).toEqual([]);
    });
  });

  describe('audit', () => {
    it('lists events newest first, each with an actor and a correlation id', async () => {
      const events = await allAudit(api('team-admin'));
      expect(events.length).toBeGreaterThan(0);
      const dates = events.map((e) => e.occurred_at);
      expect(dates).toEqual([...dates].sort().reverse());
      expect(new Set(events.map((e) => e.id)).size).toBe(events.length);
      expect(events.every((e) => e.actor.label && e.correlation_id)).toBe(true);
      expect(new Set(events.map((e) => e.actor.kind))).toEqual(new Set(['user', 'agent', 'system']));
      expect(new Set(events.map((e) => e.result))).toEqual(new Set(['success', 'denied', 'failure']));
    });

    it('never carries a redacted value', async () => {
      const events = await allAudit(api('team-admin'));
      const redacted = events.flatMap((e) => e.details).filter((d) => d.redacted);
      expect(redacted.length).toBeGreaterThan(0);
      expect(redacted.every((d) => d.value === null)).toBe(true);
    });

    it('shows a Developer only their own projects, and organization-level events only to Owners and Admins', async () => {
      const all = await allAudit(api('team-admin'));
      expect(all.some((e) => e.project_id === null)).toBe(true);

      const visible = await allAudit(api('team-developer'));
      expect(visible.length).toBeGreaterThan(0);
      expect(visible.length).toBeLessThan(all.length);
      expect(visible.some((e) => e.project_id === null || e.project_id === 'p-cobalt')).toBe(false);
    });

    it('refuses a Viewer, who has no audit.read anywhere', async () => {
      expect((await rejection(api('team-viewer').listAuditEvents())).code).toBe('PERMISSION_DENIED');
    });

    it('is empty in the empty scenario', async () => {
      expect(await allAudit(api('empty'))).toEqual([]);
    });

    it('records a decision, a grant change and a run command as new events at the top', async () => {
      const mock = api('team-admin');
      const before = (await allAudit(mock)).length;

      const pending = (await mock.listApprovals()).find((a) => a.status === 'pending')!;
      await mock.approve(pending.id);
      await mock.setApprovalGrant('p-beacon', 'u-senior', true);
      await mock.controlWorkflowRun('r-6', 'pause');

      const events = await allAudit(mock);
      expect(events.length).toBe(before + 3);
      expect(events.slice(0, 3).map((e) => e.action).sort()).toEqual([
        'approval.approved',
        'approval_grant.changed',
        'workflow_run.paused',
      ]);
      expect(events[0].actor).toEqual({ kind: 'user', id: 'u-admin', label: 'Adam Admin' });
      expect(new Set(events.map((e) => e.id)).size).toBe(events.length);
    });

    it('records nothing when a grant does not change or a call is refused', async () => {
      const mock = api('team-developer');
      const before = (await allAudit(mock)).length;
      await rejection(mock.setApprovalGrant('p-atlas', 'u-junior', true));
      const pending = (await mock.listApprovals()).find((a) => a.status === 'pending')!;
      await rejection(mock.approve(pending.id));
      expect((await allAudit(mock)).length).toBe(before);

      const admin = api('team-admin');
      const count = (await allAudit(admin)).length;
      await admin.setApprovalGrant('p-atlas', 'u-senior', true);
      expect((await allAudit(admin)).length).toBe(count);
    });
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

describe('MockSaioApi organization and account', () => {
  it('shows every member their colleagues, but addresses only to Owners and Admins', async () => {
    const admin = await api('team-admin').listOrganizationMembers();
    expect(admin.map((m) => m.display_name)).toContain('Olivia Owner');
    expect(admin.every((m) => m.email !== null)).toBe(true);
    // Owners and Admins reach every project; a Developer counts only their own.
    expect(admin.find((m) => m.user_id === 'u-owner')?.project_count).toBe(3);
    expect(admin.find((m) => m.user_id === 'u-senior')?.project_count).toBe(2);

    const viewer = await api('team-viewer').listOrganizationMembers();
    expect(viewer.length).toBe(admin.length);
    expect(viewer.every((m) => m.email === null)).toBe(true);
  });

  it('keeps invitations and every member change away from roles without organization.manage', async () => {
    const mock = api('team-developer');
    const audited = (await allAudit(mock)).length;
    expect((await rejection(mock.listInvitations())).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.createInvitation({ email: 'new@example.test', role: 'viewer' }))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.revokeInvitation('inv-grace'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.updateOrganizationMember('u-viewer', 'reviewer'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.removeOrganizationMember('u-viewer'))).code).toBe('PERMISSION_DENIED');
    expect((await allAudit(mock)).length).toBe(audited);
  });

  it('changes a role and records who did it', async () => {
    const mock = api('team-admin');
    const changed = await mock.updateOrganizationMember('u-viewer', 'reviewer');
    expect(changed.role).toBe('reviewer');
    expect((await mock.listOrganizationMembers()).find((m) => m.user_id === 'u-viewer')?.role).toBe('reviewer');

    const [event] = await allAudit(mock);
    expect(event).toMatchObject({
      action: 'organization_member.role_changed',
      actor: { id: 'u-admin', label: 'Adam Admin' },
      project_id: null,
      permission: 'organization.manage',
      target: { id: 'u-viewer' },
    });
    expect(event.details).toEqual([
      { key: 'previous_role', value: 'viewer', redacted: false },
      { key: 'role', value: 'reviewer', redacted: false },
    ]);
  });

  it('records nothing when the role stays the same', async () => {
    const mock = api('team-admin');
    const before = (await allAudit(mock)).length;
    await mock.updateOrganizationMember('u-viewer', 'viewer');
    expect((await allAudit(mock)).length).toBe(before);
  });

  it('never lets an Admin act on an Owner or grant Owner, and nobody act on themselves', async () => {
    const mock = api('team-admin');
    expect((await rejection(mock.updateOrganizationMember('u-owner', 'viewer'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.removeOrganizationMember('u-owner'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.updateOrganizationMember('u-viewer', 'owner'))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.createInvitation({ email: 'boss@example.test', role: 'owner' }))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.updateOrganizationMember('u-admin', 'viewer'))).code).toBe('CONFLICT');
    expect((await rejection(mock.removeOrganizationMember('u-admin'))).code).toBe('CONFLICT');
    expect((await rejection(mock.removeOrganizationMember('u-ghost'))).code).toBe('NOT_FOUND');

    // The only Owner of a solo workspace cannot leave it either.
    expect((await rejection(api('solo').removeOrganizationMember('u-solo'))).code).toBe('CONFLICT');
  });

  it('removes a member together with their project memberships', async () => {
    const mock = api('team-admin');
    await mock.removeOrganizationMember('u-junior');
    expect((await mock.listOrganizationMembers()).some((m) => m.user_id === 'u-junior')).toBe(false);
    expect((await mock.listProjectMembers('p-atlas')).some((m) => m.user_id === 'u-junior')).toBe(false);
    expect((await allAudit(mock))[0]).toMatchObject({ action: 'organization_member.removed', target: { id: 'u-junior' } });
  });

  it('creates, rejects and revokes invitations', async () => {
    const mock = api('team-admin');
    const before = await mock.listInvitations();
    expect(before.length).toBeGreaterThan(0);

    const created = await mock.createInvitation({ email: '  New.Person@Example.test ', role: 'developer' });
    expect(created).toMatchObject({ email: 'new.person@example.test', role: 'developer', invited_by: 'Adam Admin' });
    expect(Date.parse(created.expires_at) - Date.parse(created.created_at)).toBe(7 * 86_400_000);
    expect((await mock.listInvitations())[0].id).toBe(created.id);

    expect((await rejection(mock.createInvitation({ email: 'not-an-email', role: 'viewer' }))).code).toBe('VALIDATION_FAILED');
    expect((await rejection(mock.createInvitation({ email: 'NEW.person@example.test', role: 'viewer' }))).code).toBe('CONFLICT');
    expect((await rejection(mock.createInvitation({ email: 'u-viewer@example.test', role: 'viewer' }))).code).toBe('CONFLICT');

    await mock.revokeInvitation(created.id);
    expect((await mock.listInvitations()).length).toBe(before.length);
    expect((await rejection(mock.revokeInvitation(created.id))).code).toBe('NOT_FOUND');
    expect((await allAudit(mock)).slice(0, 2).map((e) => e.action)).toEqual(['invitation.revoked', 'invitation.created']);
  });

  it('lets anyone rename themselves, everywhere, and refuses a blank name', async () => {
    const mock = api('team-viewer');
    const user = await mock.updateAccount({ display_name: '  Vic V.  ' });
    expect(user.display_name).toBe('Vic V.');
    expect((await mock.getSession()).user.display_name).toBe('Vic V.');
    expect((await mock.listOrganizationMembers()).find((m) => m.user_id === 'u-viewer')?.display_name).toBe('Vic V.');
    expect((await mock.listProjectMembers('p-atlas')).find((m) => m.user_id === 'u-viewer')?.display_name).toBe('Vic V.');
    expect((await rejection(mock.updateAccount({ display_name: '   ' }))).code).toBe('VALIDATION_FAILED');

    // The shared fixtures stay untouched for the next scenario.
    expect((await api('team-viewer').getSession()).user.display_name).toBe('Victor Viewer');
  });
});

describe('MockSaioApi notifications', () => {
  it('delivers only what the actor may read, with organization-level alerts for Owners and Admins', async () => {
    const admin = await allNotifications(api('team-admin'));
    expect(admin.some((n) => n.project_id === null)).toBe(true);
    expect(admin.map((n) => n.created_at)).toEqual([...admin.map((n) => n.created_at)].sort().reverse());

    const viewerApi = api('team-viewer');
    const viewer = await allNotifications(viewerApi);
    const projects = (await viewerApi.getSession()).memberships.map((m) => m.project_id);
    expect(viewer.length).toBeGreaterThan(0);
    expect(viewer.length).toBeLessThan(admin.length);
    expect(viewer.every((n) => n.project_id !== null && projects.includes(n.project_id))).toBe(true);
  });

  it('marks notifications read and unread, and refuses an unknown id without changing anything', async () => {
    const mock = api('team-admin');
    const [first] = (await allNotifications(mock)).filter((n) => !n.read_at);

    expect((await mock.markNotifications({ ids: [first.id], read: true }))[0].read_at).not.toBeNull();
    expect((await allNotifications(mock)).find((n) => n.id === first.id)?.read_at).not.toBeNull();
    expect((await mock.markNotifications({ ids: [first.id], read: false }))[0].read_at).toBeNull();

    const unread = (await allNotifications(mock)).filter((n) => !n.read_at).length;
    expect((await rejection(mock.markNotifications({ ids: [first.id, 'n-ghost'], read: true }))).code).toBe('NOT_FOUND');
    expect((await allNotifications(mock)).filter((n) => !n.read_at).length).toBe(unread);
  });

  it('cannot mark a notification of a project the actor cannot read', async () => {
    const organizationLevel = (await allNotifications(api('team-admin'))).find((n) => n.project_id === null);
    expect(organizationLevel).toBeDefined();
    const viewer = api('team-viewer');
    expect((await rejection(viewer.markNotifications({ ids: [organizationLevel!.id], read: true }))).code).toBe('NOT_FOUND');
  });

  it('starts with in-app on for every kind and no other channel', async () => {
    const prefs = await api('team-developer').getNotificationPreferences();
    expect(prefs.length).toBe(8);
    for (const p of prefs) {
      expect(p.channels).toEqual({ in_app: true, email: false, slack: false, discord: false, webhook: false, desktop: false });
    }
  });

  it('stops delivering a kind switched off in-app, and audits the change', async () => {
    const mock = api('team-admin');
    const before = await allNotifications(mock);
    const kind = before[0].kind;
    const prefs = await mock.getNotificationPreferences();
    const next = prefs.map((p) => (p.kind === kind ? { ...p, channels: { ...p.channels, in_app: false } } : p));

    await mock.updateNotificationPreferences(next);
    const after = await allNotifications(mock);
    expect(after.some((n) => n.kind === kind)).toBe(false);
    expect(after.length).toBe(before.filter((n) => n.kind !== kind).length);
    expect((await allAudit(mock))[0]).toMatchObject({
      action: 'account.notification_preferences_updated',
      actor: { id: 'u-admin' },
      project_id: null,
      permission: null,
    });
  });

  it('refuses channels without an adapter and incomplete or repeated kinds', async () => {
    const mock = api('team-admin');
    const prefs = await mock.getNotificationPreferences();
    const audited = (await allAudit(mock)).length;

    const email = prefs.map((p, i) => (i === 0 ? { ...p, channels: { ...p.channels, email: true } } : p));
    expect((await rejection(mock.updateNotificationPreferences(email))).code).toBe('VALIDATION_FAILED');
    expect((await rejection(mock.updateNotificationPreferences(prefs.slice(1)))).code).toBe('VALIDATION_FAILED');
    expect((await rejection(mock.updateNotificationPreferences([...prefs.slice(1), prefs[1]]))).code).toBe('VALIDATION_FAILED');

    expect((await mock.getNotificationPreferences())).toEqual(prefs);
    expect((await allAudit(mock)).length).toBe(audited);
  });

  it('has nothing to deliver in the empty scenario', async () => {
    expect(await allNotifications(api('empty'))).toEqual([]);
  });
});

describe('MockSaioApi platform', () => {
  it('lets everyone read the settings, references, plugins and health, and never exposes a secret value', async () => {
    const viewer = api('team-viewer');
    expect((await viewer.getPlatformSettings()).budget.max_cost_per_task).toBe(20);
    expect((await viewer.listPlugins()).length).toBeGreaterThan(0);
    expect((await viewer.listHealthChecks()).length).toBe(8);
    const secrets = await viewer.listSecretReferences();
    expect(secrets.every((s) => /^secret:\/\/[\w./-]+$/.test(s.reference))).toBe(true);
    expect(JSON.stringify(secrets)).not.toMatch(/value|sk-/);
  });

  it('shows the providers that use a reference', async () => {
    const secrets = await api('team-admin').listSecretReferences();
    expect(secrets.find((s) => s.reference === 'secret://providers/openai/default')?.used_by.length).toBe(1);
    expect(secrets.find((s) => s.reference === 'secret://notifications/slack/webhook')?.used_by).toEqual([]);
  });

  it('refuses every change to a role that cannot manage the platform, and changes nothing', async () => {
    const mock = api('team-developer');
    const audited = (await allAudit(mock)).length;
    const settings = await mock.getPlatformSettings();
    const secrets = await mock.listSecretReferences();
    const plugins = await mock.listPlugins();

    expect((await rejection(mock.updatePlatformSettings({ budget: settings.budget }))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.createSecretReference({ reference: 'secret://a/b', scope: 'organization' }))).code).toBe(
      'PERMISSION_DENIED',
    );
    expect((await rejection(mock.deleteSecretReference(secrets.at(-1)!.id))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.setPluginEnabled('linear', true))).code).toBe('PERMISSION_DENIED');
    expect((await rejection(mock.runHealthChecks())).code).toBe('PERMISSION_DENIED');

    expect(await mock.getPlatformSettings()).toEqual(settings);
    expect(await mock.listSecretReferences()).toEqual(secrets);
    expect(await mock.listPlugins()).toEqual(plugins);
    expect((await allAudit(mock)).length).toBe(audited);
  });

  it('saves valid settings and audits the change', async () => {
    const mock = api('team-admin');
    const { budget, tool_policy } = await mock.getPlatformSettings();

    const saved = await mock.updatePlatformSettings({
      budget: { ...budget, max_cost_per_task: 12.5, on_threshold: 'stop' },
      tool_policy: { ...tool_policy, allowlist: [...tool_policy.allowlist, 'api.example.com'] },
    });
    expect(saved.budget).toMatchObject({ max_cost_per_task: 12.5, on_threshold: 'stop' });
    expect((await mock.getPlatformSettings()).tool_policy.allowlist).toContain('api.example.com');
    expect((await allAudit(mock))[0]).toMatchObject({
      action: 'platform.settings_updated',
      actor: { id: 'u-admin' },
      project_id: null,
      permission: 'platform.manage',
    });
  });

  it('rejects invalid limits, thresholds, hosts and repeated entries without changing or auditing anything', async () => {
    const mock = api('team-admin');
    const before = await mock.getPlatformSettings();
    const audited = (await allAudit(mock)).length;
    const { budget, tool_policy } = before;
    const invalid = [
      { budget: { ...budget, max_cost_per_task: 0 } },
      { budget: { ...budget, max_agent_runs: 2.5 } },
      { budget: { ...budget, warning_threshold_percent: 101 } },
      { budget: { ...budget, warning_threshold_percent: 0 } },
      { tool_policy: { ...tool_policy, allowlist: ['https://example.com/path'] } },
      { tool_policy: { ...tool_policy, denied_paths: ['/a', '/a'] } },
      { tool_policy: { ...tool_policy, denied_commands: [''] } },
    ];
    for (const patch of invalid) expect((await rejection(mock.updatePlatformSettings(patch))).code).toBe('VALIDATION_FAILED');

    expect(await mock.getPlatformSettings()).toEqual(before);
    expect((await allAudit(mock)).length).toBe(audited);
  });

  it('adds a reference as unresolved, and refuses a pasted key, a malformed reference and a duplicate', async () => {
    const mock = api('team-admin');
    const created = await mock.createSecretReference({ reference: 'secret://providers/mistral/default', scope: 'organization' });
    expect(created).toMatchObject({ resolve_status: 'unresolved', used_by: [] });
    expect((await allAudit(mock))[0]).toMatchObject({ action: 'secret_reference.created', permission: 'secret.manage' });

    const count = (await mock.listSecretReferences()).length;
    for (const reference of ['sk-live-abcdefghijklmnopqrstuvwxyz', 'secret://', 'providers/openai/default']) {
      expect((await rejection(mock.createSecretReference({ reference, scope: 'organization' }))).code).toBe('VALIDATION_FAILED');
    }
    expect((await rejection(mock.createSecretReference({ reference: created.reference, scope: 'project' }))).code).toBe('CONFLICT');
    expect((await mock.listSecretReferences()).length).toBe(count);
  });

  it('removes an unused reference but refuses one a provider still uses', async () => {
    const mock = api('team-admin');
    const secrets = await mock.listSecretReferences();
    const inUse = secrets.find((s) => s.used_by.length > 0)!;
    const unused = secrets.find((s) => s.used_by.length === 0)!;

    expect((await rejection(mock.deleteSecretReference(inUse.id))).code).toBe('CONFLICT');
    expect((await rejection(mock.deleteSecretReference('s-ghost'))).code).toBe('NOT_FOUND');
    await mock.deleteSecretReference(unused.id);

    const after = await mock.listSecretReferences();
    expect(after.some((s) => s.id === unused.id)).toBe(false);
    expect(after.some((s) => s.id === inUse.id)).toBe(true);
    expect((await allAudit(mock))[0]).toMatchObject({ action: 'secret_reference.deleted', target: { label: unused.reference } });
  });

  it('switches a plugin on and off with an audit event, and refuses one without an adapter', async () => {
    const mock = api('team-admin');
    expect((await mock.setPluginEnabled('linear', true)).enabled).toBe(true);
    expect((await allAudit(mock))[0]).toMatchObject({ action: 'plugin.enabled', target: { id: 'linear' } });
    expect((await mock.setPluginEnabled('linear', false)).enabled).toBe(false);
    expect((await allAudit(mock))[0].action).toBe('plugin.disabled');

    expect((await rejection(mock.setPluginEnabled('slack', true))).code).toBe('CONFLICT');
    expect((await rejection(mock.setPluginEnabled('ghost', true))).code).toBe('NOT_FOUND');
    expect((await mock.setPluginEnabled('slack', false)).enabled).toBe(false);
  });

  it('runs scripted health checks and stamps the time', async () => {
    const mock = api('team-admin');
    const before = await mock.listHealthChecks();
    expect(before.find((h) => h.id === 'redis')?.status).toBe('degraded');

    const after = await mock.runHealthChecks();
    expect(after.find((h) => h.id === 'redis')?.status).toBe('healthy');
    expect(after.every((h) => h.checked_at !== null && h.checked_at > '2026-10-09T09:00:00Z')).toBe(true);
    expect(await mock.listHealthChecks()).toEqual(after);
  });

  it('starts a fresh workspace with defaults, no references or plugins, and checks that never ran', async () => {
    const mock = api('empty');
    expect((await mock.getPlatformSettings()).tool_policy.network_mode).toBe('disabled');
    expect(await mock.listSecretReferences()).toEqual([]);
    expect(await mock.listPlugins()).toEqual([]);
    expect((await mock.listHealthChecks()).every((h) => h.status === 'unknown' && h.checked_at === null)).toBe(true);
  });
});

describe('MockSaioApi audit of changes', () => {
  const latest = async (mock: MockSaioApi) => (await allAudit(mock))[0];

  it('records a project and its tasks', async () => {
    const admin = api('team-admin');
    const project = await admin.createProject({ name: 'Delta', description: '' });
    expect(await latest(admin)).toMatchObject({
      action: 'project.created',
      project_id: project.id,
      target: { kind: 'project', id: project.id, label: 'Delta' },
      permission: 'project.manage',
      actor: { kind: 'user', id: 'u-admin' },
    });

    const developer = api('team-developer');
    const task = await developer.createTask({
      project_id: 'p-atlas', title: 'New thing', description: '', acceptance_criteria: [], priority: 'low', labels: [],
    });
    expect(await latest(developer)).toMatchObject({ action: 'task.created', project_id: 'p-atlas', task_id: task.id });
    await developer.updateTask(task.id, { title: 'Renamed', priority: 'high' });
    expect(await latest(developer)).toMatchObject({
      action: 'task.updated',
      task_id: task.id,
      permission: 'task.manage',
      details: [{ key: 'changed_fields', value: 'title, priority', redacted: false }],
    });
  });

  it('records agent profile and flow saves, one event per version', async () => {
    const admin = api('team-admin');
    const { description, role, model_policy, instructions, permissions, limits, output_schema } =
      await admin.getAgentProfile('worker-impl');
    const created = await admin.createAgentProfile({
      name: 'Copy', description, role, model_policy, instructions, permissions, limits, output_schema,
    });
    expect(await latest(admin)).toMatchObject({ action: 'agent_profile.created', target: { id: created.id, label: 'Copy' } });
    await admin.updateAgentProfile(created.id, { description: 'changed' });
    expect(await latest(admin)).toMatchObject({
      action: 'agent_profile.edited',
      details: [{ key: 'version', value: '2', redacted: false }],
    });
    const count = (await allAudit(admin)).length;
    await admin.updateAgentProfile(created.id, { description: 'changed' });
    expect((await allAudit(admin)).length).toBe(count);

    const { nodes, rework_edges, settings } = await admin.getWorkflowDefinition('wf-hotfix');
    const flow = await admin.createWorkflowDefinition({ name: 'Mine', description: '', nodes, rework_edges, settings });
    expect(await latest(admin)).toMatchObject({ action: 'workflow_definition.created', target: { id: flow.id } });
    await admin.saveWorkflowDefinition(flow.id, { name: 'Mine 2', description: '', nodes, rework_edges, settings });
    expect(await latest(admin)).toMatchObject({
      action: 'workflow_definition.updated',
      details: [{ key: 'version', value: '2', redacted: false }],
    });
  });

  it('records a provider test and update without echoing a reference, and nothing when refused or unchanged', async () => {
    const admin = api('team-admin');
    await admin.testProvider('claude-code');
    expect(await latest(admin)).toMatchObject({
      action: 'provider.tested',
      target: { kind: 'provider', id: 'claude-code' },
      permission: 'provider.manage',
    });
    await admin.updateProvider('openai', { secret_ref: 'secret://openai/rotated' });
    const updated = await latest(admin);
    expect(updated).toMatchObject({ action: 'provider.updated', details: [{ key: 'secret_ref_changed', value: 'true' }] });
    expect(JSON.stringify(updated)).not.toContain('rotated');

    const count = (await allAudit(admin)).length;
    await admin.updateProvider('openai', { secret_ref: 'secret://openai/rotated' });
    await rejection(admin.updateProvider('openai', { secret_ref: 'sk-live-123' }));
    expect((await allAudit(admin)).length).toBe(count);
    const developer = api('team-developer');
    const before = (await allAudit(developer)).length;
    await rejection(developer.testProvider('openai'));
    expect((await allAudit(developer)).length).toBe(before);
  });
});

describe('MockSaioApi step 2 contract decisions', () => {
  describe('paging and filters', () => {
    it('pages audit events newest first without repeating or skipping one', async () => {
      const mock = api('team-admin');
      const all = await allAudit(mock);

      const first = await mock.listAuditEvents({ limit: 5 });
      expect(first.items).toEqual(all.slice(0, 5));
      expect(first.next_cursor).not.toBeNull();

      const pages = [first];
      while (pages[pages.length - 1].next_cursor) {
        pages.push(await mock.listAuditEvents({ limit: 5, cursor: pages[pages.length - 1].next_cursor! }));
      }
      expect(pages.flatMap((p) => p.items)).toEqual(all);
      expect(pages[pages.length - 1].next_cursor).toBeNull();
    });

    it('keeps a page stable when newer events arrive after it was read', async () => {
      const mock = api('team-admin');
      const first = await mock.listAuditEvents({ limit: 5 });
      await mock.controlWorkflowRun('r-6', 'pause');
      const second = await mock.listAuditEvents({ limit: 5, cursor: first.next_cursor! });
      const all = await allAudit(mock);
      // The new event sits before the first page; the second page continues exactly where the first stopped.
      expect(second.items).toEqual(all.slice(6, 11));
    });

    it('refuses a bad limit, a malformed cursor and a cursor reused with other filters', async () => {
      const mock = api('team-admin');
      expect((await rejection(mock.listAuditEvents({ limit: 0 }))).code).toBe('VALIDATION_FAILED');
      expect((await rejection(mock.listAuditEvents({ limit: 201 }))).code).toBe('VALIDATION_FAILED');
      expect((await rejection(mock.listAuditEvents({ cursor: 'not-a-cursor' }))).code).toBe('VALIDATION_FAILED');

      const { next_cursor } = await mock.listAuditEvents({ limit: 2, result: 'success' });
      expect(next_cursor).not.toBeNull();
      expect((await rejection(mock.listAuditEvents({ limit: 2, result: 'denied', cursor: next_cursor! }))).code).toBe(
        'VALIDATION_FAILED',
      );
      expect((await mock.listAuditEvents({ limit: 2, result: 'success', cursor: next_cursor! })).items.length).toBe(2);
    });

    it('filters audit events on the server, including search and organization-level events', async () => {
      const mock = api('team-admin');
      const denied = await allAudit(mock, { result: 'denied', actor_kind: 'agent' });
      expect(denied.length).toBeGreaterThan(0);
      expect(denied.every((e) => e.result === 'denied' && e.actor.kind === 'agent')).toBe(true);

      const organization = await allAudit(mock, { project_id: ORGANIZATION });
      expect(organization.length).toBeGreaterThan(0);
      expect(organization.every((e) => e.project_id === null)).toBe(true);

      const found = await allAudit(mock, { q: 'CREDENTIAL' });
      expect(found.length).toBeGreaterThan(0);
      expect(found.every((e) => e.action.includes('credential'))).toBe(true);

      const run = (await allAudit(mock)).find((e) => e.workflow_run_id)!.workflow_run_id!;
      expect((await allAudit(mock, { workflow_run_id: run })).every((e) => e.workflow_run_id === run)).toBe(true);
    });

    it('applies filters after scoping, so a filter never widens access', async () => {
      const developer = api('team-developer');
      expect((await developer.listAuditEvents({ project_id: 'p-cobalt' })).items).toEqual([]);
      expect((await developer.listAuditEvents({ project_id: ORGANIZATION })).items).toEqual([]);
      expect((await allAudit(developer, { project_id: 'p-atlas' })).length).toBeGreaterThan(0);
    });

    it('filters and pages notifications, and counts unread ignoring the filters', async () => {
      const mock = api('team-admin');
      const all = await allNotifications(mock);
      const unread = all.filter((n) => !n.read_at);
      expect(unread.length).toBeGreaterThan(0);

      const page = await mock.listNotifications({ limit: 1, kind: all[0].kind });
      expect(page.items).toHaveLength(1);
      expect(page.unread_count).toBe(unread.length);

      const onlyUnread = await allNotifications(mock, { unread: true });
      expect(onlyUnread.map((n) => n.id)).toEqual(unread.map((n) => n.id));
      expect((await allNotifications(mock, { project_id: ORGANIZATION })).every((n) => n.project_id === null)).toBe(true);

      const { next_cursor } = await mock.listNotifications({ limit: 2 });
      expect((await rejection(mock.listNotifications({ limit: 2, unread: true, cursor: next_cursor! }))).code).toBe(
        'VALIDATION_FAILED',
      );
    });

    it('marks every own notification read up to a time, leaving later ones alone', async () => {
      const mock = api('team-admin');
      const all = await allNotifications(mock);
      const cut = all[2].created_at;
      const touched = await mock.markNotifications({ all: true, up_to: cut });

      const after = await allNotifications(mock);
      const upTo = Date.parse(cut);
      for (const n of after) {
        const before = all.find((b) => b.id === n.id)!;
        if (Date.parse(n.created_at) <= upTo) expect(n.read_at).not.toBeNull();
        else expect(n.read_at).toBe(before.read_at);
      }
      // Only what changed is returned, and doing it again changes nothing.
      expect(touched.every((n) => !all.find((b) => b.id === n.id)!.read_at)).toBe(true);
      expect(await mock.markNotifications({ all: true, up_to: cut })).toEqual([]);
    });

    it('keeps the first read time when marking read again, and refuses bad ids and times', async () => {
      const mock = api('team-admin');
      const [first] = (await allNotifications(mock)).filter((n) => !n.read_at);
      const [read] = await mock.markNotifications({ ids: [first.id], read: true });
      const [again] = await mock.markNotifications({ ids: [first.id], read: true });
      expect(again.read_at).toBe(read.read_at);

      expect((await rejection(mock.markNotifications({ ids: [], read: true }))).code).toBe('VALIDATION_FAILED');
      const many = Array.from({ length: 201 }, (_, i) => `n-${i}`);
      expect((await rejection(mock.markNotifications({ ids: many, read: true }))).code).toBe('VALIDATION_FAILED');
      expect((await rejection(mock.markNotifications({ all: true, up_to: 'yesterday' }))).code).toBe('VALIDATION_FAILED');
    });
  });

  describe('approval authority', () => {
    it('refuses a Developer who approves a gate in a run they started, and leaves it pending', async () => {
      const mock = api('team-developer-approver');
      const run = (await mock.listWorkflowRuns()).find((r) => r.id === 'r-2')!;
      expect(run.started_by_user_id).toBe('u-senior');

      expect((await rejection(mock.approve('ap-2'))).code).toBe('PERMISSION_DENIED');
      expect((await mock.listApprovals()).find((a) => a.id === 'ap-2')).toMatchObject({ status: 'pending', decision_authority: null });
    });

    it('lets that Developer reject it, and records the authority the decision relied on', async () => {
      const mock = api('team-developer-approver');
      const rejected = await mock.reject('ap-2', 'Wrong library');
      expect(rejected.status).toBe('rejected');
      expect(rejected.decision_authority).toEqual({
        organization_role: 'developer',
        project_role: 'developer',
        permissions: ['approval.grant'],
      });
    });

    it('lets the same Developer approve a gate in a run somebody else started', async () => {
      const approved = await api('team-developer-approver').approve('ap-1');
      expect(approved.status).toBe('approved');
      expect(approved.decision_authority?.permissions).toEqual(['approval.grant']);
    });

    it('lets an Admin approve, adding project.manage to the snapshot for a persistent grant', async () => {
      const mock = api('team-admin');
      expect((await mock.approve('ap-2')).decision_authority).toEqual({
        organization_role: 'admin',
        project_role: null,
        permissions: ['approval.grant'],
      });
      expect((await mock.approve('ap-3', 'persistent')).decision_authority?.permissions).toEqual([
        'approval.grant',
        'project.manage',
      ]);
    });

    it('lets a solo Owner approve a run they started', async () => {
      const mock = api('solo');
      const run = (await mock.listWorkflowRuns()).find((r) => r.id === 'r-s1')!;
      expect(run.started_by_user_id).toBe('u-solo');
      expect((await mock.approve('ap-s1')).status).toBe('approved');
    });

    it('records who started a run, and seeds one the system started', async () => {
      const developer = api('team-developer');
      expect((await developer.startWorkflowRun('t-a-1')).started_by_user_id).toBe('u-junior');
      expect((await api('team-admin').listWorkflowRuns()).find((r) => r.id === 'r-9')?.started_by_user_id).toBeNull();
    });
  });

  describe('models and transitions', () => {
    it('reports availability, with a disabled connection and unknown listings failing closed', async () => {
      const admin = api('team-admin');
      const models = await admin.listModels();
      expect(new Set(models.map((m) => m.availability))).toEqual(new Set(['available', 'unavailable', 'unknown']));

      expect(models.find((m) => m.id === 'gpt-mini')?.availability).toBe('available');
      await admin.updateProvider('openai', { enabled: false });
      const openai = (await admin.listModels()).filter((m) => m.provider_id === 'openai');
      expect(openai.length).toBeGreaterThan(0);
      expect(openai.every((m) => m.availability === 'unavailable')).toBe(true);
    });

    it('links a transition to the artifact it produced, and only to one that exists', async () => {
      const mock = api('team-admin');
      const artifacts = new Set((await mock.listArtifacts()).map((a) => a.id));
      const run = await mock.getWorkflowRun('r-1');

      const linked = run.transitions.filter((t) => t.artifact_id !== null);
      expect(linked.map((t) => t.new_state)).toContain('AWAITING_APPROVAL');
      expect(linked.every((t) => artifacts.has(t.artifact_id!))).toBe(true);
      expect(run.transitions[0].artifact_id).toBeNull();
    });
  });
});
