import { Injectable } from '@angular/core';
import {
  AgentProfile,
  AgentProfileInput,
  AgentProfilePatch,
  ApiError,
  ApiErrorCode,
  Approval,
  Artifact,
  ArtifactDetail,
  BUDGET_ACTIONS,
  ESCALATIONS,
  Model,
  POLICY_NETWORK_MODES,
  PROJECT_IMPORT_SECTIONS,
  PlatformSettings,
  PlatformSettingsPatch,
  Project,
  ProjectInput,
  Provider,
  ProviderPatch,
  SAIO_SOURCE,
  TERMINAL_STATES,
  Task,
  TaskInput,
  TaskPatch,
  WorkflowDefinition,
  WorkflowDefinitionInput,
  WorkflowRun,
  WorkflowRunCommand,
  WorkflowRunDetail,
  WorkflowState,
} from '../models';
import { SaioApi, ScenarioId, SimulationInfo } from '../saio-api';
import { hasErrors, validateFlow } from '../flow/flow-validation';
import { OPERATOR, ProjectData, eventType, exampleProjects, exampleProviders, newProjectData, run as buildRun } from './scenarios';

const STORAGE_KEY = 'saio.mock.scenario';

/** A host such as `api.example.com` or `*.example.com`, without scheme or path. */
const HOST = /^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+(:\d{1,5})?$/i;
const MAX_POLICY_ENTRY = 120;

/** States in which the run is idle on purpose, so its nodes stay `waiting` rather than `running`. */
const WAITING_STATES: readonly WorkflowState[] = ['AWAITING_APPROVAL', 'BLOCKED', 'AWAITING_USER_DECISION'];

const SCENARIOS: readonly ScenarioId[] = [
  'solo',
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

const positive = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value) && value > 0;
const whole = (value: unknown): value is number => positive(value) && Number.isInteger(value);
const validList = (list: unknown, entry: (value: string) => boolean): boolean =>
  Array.isArray(list) &&
  new Set(list).size === list.length &&
  list.every((v) => typeof v === 'string' && v.trim() === v && v.length > 0 && v.length <= MAX_POLICY_ENTRY && entry(v));

/** The checks the backend must make before it accepts new project settings. */
function validSettings(patch: PlatformSettingsPatch): boolean {
  const { budget: b, tool_policy: t } = patch;
  const budget =
    b === undefined ||
    (positive(b.max_cost_per_task) &&
      whole(b.max_agent_runs) &&
      whole(b.max_total_tokens) &&
      whole(b.max_runtime_minutes) &&
      Number.isInteger(b.warning_threshold_percent) &&
      b.warning_threshold_percent >= 1 &&
      b.warning_threshold_percent <= 100 &&
      BUDGET_ACTIONS.includes(b.on_threshold));
  const policy =
    t === undefined ||
    (POLICY_NETWORK_MODES.includes(t.network_mode) &&
      ESCALATIONS.includes(t.escalation_default) &&
      validList(t.allowlist, (v) => HOST.test(v)) &&
      validList(t.denied_paths, () => true) &&
      validList(t.denied_commands, () => true));
  return budget && policy;
}

function toSummary(r: WorkflowRunDetail): WorkflowRun {
  return {
    id: r.id,
    project_id: r.project_id,
    task_id: r.task_id,
    workflow_definition_id: r.workflow_definition_id,
    workflow_definition_version: r.workflow_definition_version,
    started_by_user_id: r.started_by_user_id,
    state: r.state,
    started_at: r.started_at,
    updated_at: r.updated_at,
  };
}

function find<T extends { id: string }>(items: T[], id: string): T {
  const item = items.find((entry) => entry.id === id);
  if (!item) throw apiError('NOT_FOUND');
  return item;
}

function isBlocked(data: ProjectData, task: Task): boolean {
  return task.blocked_by.some((id) => !data.tasks.some((other) => other.id === id && other.status === 'done'));
}

function hasActiveRun(data: ProjectData, task: Task): boolean {
  return data.runs.some((run) => run.task_id === task.id && !TERMINAL_STATES.includes(run.state));
}

@Injectable()
export class MockSaioApi extends SaioApi {
  /** Simulated network delay. Tests set this to 0. */
  latencyMs = 250;

  readonly simulation: SimulationInfo;
  private readonly scenario = storedScenario();
  private readonly projects = this.scenario === 'empty' ? [] : exampleProjects();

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

