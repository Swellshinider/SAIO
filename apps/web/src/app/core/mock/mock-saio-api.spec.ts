import { PROJECT_IMPORT_SECTIONS, ProjectInput } from '../models';
import { MockSaioApi } from './mock-saio-api';

const input: ProjectInput = { name: 'New Project', description: '', repository_path: 'C:/Projects/new' };
const solo = 'p-solo';
const beacon = 'p-beacon';

function api() {
  const mock = new MockSaioApi();
  mock.latencyMs = 0;
  return mock;
}

afterEach(() => sessionStorage.clear());

describe('project catalog and mock isolation', () => {
  it('starts manual projects with empty work and default project configuration', async () => {
    const mock = api();
    const project = await mock.createProject(input);
    expect(await mock.getProject(project.id)).toEqual(project);
    expect(await mock.listTasks(project.id)).toEqual([]);
    expect(await mock.listWorkflowRuns(project.id)).toEqual([]);
    expect(await mock.listAgentProfiles(project.id)).toEqual([]);
    expect(await mock.listWorkflowDefinitions(project.id)).toEqual([]);
    expect((await mock.listProviders(project.id)).every((provider) => !provider.enabled)).toBe(true);
  });

  it('copies only selected parts and starts with no operational history from the source', async () => {
    const mock = api();
    const project = await mock.createProject({
      ...input, import_from: { project_id: beacon, sections: ['budget'] },
    });
    expect((await mock.getPlatformSettings(project.id)).budget).toEqual((await mock.getPlatformSettings(beacon)).budget);
    expect(await mock.listAgentProfiles(project.id)).toEqual([]);
    expect(await mock.listWorkflowRuns(project.id)).toEqual([]);
    expect(await mock.listTasks(project.id)).toEqual([]);
  });

  it('keeps workflow references intact and copied data independent in both directions', async () => {
    const mock = api();
    const project = await mock.createProject({
      ...input, import_from: { project_id: solo, sections: [...PROJECT_IMPORT_SECTIONS] },
    });
    const agents = await mock.listAgentProfiles(project.id);
    const referenced = (await mock.listWorkflowDefinitions(project.id)).flatMap((flow) =>
      flow.nodes.flatMap((node) => node.profile_id ? [node.profile_id] : []),
    );
    expect(agents.map((agent) => agent.id)).toEqual(expect.arrayContaining(referenced));
    expect(agents.every((agent) => agent.version === 1 && agent.versions.length === 1)).toBe(true);
    expect((await mock.listProviders(project.id)).every((provider) => provider.last_checked_at === null)).toBe(true);
    expect(await mock.listProviders(project.id)).not.toEqual(await mock.listProviders(solo));

    const [agent] = agents;
    await mock.updateAgentProfile(solo, agent.id, { name: 'Source edit' });
    expect((await mock.getAgentProfile(project.id, agent.id)).name).toBe(agent.name);
    await mock.updateAgentProfile(project.id, agent.id, { name: 'Copy edit' });
    expect((await mock.getAgentProfile(solo, agent.id)).name).toBe('Source edit');

    const { tool_policy } = await mock.getPlatformSettings(project.id);
    await mock.updatePlatformSettings(project.id, { tool_policy: { ...tool_policy, allowlist: ['example.test'] } });
    expect((await mock.getPlatformSettings(solo)).tool_policy.allowlist).not.toContain('example.test');
  });

  it('rejects invalid copies atomically and detects duplicate paths', async () => {
    const mock = api();
    await expect(mock.createProject({ ...input, repository_path: ' ' })).rejects.toMatchObject({ code: 'VALIDATION_FAILED' });
    await expect(mock.createProject({ ...input, import_from: { project_id: 'missing', sections: ['agents'] } }))
      .rejects.toMatchObject({ code: 'NOT_FOUND' });
    await expect(mock.createProject({ ...input, import_from: { project_id: solo, sections: ['flows'] } }))
      .rejects.toMatchObject({ code: 'VALIDATION_FAILED' });
    expect(await mock.listProjects()).toHaveLength(2);
    await mock.createProject(input);
    await expect(mock.createProject({ ...input, repository_path: ' C:/Projects/new ' }))
      .rejects.toMatchObject({ code: 'CONFLICT' });
  });

  it('rejects accesses crossing project or run boundaries, including writes', async () => {
    const mock = api();
    const [task] = await mock.listTasks(solo);
    const [artifact] = await mock.listArtifacts(solo, 'r-s1');
    await expect(mock.updateTask(beacon, task.id, { status: 'done' })).rejects.toMatchObject({ code: 'NOT_FOUND' });
    await expect(mock.getWorkflowRun(beacon, 'r-s1')).rejects.toMatchObject({ code: 'NOT_FOUND' });
    await expect(mock.approve(beacon, 'r-s1', 'ap-s1')).rejects.toMatchObject({ code: 'NOT_FOUND' });
    await expect(mock.approve(solo, 'r-s2', 'ap-s1')).rejects.toMatchObject({ code: 'NOT_FOUND' });
    await expect(mock.getArtifact(solo, 'r-s2', artifact.id)).rejects.toMatchObject({ code: 'NOT_FOUND' });
    expect(await mock.getTask(solo, task.id)).toEqual(task);
  });

  it('records an operator’s one-time decision in the run timeline', async () => {
    const mock = api();
    const approval = await mock.approve(solo, 'r-s1', 'ap-s1');
    expect(approval).toMatchObject({ status: 'approved', decided_by_user_id: 'u-solo' });
    expect((await mock.getWorkflowRun(solo, 'r-s1')).events.at(-1)?.type).toBe('approval.approved');
    await expect(mock.reject(solo, 'r-s1', approval.id, 'Already handled')).rejects.toMatchObject({ code: 'CONFLICT' });
  });

  it('starts a scoped illustrative run and supports its pause, resume and cancel controls', async () => {
    const mock = api();
    const run = await mock.startWorkflowRun(beacon, 't-beacon');
    expect(run).toMatchObject({ project_id: beacon, state: 'CREATED' });
    expect((await mock.controlWorkflowRun(beacon, run.id, 'pause')).state).toBe('PAUSED');
    expect((await mock.controlWorkflowRun(beacon, run.id, 'resume')).state).toBe('CREATED');
    expect((await mock.controlWorkflowRun(beacon, run.id, 'cancel')).state).toBe('CANCELLED');
  });

  it('snapshots the project limits when starting a run', async () => {
    const mock = api();
    const { budget } = await mock.getPlatformSettings(beacon);
    await mock.updatePlatformSettings(beacon, {
      budget: { ...budget, max_cost_per_task: 1, max_total_tokens: 1_000 },
    });
    const run = await mock.startWorkflowRun(beacon, 't-beacon');
    await mock.updatePlatformSettings(beacon, { budget });
    expect((await mock.getWorkflowRun(beacon, run.id)).budget)
      .toEqual({ max_cost_usd: 1, max_total_tokens: 1_000 });
  });

  it('returns the scripted status and diagnostics when testing providers in a copied project', async () => {
    const mock = api();
    const project = await mock.createProject({
      ...input, import_from: { project_id: solo, sections: ['providers'] },
    });
    expect((await mock.getProvider(project.id, 'openai')).diagnostics.authenticated).toBe('unknown');
    await expect(mock.testProvider(project.id, 'openai')).resolves.toMatchObject({
      status: 'available',
      diagnostics: { installed: 'not_applicable', authenticated: 'pass', reachable: 'pass', quota_ok: 'pass' },
      last_checked_at: expect.any(String),
    });
    await expect(mock.testProvider(project.id, 'codex')).resolves.toMatchObject({
      status: 'misconfigured',
      diagnostics: { authenticated: 'fail' },
    });
  });
});