  listProjects(): Promise<Project[]> {
    return this.respond(() => structuredClone(this.projects.map(({ project }) => project)));
  }

  getProject(id: string): Promise<Project> {
    return this.inProject(id, ({ project }) => structuredClone(project));
  }

  createProject(input: ProjectInput): Promise<Project> {
    return this.respond(() => {
      const name = input.name.trim();
      const repository_path = input.repository_path.trim();
      if (!name || !repository_path) throw apiError('VALIDATION_FAILED');
      if (this.projects.some(({ project }) => project.repository_path === repository_path)) throw apiError('CONFLICT');
      const created_at = new Date().toISOString();
      const project = { id: crypto.randomUUID(), name, repository_path, description: input.description.trim(), created_at };
      const data = newProjectData(project);
      if (input.import_from) {
        const source = this.projectData(input.import_from.project_id);
        const sections = new Set(input.import_from.sections);
        if (!sections.size || [...sections].some((section) => !PROJECT_IMPORT_SECTIONS.includes(section)) ||
            (sections.has('flows') && !sections.has('agents'))) throw apiError('VALIDATION_FAILED');
        const version = { version: 1, created_at, actor: OPERATOR.display_name };
        if (sections.has('agents')) data.agents = structuredClone(source.agents).map((agent) => ({
          ...agent, version: 1, updated_at: created_at, versions: [{ ...version, change: 'created' }],
        }));
        if (sections.has('flows')) data.flows = structuredClone(source.flows).map((flow) => ({
          ...flow, version: 1, updated_at: created_at, versions: [version],
        }));
        if (sections.has('providers')) {
          for (const provider of data.providers) {
            provider.enabled = source.providers.some((entry) => entry.id === provider.id && entry.enabled);
          }
        }
        if (sections.has('budget')) data.settings.budget = structuredClone(source.settings.budget);
        if (sections.has('tool_policy')) data.settings.tool_policy = structuredClone(source.settings.tool_policy);
      }
      this.record(data, input.import_from ? 'project.copied' : 'project.created');
      this.projects.push(data);
      return structuredClone(project);
    });
  }

  listAgentProfiles(projectId: string): Promise<AgentProfile[]> {
    return this.inProject(projectId, (data) => structuredClone(data.agents));
  }

  getAgentProfile(projectId: string, id: string): Promise<AgentProfile> {
    return this.inProject(projectId, (data) => structuredClone(find(data.agents, id)));
  }

  createAgentProfile(projectId: string, input: AgentProfileInput): Promise<AgentProfile> {
    return this.inProject(projectId, (data) => {

      const name = input.name.trim();
      const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
      const now = new Date().toISOString();
      const created: AgentProfile = {
        ...structuredClone(input),
        id: `${slug || 'agent'}-${crypto.randomUUID().slice(0, 4)}`,
        name,
        description: input.description.trim(),
        version: 1,
        enabled: true,
        updated_at: now,
        versions: [{ version: 1, created_at: now, actor: OPERATOR.display_name, change: 'created' }],
      };
      data.agents.push(created);
      this.record(data, 'agent_profile.' + 'created');
      return structuredClone(created);
    });
  }

  updateAgentProfile(projectId: string, id: string, patch: AgentProfilePatch): Promise<AgentProfile> {
    return this.inProject(projectId, (data) => {
      const agent = find(data.agents, id);

      const { enabled, ...content } = patch;
      const edited = Object.entries(content).some(
        ([key, value]) => JSON.stringify(agent[key as keyof AgentProfileInput]) !== JSON.stringify(value),
      );
      const toggled = enabled !== undefined && enabled !== agent.enabled;
      if (edited || toggled) {
        Object.assign(agent, structuredClone(content));
        if (toggled) agent.enabled = enabled;
        const now = new Date().toISOString();
        agent.version += 1;
        agent.updated_at = now;
        agent.versions.push({
          version: agent.version,
          created_at: now,
          actor: OPERATOR.display_name,
          change: edited ? 'edited' : agent.enabled ? 'enabled' : 'disabled',
        });
        this.record(data, 'agent_profile.' + agent.versions[agent.versions.length - 1].change);
      }
      return structuredClone(agent);
    });
  }

  listWorkflowDefinitions(projectId: string): Promise<WorkflowDefinition[]> {
    return this.inProject(projectId, (data) => structuredClone(data.flows));
  }

  getWorkflowDefinition(projectId: string, id: string): Promise<WorkflowDefinition> {
    return this.inProject(projectId, (data) => structuredClone(find(data.flows, id)));
  }

  createWorkflowDefinition(projectId: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition> {
    return this.inProject(projectId, (data) => {
      if (hasErrors(validateFlow(input, data.agents))) throw apiError('VALIDATION_FAILED');

      const name = input.name.trim();
      const slug = name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
      const now = new Date().toISOString();
      const created: WorkflowDefinition = {
        ...structuredClone(input),
        id: `wf-${slug || 'flow'}-${crypto.randomUUID().slice(0, 4)}`,
        name,
        description: input.description.trim(),
        version: 1,
        template: false,
        updated_at: now,
        versions: [{ version: 1, created_at: now, actor: OPERATOR.display_name }],
      };
      data.flows.push(created);
      this.record(data, 'workflow_definition.created');
      return structuredClone(created);
    });
  }

  saveWorkflowDefinition(projectId: string, id: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition> {
    return this.inProject(projectId, (data) => {
      const flow = find(data.flows, id);
      if (flow.template) throw apiError('CONFLICT');
      if (hasErrors(validateFlow(input, data.agents))) throw apiError('VALIDATION_FAILED');

      const content = {
        name: flow.name,
        description: flow.description,
        nodes: flow.nodes,
        rework_edges: flow.rework_edges,
        settings: flow.settings,
      };
      if (JSON.stringify(content) === JSON.stringify(input)) return structuredClone(flow);

      Object.assign(flow, structuredClone(input));
      flow.version += 1;
      flow.updated_at = new Date().toISOString();
      flow.versions.push({
        version: flow.version,
        created_at: flow.updated_at,
        actor: OPERATOR.display_name,
      });
      this.record(data, 'workflow_definition.updated');
      return structuredClone(flow);
    });
  }

  listProviders(projectId: string): Promise<Provider[]> {
    return this.inProject(projectId, (data) => structuredClone(data.providers));
  }

  getProvider(projectId: string, id: string): Promise<Provider> {
    return this.inProject(projectId, (data) => structuredClone(find(data.providers, id)));
  }

  testProvider(projectId: string, id: string): Promise<Provider> {
    return this.inProject(projectId, (data) => {
      const provider = find(data.providers, id);

      const scripted = find(exampleProviders(), id);
      const diagnostics = Object.values(scripted.diagnostics);
      const passed = diagnostics.includes('pass') &&
        diagnostics.every((result) => result === 'pass' || result === 'not_applicable');
      provider.diagnostics = { ...scripted.diagnostics };
      provider.status = passed ? 'available' : scripted.status;
      provider.last_checked_at = new Date().toISOString();
      this.record(data, 'provider.tested');
      return structuredClone(provider);
    });
  }

  updateProvider(projectId: string, id: string, patch: ProviderPatch): Promise<Provider> {
    return this.inProject(projectId, (data) => {
      const provider = find(data.providers, id);
      if (patch.enabled !== undefined && patch.enabled !== provider.enabled) {
        provider.enabled = patch.enabled;
        this.record(data, 'provider.updated');
      }
      return structuredClone(provider);
    });
  }

  listModels(projectId: string): Promise<Model[]> {
    return this.inProject(projectId, (data) => {
      const now = Date.now();
      // Routing selects only `available` models, so a disabled connection or a retired model is never one.
      return structuredClone(data.models).map((m): Model => {
        const disabled = data.providers.some((p) => p.id === m.provider_id && !p.enabled);
        const retired = m.retires_at !== null && Date.parse(m.retires_at) <= now;
        return disabled || retired ? { ...m, availability: 'unavailable' } : m;
      });
    });
  }

  getPlatformSettings(projectId: string): Promise<PlatformSettings> {
    return this.inProject(projectId, (data) => structuredClone(data.settings));
  }

  updatePlatformSettings(projectId: string, patch: PlatformSettingsPatch): Promise<PlatformSettings> {
    return this.inProject(projectId, (data) => {
      if (!validSettings(patch)) throw apiError('VALIDATION_FAILED');

      const { settings } = data;
      if (patch.budget) settings.budget = structuredClone(patch.budget);
      if (patch.tool_policy) settings.tool_policy = structuredClone(patch.tool_policy);
      this.record(data, 'project.settings_updated');
      return structuredClone(settings);
    });
  }

  listTasks(projectId: string): Promise<Task[]> {
    return this.inProject(projectId, (data) => structuredClone(data.tasks));
  }

  getTask(projectId: string, id: string): Promise<Task> {
    return this.inProject(projectId, (data) => structuredClone(find(data.tasks, id)));
  }

  createTask(projectId: string, input: TaskInput): Promise<Task> {
    return this.inProject(projectId, (data) => {
      const now = new Date().toISOString();
      const created: Task = {
        ...structuredClone(input),
        project_id: projectId,
        id: `t-${crypto.randomUUID().slice(0, 6)}`,
        external_id: null,
        source: SAIO_SOURCE,
        status: 'open',
        dependencies: [],
        blocked_by: [],
        related_tasks: [],
        attachments: [],
        metadata: {},
        created_at: now,
        updated_at: now,
      };
      data.tasks.push(created);
      this.record(data, 'task.created');
      return structuredClone(created);
    });
  }

  updateTask(projectId: string, id: string, patch: TaskPatch): Promise<Task> {
    return this.inProject(projectId, (data) => {
      const task = find(data.tasks, id);
      // An external source owns everything except the status SAIO tracks.
      const { status, ...content } = patch;
      if (task.source !== SAIO_SOURCE && Object.keys(content).length > 0) throw apiError('CONFLICT');
      const statusChanged = !!status && status !== task.status;
      if (statusChanged) {
        if (status === 'done' && hasActiveRun(data, task)) throw apiError('CONFLICT');
        if (status === 'in_progress' && isBlocked(data, task)) throw apiError('CONFLICT');
        task.status = status;
      }
      Object.assign(task, structuredClone(content), { updated_at: new Date().toISOString() });
      if (statusChanged || Object.keys(content).length > 0) {
        this.record(data, 'task.updated');
      }
      return structuredClone(task);
    });
  }

  syncTask(projectId: string, id: string): Promise<Task> {
    return this.inProject(projectId, (data) => {
      const task = find(data.tasks, id);
      if (task.source === SAIO_SOURCE) throw apiError('CONFLICT');
      task.metadata = { ...task.metadata, synced_at: new Date().toISOString() };
      this.record(data, 'task.synced');
      return structuredClone(task);
    });
  }

  startWorkflowRun(projectId: string, taskId: string): Promise<WorkflowRun> {
    return this.inProject(projectId, (data) => {
      const task = find(data.tasks, taskId);
      if (task.status === 'done' || hasActiveRun(data, task) || isBlocked(data, task)) {
        throw apiError('CONFLICT');
      }

      const now = new Date().toISOString();
      const { budget } = data.settings;
      const created = {
        ...buildRun(`r-${crypto.randomUUID().slice(0, 6)}`, task.project_id, 'CREATED', {
          started_by: OPERATOR.id,
        }),
        task_id: task.id,
        started_at: now,
        updated_at: now,
        budget: { max_cost_usd: budget.max_cost_per_task, max_total_tokens: budget.max_total_tokens },
      };
      created.transitions[0].occurred_at = now;
      created.events[0].occurred_at = now;
      data.runs.push(created);
      task.status = 'in_progress';
      task.updated_at = now;
      this.record(data, 'workflow_run.created');
      return toSummary(created);
    });
  }

  listWorkflowRuns(projectId: string): Promise<WorkflowRun[]> {
    return this.inProject(projectId, (data) => data.runs.map(toSummary));
  }

  getWorkflowRun(projectId: string, id: string): Promise<WorkflowRunDetail> {
    return this.inProject(projectId, (data) => structuredClone(find(data.runs, id)));
  }

  controlWorkflowRun(projectId: string, id: string, command: WorkflowRunCommand): Promise<WorkflowRunDetail> {
    return this.inProject(projectId, (data) => {
      const run = find(data.runs, id);
      const last = run.transitions[run.transitions.length - 1];
      const terminal = TERMINAL_STATES.includes(run.state);
      if (command === 'resume' ? run.state !== 'PAUSED' : terminal || (command === 'pause' && run.state === 'PAUSED')) {
        throw apiError('CONFLICT');
      }

      // Resuming returns to the state the run left when it was paused.
      const next: WorkflowState =
        command === 'pause' ? 'PAUSED' : command === 'cancel' ? 'CANCELLED' : (last.previous_state ?? 'CREATED');
      const stillWaiting = WAITING_STATES.includes(next);
      const occurred_at = new Date().toISOString();
      for (const node of run.nodes) {
        if (command === 'pause' && node.status === 'running') node.status = 'waiting';
        if (command === 'resume' && node.status === 'waiting' && !stillWaiting) node.status = 'running';
        if (command === 'cancel' && (node.status === 'running' || node.status === 'waiting')) {
          node.status = 'skipped';
        }
      }
      if (command === 'cancel') {
        for (const agentRun of run.agent_runs) {
          if (agentRun.status === 'running') {
            agentRun.status = 'cancelled';
            agentRun.finished_at = occurred_at;
            if (agentRun.workspace.path) agentRun.workspace.sandbox_status = 'released';
          }
        }
      }

      const correlation_id = `sim-${crypto.randomUUID().slice(0, 8)}`;
      run.transitions.push({
        previous_state: run.state,
        new_state: next,
        occurred_at,
        actor: { kind: 'user', id: OPERATOR.id },
        reason: null,
        agent_run_id: null,
        artifact_id: null,
        correlation_id,
      });
      run.events.push({ id: `ev-${run.id}-${run.events.length}`, type: eventType(next), occurred_at, agent_run_id: null });
      this.record(data, 'workflow_run.' + next.toLowerCase());
      run.state = next;
      run.updated_at = occurred_at;
      return structuredClone(run);
    });
  }

  listApprovals(projectId: string, runId: string): Promise<Approval[]> {
    return this.inProject(projectId, (data) => {
      find(data.runs, runId);
      return structuredClone(data.approvals.filter((approval) => approval.workflow_run_id === runId));
    });
  }

  approve(projectId: string, runId: string, id: string): Promise<Approval> {
    return this.decide(projectId, runId, id, 'approved', null);
  }

  reject(projectId: string, runId: string, id: string, reason: string | null): Promise<Approval> {
    return this.decide(projectId, runId, id, 'rejected', reason);
  }

  listArtifacts(projectId: string, runId: string): Promise<Artifact[]> {
    return this.inProject(projectId, (data) => {
      find(data.runs, runId);
      return data.artifacts
        .filter((artifact) => artifact.workflow_run_id === runId)
        .map((detail) => {
          const summary: Partial<ArtifactDetail> = structuredClone(detail);
          delete summary.content;
          delete summary.markdown;
          return summary as Artifact;
        });
    });
  }

  getArtifact(projectId: string, runId: string, id: string): Promise<ArtifactDetail> {
    return this.inProject(projectId, (data) => structuredClone(find(
      data.artifacts.filter((artifact) => artifact.workflow_run_id === runId), id,
    )));
  }

  private decide(projectId: string, runId: string, id: string, status: 'approved' | 'rejected', reason: string | null): Promise<Approval> {
    return this.inProject(projectId, (data) => {
      const run = find(data.runs, runId);
      const approval = find(data.approvals.filter((entry) => entry.workflow_run_id === runId), id);
      if (approval.status !== 'pending' || TERMINAL_STATES.includes(run.state)) throw apiError('CONFLICT');
      approval.status = status;
      approval.decided_by_user_id = OPERATOR.id;
      approval.decided_at = new Date().toISOString();
      approval.decision_reason = reason;
      const type = 'approval.' + status;
      run.events.push({ id: crypto.randomUUID(), type, occurred_at: approval.decided_at, agent_run_id: null });
      this.record(data, type);
      return structuredClone(approval);
    });
  }

  private record(data: ProjectData, action: string): void {
    data.history.push({ action, actor_id: OPERATOR.id, occurred_at: new Date().toISOString() });
  }

  private projectData(id: string): ProjectData {
    const data = this.projects.find(({ project }) => project.id === id);
    if (!data) throw apiError('NOT_FOUND');
    return data;
  }

  private inProject<T>(id: string, produce: (data: ProjectData) => T): Promise<T> {
    return this.respond(() => produce(this.projectData(id)));
  }

  /** Applies the scenario's loading and error behaviour around a simulated call. */
  private respond<T>(produce: () => T): Promise<T> {
    if (this.scenario === 'loading') return new Promise<T>(() => undefined);
    return new Promise<T>((resolve, reject) => {
      setTimeout(() => {
        try {
          if (this.scenario === 'error') throw apiError('INTERNAL_ERROR', true);
          resolve(produce());
        } catch (error) {
          reject(error);
        }
      }, this.latencyMs);
    });
  }
}
