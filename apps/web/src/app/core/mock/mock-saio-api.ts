import { Injectable } from '@angular/core';
import {
  AccountPatch,
  AgentProfile,
  AgentProfileInput,
  AgentProfilePatch,
  Approval,
  Artifact,
  ArtifactDetail,
  ApiError,
  AuditEvent,
  AuditQuery,
  ApiErrorCode,
  BUDGET_ACTIONS,
  ESCALATIONS,
  HealthCheck,
  Invitation,
  InvitationInput,
  Model,
  Notification,
  NOTIFICATION_CHANNELS,
  NOTIFICATION_KINDS,
  NotificationPage,
  NotificationPreference,
  NotificationQuery,
  NotificationReadChange,
  ORGANIZATION,
  OrganizationMember,
  Page,
  PageQuery,
  PlatformSettings,
  PlatformSettingsPatch,
  Plugin,
  POLICY_NETWORK_MODES,
  Project,
  ProjectInput,
  ProjectMemberDetail,
  Provider,
  ProviderPatch,
  Repository,
  Role,
  SAIO_SOURCE,
  SecretReference,
  SecretReferenceInput,
  Session,
  Task,
  TaskInput,
  TaskPatch,
  TERMINAL_STATES,
  User,
  WorkflowDefinition,
  WorkflowDefinitionInput,
  WorkflowRun,
  WorkflowRunCommand,
  WorkflowRunDetail,
  WorkflowState,
} from '../models';
import { hasErrors, validateFlow } from '../flow/flow-validation';
import { hasPermission, isSelfApproval } from '../permissions';
import { SaioApi, ScenarioId, SimulationInfo } from '../saio-api';
import { approvalDecided, grantChanged } from './audit';
import { SCRIPTED_HEALTH } from './platform';
import { buildScenario, eventType, OrganizationMemberRecord, run as buildRun, ScenarioData } from './scenarios';

const STORAGE_KEY = 'saio.mock.scenario';

const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const INVITATION_DAYS = 7;
const SECRET_REFERENCE = /^secret:\/\/[\w./-]+$/;
/** A host such as `api.example.com` or `*.example.com`, without scheme or path. */
const HOST = /^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+(:\d{1,5})?$/i;
const MAX_POLICY_ENTRY = 120;

/** States in which the run is idle on purpose, so its nodes stay `waiting` rather than `running`. */
const WAITING_STATES: readonly WorkflowState[] = ['AWAITING_APPROVAL', 'BLOCKED', 'AWAITING_USER_DECISION'];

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

const positive = (value: unknown): value is number => typeof value === 'number' && Number.isFinite(value) && value > 0;
const whole = (value: unknown): value is number => positive(value) && Number.isInteger(value);
const validList = (list: unknown, entry: (value: string) => boolean): boolean =>
  Array.isArray(list) &&
  new Set(list).size === list.length &&
  list.every((v) => typeof v === 'string' && v.trim() === v && v.length > 0 && v.length <= MAX_POLICY_ENTRY && entry(v));

/** The checks the backend must make before it accepts new organization defaults. */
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

const DEFAULT_PAGE_SIZE = 50;
const MAX_PAGE_SIZE = 200;

/**
 * Keyset paging over a newest-first (time, id) order. `items` are already scoped and filtered. The cursor is opaque to
 * callers: it carries the position and the filters it was issued with, so reusing it with other filters, or a malformed
 * one, answers VALIDATION_FAILED.
 */
function paginate<T extends { id: string }>(
  items: T[],
  time: (item: T) => string,
  { limit = DEFAULT_PAGE_SIZE, cursor, ...filters }: PageQuery & object,
): Page<T> {
  if (!Number.isInteger(limit) || limit < 1 || limit > MAX_PAGE_SIZE) throw apiError('VALIDATION_FAILED');

  const key = JSON.stringify(Object.entries(filters).filter(([, v]) => v !== undefined).sort(([a], [b]) => a.localeCompare(b)));
  let after: { t: string; i: string } | null = null;
  if (cursor !== undefined) {
    try {
      const parsed = JSON.parse(atob(cursor)) as { f: string; t: string; i: string };
      if (parsed.f !== key || typeof parsed.t !== 'string' || typeof parsed.i !== 'string') throw new Error('cursor');
      after = parsed;
    } catch {
      throw apiError('VALIDATION_FAILED');
    }
  }

  const newestFirst = (a: T, b: T) => time(b).localeCompare(time(a)) || b.id.localeCompare(a.id);
  const older = (item: T) => !after || time(item) < after.t || (time(item) === after.t && item.id < after.i);
  const rest = [...items].sort(newestFirst).filter(older);
  const page = rest.slice(0, limit);
  const last = page[page.length - 1];
  return {
    items: structuredClone(page),
    next_cursor: rest.length > limit ? btoa(JSON.stringify({ f: key, t: time(last), i: last.id })) : null,
  };
}

/** `project_id` filter: `ORGANIZATION` selects organization-level items. */
const inProject = (itemProject: string | null, filter: string | undefined): boolean =>
  filter === undefined || (filter === ORGANIZATION ? itemProject === null : itemProject === filter);

function toSummary(r: WorkflowRunDetail): WorkflowRun {
  return {
    id: r.id,
    organization_id: r.organization_id,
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

  listAgentProfiles(): Promise<AgentProfile[]> {
    return this.respond(() => structuredClone(this.data.agents));
  }

  getAgentProfile(id: string): Promise<AgentProfile> {
    return this.respond(() => structuredClone(this.findAgent(id)));
  }

  createAgentProfile(input: AgentProfileInput): Promise<AgentProfile> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'agent.manage')) throw apiError('PERMISSION_DENIED');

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
        versions: [{ version: 1, created_at: now, actor: this.data.session.user.display_name, change: 'created' }],
        project_overrides: [],
      };
      this.data.agents.push(created);
      this.recordAgentProfile('created', created);
      return structuredClone(created);
    });
  }

  updateAgentProfile(id: string, patch: AgentProfilePatch): Promise<AgentProfile> {
    return this.respond(() => {
      const agent = this.findAgent(id);
      if (!hasPermission(this.data.session, 'agent.manage')) throw apiError('PERMISSION_DENIED');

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
          actor: this.data.session.user.display_name,
          change: edited ? 'edited' : agent.enabled ? 'enabled' : 'disabled',
        });
        this.recordAgentProfile(agent.versions[agent.versions.length - 1].change, agent);
      }
      return structuredClone(agent);
    });
  }

  listWorkflowDefinitions(): Promise<WorkflowDefinition[]> {
    return this.respond(() => structuredClone(this.data.flows));
  }

  getWorkflowDefinition(id: string): Promise<WorkflowDefinition> {
    return this.respond(() => structuredClone(this.findWorkflowDefinition(id)));
  }

  createWorkflowDefinition(input: WorkflowDefinitionInput): Promise<WorkflowDefinition> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'agent.manage')) throw apiError('PERMISSION_DENIED');
      if (hasErrors(validateFlow(input, this.data.agents))) throw apiError('VALIDATION_FAILED');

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
        versions: [{ version: 1, created_at: now, actor: this.data.session.user.display_name }],
      };
      this.data.flows.push(created);
      this.recordWorkflowDefinition('created', created);
      return structuredClone(created);
    });
  }

  saveWorkflowDefinition(id: string, input: WorkflowDefinitionInput): Promise<WorkflowDefinition> {
    return this.respond(() => {
      const flow = this.findWorkflowDefinition(id);
      if (!hasPermission(this.data.session, 'agent.manage')) throw apiError('PERMISSION_DENIED');
      if (flow.template) throw apiError('CONFLICT');
      if (hasErrors(validateFlow(input, this.data.agents))) throw apiError('VALIDATION_FAILED');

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
        actor: this.data.session.user.display_name,
      });
      this.recordWorkflowDefinition('updated', flow);
      return structuredClone(flow);
    });
  }

  listProviders(): Promise<Provider[]> {
    return this.respond(() => structuredClone(this.data.providers));
  }

  getProvider(id: string): Promise<Provider> {
    return this.respond(() => structuredClone(this.findProvider(id)));
  }

  testProvider(id: string): Promise<Provider> {
    return this.respond(() => {
      const provider = this.findProvider(id);
      if (!hasPermission(this.data.session, 'provider.manage')) throw apiError('PERMISSION_DENIED');

      // Scripted: no provider is called. A failing check keeps its status, otherwise the connection is available.
      const failing = Object.values(provider.diagnostics).includes('fail');
      if (!failing) provider.status = 'available';
      provider.last_checked_at = new Date().toISOString();
      this.recordOrganization('provider.tested', this.providerTarget(provider), [{ key: 'status', value: provider.status }], 'provider.manage');
      return structuredClone(provider);
    });
  }

  updateProvider(id: string, patch: ProviderPatch): Promise<Provider> {
    return this.respond(() => {
      const provider = this.findProvider(id);
      if (!hasPermission(this.data.session, 'provider.manage')) throw apiError('PERMISSION_DENIED');

      const changed: { key: string; value: string }[] = [];
      if (patch.secret_ref !== undefined) {
        // A native client signs in on its own, so it has no secret to reference.
        if (provider.kind !== 'api') throw apiError('CONFLICT');
        // Only a reference is accepted, so a pasted key is refused instead of stored.
        if (!SECRET_REFERENCE.test(patch.secret_ref)) throw apiError('VALIDATION_FAILED');
        // The reference is not echoed: the log says that it changed, never what it points at.
        if (provider.secret_ref !== patch.secret_ref) changed.push({ key: 'secret_ref_changed', value: 'true' });
        provider.secret_ref = patch.secret_ref;
      }
      if (patch.enabled !== undefined) {
        if (provider.enabled !== patch.enabled) changed.push({ key: 'enabled', value: String(patch.enabled) });
        provider.enabled = patch.enabled;
      }
      if (changed.length > 0) this.recordOrganization('provider.updated', this.providerTarget(provider), changed, 'provider.manage');
      return structuredClone(provider);
    });
  }

  listModels(): Promise<Model[]> {
    return this.respond(() => {
      const now = Date.now();
      // Routing selects only `available` models, so a disabled connection or a retired model is never one.
      return structuredClone(this.data.models).map((m): Model => {
        const disabled = this.data.providers.some((p) => p.id === m.provider_id && !p.enabled);
        const retired = m.retires_at !== null && Date.parse(m.retires_at) <= now;
        return disabled || retired ? { ...m, availability: 'unavailable' } : m;
      });
    });
  }

  listProjects(): Promise<Project[]> {
    return this.respond(() => structuredClone(this.visible(this.data.projects, (p) => p.id)));
  }

  getProject(id: string): Promise<Project> {
    return this.respond(() => structuredClone(this.findProject(id)));
  }

  createProject(input: ProjectInput): Promise<Project> {
    return this.respond(() => {
      const { session } = this.data;
      if (!hasPermission(session, 'project.manage')) throw apiError('PERMISSION_DENIED');

      const created: Project = {
        id: `p-${crypto.randomUUID().slice(0, 6)}`,
        organization_id: session.organization.id,
        name: input.name.trim(),
        description: input.description.trim(),
        repository_ids: [],
        created_at: new Date().toISOString(),
      };
      this.data.projects.push(created);
      this.data.members.push({
        project_id: created.id,
        user_id: session.user.id,
        // Owners and Admins (the only ones who create projects) reach it through the organization.
        role: null,
        organization_role: session.user.role,
        approval_grant_enabled: false,
        display_name: session.user.display_name,
      });
      this.recordProject('project.created', created.id, null, { kind: 'project', id: created.id, label: created.name }, [], 'project.manage');
      return structuredClone(created);
    });
  }

  listProjectMembers(projectId: string): Promise<ProjectMemberDetail[]> {
    return this.respond(() => {
      this.findProject(projectId);
      return structuredClone(this.data.members.filter((m) => m.project_id === projectId));
    });
  }

  setApprovalGrant(projectId: string, userId: string, enabled: boolean): Promise<ProjectMemberDetail> {
    return this.respond(() => {
      const { session, members } = this.data;
      this.findProject(projectId);
      if (!hasPermission(session, 'project.manage')) throw apiError('PERMISSION_DENIED');

      const target = members.find((m) => m.project_id === projectId && m.user_id === userId);
      if (!target) throw apiError('NOT_FOUND');
      // An Admin never manages an Owner.
      if (target.organization_role === 'owner' && session.user.role !== 'owner') throw apiError('PERMISSION_DENIED');
      // The switch exists only for Developers; every other role has its fixed permissions.
      if (target.role !== 'developer') throw apiError('CONFLICT');

      if (target.approval_grant_enabled !== enabled) {
        target.approval_grant_enabled = enabled;
        const { user } = session;
        this.record(
          grantChanged(session.organization.id, target, { id: user.id, label: user.display_name }, new Date().toISOString()),
        );
      }
      return structuredClone(target);
    });
  }

  listOrganizationMembers(): Promise<OrganizationMember[]> {
    return this.respond(() => this.data.organizationMembers.map((m) => this.memberView(m)));
  }

  updateOrganizationMember(userId: string, role: Role): Promise<OrganizationMember> {
    return this.respond(() => {
      const target = this.manageableMember(userId);
      // Only an Owner grants Owner.
      if (role === 'owner' && this.data.session.user.role !== 'owner') throw apiError('PERMISSION_DENIED');

      if (target.role !== role) {
        const previous = target.role;
        target.role = role;
        // ponytail: project roles stay as they are; step 2 decides whether an organization role change cascades.
        this.recordOrganization('organization_member.role_changed', this.userTarget(target), [
          { key: 'previous_role', value: previous },
          { key: 'role', value: role },
        ]);
      }
      return this.memberView(target);
    });
  }

  removeOrganizationMember(userId: string): Promise<void> {
    return this.respond(() => {
      const target = this.manageableMember(userId);
      this.data.organizationMembers = this.data.organizationMembers.filter((m) => m !== target);
      this.data.members = this.data.members.filter((m) => m.user_id !== userId);
      this.recordOrganization('organization_member.removed', this.userTarget(target), [{ key: 'role', value: target.role }]);
    });
  }

  listInvitations(): Promise<Invitation[]> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'organization.manage')) throw apiError('PERMISSION_DENIED');
      return structuredClone(this.data.invitations);
    });
  }

  createInvitation(input: InvitationInput): Promise<Invitation> {
    return this.respond(() => {
      const { session, organizationMembers, invitations } = this.data;
      if (!hasPermission(session, 'organization.manage')) throw apiError('PERMISSION_DENIED');

      const email = input.email.trim().toLowerCase();
      if (!EMAIL.test(email)) throw apiError('VALIDATION_FAILED');
      if (input.role === 'owner' && session.user.role !== 'owner') throw apiError('PERMISSION_DENIED');
      if (organizationMembers.some((m) => m.email.toLowerCase() === email) || invitations.some((i) => i.email === email)) {
        throw apiError('CONFLICT');
      }

      const now = Date.now();
      const created: Invitation = {
        id: `inv-${crypto.randomUUID().slice(0, 6)}`,
        email,
        role: input.role,
        invited_by: session.user.display_name,
        created_at: new Date(now).toISOString(),
        expires_at: new Date(now + INVITATION_DAYS * 86_400_000).toISOString(),
      };
      invitations.unshift(created);
      this.recordOrganization('invitation.created', { kind: 'invitation', id: created.id, label: email }, [
        { key: 'role', value: created.role },
      ]);
      return structuredClone(created);
    });
  }

  revokeInvitation(id: string): Promise<void> {
    return this.respond(() => {
      const { session, invitations } = this.data;
      if (!hasPermission(session, 'organization.manage')) throw apiError('PERMISSION_DENIED');
      const target = invitations.find((i) => i.id === id);
      if (!target) throw apiError('NOT_FOUND');
      // An Admin never acts on an Owner, and that includes an invitation that would make one.
      if (target.role === 'owner' && session.user.role !== 'owner') throw apiError('PERMISSION_DENIED');

      this.data.invitations = invitations.filter((i) => i !== target);
      this.recordOrganization('invitation.revoked', { kind: 'invitation', id, label: target.email }, [
        { key: 'role', value: target.role },
      ]);
    });
  }

  updateAccount(patch: AccountPatch): Promise<User> {
    return this.respond(() => {
      const { session } = this.data;
      const display_name = patch.display_name.trim();
      if (!display_name) throw apiError('VALIDATION_FAILED');

      // The fixture user objects are shared, so replace rather than mutate.
      session.user = { ...session.user, display_name };
      const self = this.data.organizationMembers.find((m) => m.user_id === session.user.id);
      if (self) self.display_name = display_name;
      for (const m of this.data.members) if (m.user_id === session.user.id) m.display_name = display_name;
      this.recordOrganization('account.updated', { kind: 'user', id: session.user.id, label: display_name }, [], null);
      return structuredClone(session.user);
    });
  }

  listNotifications(query: NotificationQuery = {}): Promise<NotificationPage> {
    return this.respond(() => {
      const own = this.ownNotifications();
      const matching = own.filter(
        (n) =>
          (query.unread === undefined || !n.read_at === query.unread) &&
          (query.kind === undefined || n.kind === query.kind) &&
          inProject(n.project_id, query.project_id),
      );
      // The badge count ignores the filters.
      return { ...paginate(matching, (n) => n.created_at, query), unread_count: own.filter((n) => !n.read_at).length };
    });
  }

  markNotifications(change: NotificationReadChange): Promise<Notification[]> {
    return this.respond(() => {
      const own = this.ownNotifications();
      const at = new Date().toISOString();

      if ('all' in change) {
        const upTo = Date.parse(change.up_to);
        if (change.all !== true || Number.isNaN(upTo)) throw apiError('VALIDATION_FAILED');
        // Only what arrived by `up_to`: a notification that came after the person looked stays unread.
        const targets = own.filter((n) => !n.read_at && Date.parse(n.created_at) <= upTo);
        for (const n of targets) n.read_at = at;
        return structuredClone(targets);
      }

      const { ids, read } = change;
      if (!Array.isArray(ids) || ids.length < 1 || ids.length > MAX_PAGE_SIZE) throw apiError('VALIDATION_FAILED');
      const targets = ids.map((id) => own.find((n) => n.id === id));
      if (targets.some((n) => !n)) throw apiError('NOT_FOUND');

      for (const n of targets as Notification[]) n.read_at = read ? (n.read_at ?? at) : null;
      return structuredClone(targets as Notification[]);
    });
  }

  getNotificationPreferences(): Promise<NotificationPreference[]> {
    return this.respond(() => structuredClone(this.data.notificationPreferences));
  }

  updateNotificationPreferences(preferences: NotificationPreference[]): Promise<NotificationPreference[]> {
    return this.respond(() => {
      const kinds = preferences.map((p) => p.kind);
      const complete = NOTIFICATION_KINDS.every((k) => kinds.includes(k)) && new Set(kinds).size === NOTIFICATION_KINDS.length;
      // Only in-app has an adapter: turning any other channel on is refused, as the backend must.
      const unavailable = preferences.some((p) => NOTIFICATION_CHANNELS.some((c) => c !== 'in_app' && p.channels[c]));
      if (!complete || unavailable) throw apiError('VALIDATION_FAILED');

      const { session } = this.data;
      this.data.notificationPreferences = structuredClone(preferences);
      this.recordOrganization(
        'account.notification_preferences_updated',
        { kind: 'user', id: session.user.id, label: session.user.display_name },
        [],
        null,
      );
      return structuredClone(this.data.notificationPreferences);
    });
  }

  getPlatformSettings(): Promise<PlatformSettings> {
    return this.respond(() => structuredClone(this.data.platform.settings));
  }

  updatePlatformSettings(patch: PlatformSettingsPatch): Promise<PlatformSettings> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'platform.manage')) throw apiError('PERMISSION_DENIED');
      if (!validSettings(patch)) throw apiError('VALIDATION_FAILED');

      const { settings } = this.data.platform;
      if (patch.budget) settings.budget = structuredClone(patch.budget);
      if (patch.tool_policy) settings.tool_policy = structuredClone(patch.tool_policy);
      const { organization } = this.data.session;
      this.recordOrganization(
        'platform.settings_updated',
        { kind: 'organization', id: organization.id, label: organization.name },
        Object.keys(patch).map((section) => ({ key: 'section', value: section })),
        'platform.manage',
      );
      return structuredClone(settings);
    });
  }

  listSecretReferences(): Promise<SecretReference[]> {
    return this.respond(() => this.data.platform.secrets.map((s) => this.secretView(s)));
  }

  createSecretReference(input: SecretReferenceInput): Promise<SecretReference> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'secret.manage')) throw apiError('PERMISSION_DENIED');
      // Only a reference is accepted, so a pasted key is refused instead of stored.
      if (!SECRET_REFERENCE.test(input.reference) || !['organization', 'project'].includes(input.scope)) {
        throw apiError('VALIDATION_FAILED');
      }
      const { secrets } = this.data.platform;
      if (secrets.some((s) => s.reference === input.reference)) throw apiError('CONFLICT');

      const created: SecretReference = {
        id: `s-${crypto.randomUUID().slice(0, 8)}`,
        reference: input.reference,
        scope: input.scope,
        used_by: [],
        // Nothing resolves it until a value is stored in the secret store, which this UI never does.
        resolve_status: 'unresolved',
        updated_at: new Date().toISOString(),
      };
      secrets.push(created);
      this.recordOrganization('secret_reference.created', this.secretTarget(created), [{ key: 'scope', value: created.scope }], 'secret.manage');
      return structuredClone(created);
    });
  }

  deleteSecretReference(id: string): Promise<void> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'secret.manage')) throw apiError('PERMISSION_DENIED');
      const { secrets } = this.data.platform;
      const target = secrets.find((s) => s.id === id);
      if (!target) throw apiError('NOT_FOUND');
      if (this.secretView(target).used_by.length > 0) throw apiError('CONFLICT');

      secrets.splice(secrets.indexOf(target), 1);
      this.recordOrganization('secret_reference.deleted', this.secretTarget(target), [], 'secret.manage');
    });
  }

  listPlugins(): Promise<Plugin[]> {
    return this.respond(() => structuredClone(this.data.platform.plugins));
  }

  setPluginEnabled(id: string, enabled: boolean): Promise<Plugin> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'platform.manage')) throw apiError('PERMISSION_DENIED');
      const plugin = this.data.platform.plugins.find((p) => p.id === id);
      if (!plugin) throw apiError('NOT_FOUND');
      // A plugin whose adapter does not exist yet cannot run, so it cannot be switched on.
      if (enabled && !plugin.has_adapter) throw apiError('CONFLICT');

      plugin.enabled = enabled;
      this.recordOrganization(
        enabled ? 'plugin.enabled' : 'plugin.disabled',
        { kind: 'plugin', id: plugin.id, label: plugin.name },
        [{ key: 'extension_point', value: plugin.extension_point }],
        'platform.manage',
      );
      return structuredClone(plugin);
    });
  }

  listHealthChecks(): Promise<HealthCheck[]> {
    return this.respond(() => structuredClone(this.data.platform.health));
  }

  runHealthChecks(): Promise<HealthCheck[]> {
    return this.respond(() => {
      if (!hasPermission(this.data.session, 'platform.manage')) throw apiError('PERMISSION_DENIED');

      // Scripted: no service is probed. Components without a script keep their last result.
      const at = new Date().toISOString();
      this.data.platform.health = this.data.platform.health.map((h) =>
        SCRIPTED_HEALTH[h.id] ? { ...h, ...SCRIPTED_HEALTH[h.id], checked_at: at } : h,
      );
      const { organization } = this.data.session;
      this.recordOrganization(
        'platform.health_checked',
        { kind: 'organization', id: organization.id, label: organization.name },
        [],
        'platform.manage',
      );
      return structuredClone(this.data.platform.health);
    });
  }

  listRepositories(projectId: string): Promise<Repository[]> {
    return this.respond(() => {
      this.findProject(projectId);
      return structuredClone(this.data.repositories.filter((r) => r.project_id === projectId));
    });
  }

  listApprovals(): Promise<Approval[]> {
    return this.respond(() =>
      structuredClone(this.visible(this.data.approvals, (a) => a.project_id)),
    );
  }

  listTasks(): Promise<Task[]> {
    return this.respond(() => structuredClone(this.visible(this.data.tasks, (t) => t.project_id)));
  }

  getTask(id: string): Promise<Task> {
    return this.respond(() => structuredClone(this.findTask(id)));
  }

  createTask(input: TaskInput): Promise<Task> {
    return this.respond(() => {
      const { session, projects } = this.data;
      if (!projects.some((p) => p.id === input.project_id) || !hasPermission(session, 'project.read', input.project_id)) {
        throw apiError('NOT_FOUND');
      }
      if (!hasPermission(session, 'task.manage', input.project_id)) throw apiError('PERMISSION_DENIED');

      const now = new Date().toISOString();
      const created: Task = {
        ...input,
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
      this.data.tasks.push(created);
      this.recordProject('task.created', created.project_id, created.id, this.taskTarget(created), [], 'task.manage');
      return structuredClone(created);
    });
  }

  updateTask(id: string, patch: TaskPatch): Promise<Task> {
    return this.respond(() => {
      const task = this.findTask(id);
      if (!hasPermission(this.data.session, 'task.manage', task.project_id)) throw apiError('PERMISSION_DENIED');
      // An external source owns everything except the status SAIO tracks.
      const { status, ...content } = patch;
      if (task.source !== SAIO_SOURCE && Object.keys(content).length > 0) throw apiError('CONFLICT');
      const statusChanged = !!status && status !== task.status;
      if (statusChanged) {
        if (status === 'done' && this.hasActiveRun(task.id)) throw apiError('CONFLICT');
        if (status === 'in_progress' && this.isBlocked(task)) throw apiError('CONFLICT');
        task.status = status;
      }
      Object.assign(task, content, { updated_at: new Date().toISOString() });
      if (statusChanged || Object.keys(content).length > 0) {
        this.recordProject(
          'task.updated',
          task.project_id,
          task.id,
          this.taskTarget(task),
          [{ key: 'changed_fields', value: Object.keys(patch).join(', ') }],
          'task.manage',
        );
      }
      return structuredClone(task);
    });
  }

  syncTask(id: string): Promise<Task> {
    return this.respond(() => {
      const task = this.findTask(id);
      if (!hasPermission(this.data.session, 'task.manage', task.project_id)) throw apiError('PERMISSION_DENIED');
      if (task.source === SAIO_SOURCE) throw apiError('CONFLICT');
      task.metadata = { ...task.metadata, synced_at: new Date().toISOString() };
      this.recordProject('task.synced', task.project_id, task.id, this.taskTarget(task), [{ key: 'source', value: task.source }], 'task.manage');
      return structuredClone(task);
    });
  }

  startWorkflowRun(taskId: string): Promise<WorkflowRun> {
    return this.respond(() => {
      const task = this.findTask(taskId);
      if (!hasPermission(this.data.session, 'workflow.execute', task.project_id)) {
        throw apiError('PERMISSION_DENIED');
      }
      if (task.status === 'done' || this.hasActiveRun(task.id) || this.isBlocked(task)) {
        throw apiError('CONFLICT');
      }

      const now = new Date().toISOString();
      const created = {
        ...buildRun(this.data.session.organization, `r-${crypto.randomUUID().slice(0, 6)}`, task.project_id, 'CREATED', {
          started_by: this.data.session.user.id,
        }),
        task_id: task.id,
        started_at: now,
        updated_at: now,
      };
      created.transitions[0].occurred_at = now;
      created.events[0].occurred_at = now;
      this.data.runs.push(created);
      task.status = 'in_progress';
      task.updated_at = now;
      this.recordProject(
        'workflow_run.created',
        created.project_id,
        task.id,
        { kind: 'workflow_run', id: created.id, label: created.id },
        [],
        'workflow.execute',
      );
      return toSummary(created);
    });
  }

  listWorkflowRuns(): Promise<WorkflowRun[]> {
    return this.respond(() => this.visible(this.data.runs, (r) => r.project_id).map(toSummary));
  }

  getWorkflowRun(id: string): Promise<WorkflowRunDetail> {
    return this.respond(() => structuredClone(this.findRun(id)));
  }

  controlWorkflowRun(id: string, command: WorkflowRunCommand): Promise<WorkflowRunDetail> {
    return this.respond(() => {
      const run = this.findRun(id);
      const permission = command === 'cancel' ? 'workflow.cancel' : 'workflow.execute';
      if (!hasPermission(this.data.session, permission, run.project_id)) {
        throw apiError('PERMISSION_DENIED');
      }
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
        actor: { kind: 'user', id: this.data.session.user.id },
        reason: null,
        agent_run_id: null,
        artifact_id: null,
        correlation_id,
      });
      run.events.push({ id: `ev-${run.id}-${run.events.length}`, type: eventType(next), occurred_at, agent_run_id: null });
      const { user } = this.data.session;
      this.record({
        organization_id: run.organization_id,
        project_id: run.project_id,
        actor: { kind: 'user', id: user.id, label: user.display_name },
        action: `workflow_run.${next.toLowerCase()}`,
        result: 'success',
        occurred_at,
        target: { kind: 'workflow_run', id: run.id, label: run.id },
        permission,
        reason: null,
        task_id: run.task_id,
        workflow_run_id: run.id,
        agent_run_id: null,
        model: null,
        correlation_id,
        details: [{ key: 'previous_state', value: run.state, redacted: false }],
      });
      run.state = next;
      run.updated_at = occurred_at;
      return structuredClone(run);
    });
  }

  listArtifacts(): Promise<Artifact[]> {
    return this.respond(() =>
      this.visible(this.data.artifacts, (a) => a.project_id)
        .map((a) => {
          const meta: Partial<ArtifactDetail> = structuredClone(a);
          delete meta.content;
          delete meta.markdown;
          return meta as Artifact;
        })
        .sort((a, b) => b.created_at.localeCompare(a.created_at)),
    );
  }

  listAuditEvents(query: AuditQuery = {}): Promise<Page<AuditEvent>> {
    return this.respond(() => {
      const { session, projects } = this.data;
      // Without a project id, `audit.read` holds only for Owners and Admins: they alone read organization-level events.
      const orgWide = hasPermission(session, 'audit.read');
      if (!orgWide && !projects.some((p) => hasPermission(session, 'audit.read', p.id))) {
        throw apiError('PERMISSION_DENIED');
      }
      const q = query.q?.trim().toLowerCase();
      const at = (iso: string | undefined) => (iso === undefined ? NaN : Date.parse(iso));
      // Scoping first, then the filters, so a filter never widens access.
      const matching = this.data.audit
        .filter((e) => (e.project_id === null ? orgWide : hasPermission(session, 'audit.read', e.project_id)))
        .filter(
          (e) =>
            inProject(e.project_id, query.project_id) &&
            (query.actor_kind === undefined || e.actor.kind === query.actor_kind) &&
            (query.actor_id === undefined || e.actor.id === query.actor_id) &&
            (query.action === undefined || e.action === query.action) &&
            (query.result === undefined || e.result === query.result) &&
            (query.target_kind === undefined || e.target?.kind === query.target_kind) &&
            (query.target_id === undefined || e.target?.id === query.target_id) &&
            (query.task_id === undefined || e.task_id === query.task_id) &&
            (query.workflow_run_id === undefined || e.workflow_run_id === query.workflow_run_id) &&
            (query.correlation_id === undefined || e.correlation_id === query.correlation_id) &&
            (query.occurred_after === undefined || Date.parse(e.occurred_at) >= at(query.occurred_after)) &&
            (query.occurred_before === undefined || Date.parse(e.occurred_at) <= at(query.occurred_before)) &&
            (!q || [e.action, e.actor.label, e.target?.label ?? '', e.id].some((v) => v.toLowerCase().includes(q))),
        );
      return paginate(matching, (e) => e.occurred_at, query);
    });
  }

  getArtifact(id: string): Promise<ArtifactDetail> {
    return this.respond(() => {
      const artifact = this.data.artifacts.find((a) => a.id === id);
      // An artifact in a project the actor cannot read looks the same as a missing one.
      if (!artifact || !hasPermission(this.data.session, 'project.read', artifact.project_id)) {
        throw apiError('NOT_FOUND');
      }
      return structuredClone(artifact);
    });
  }

  private findAgent(id: string): AgentProfile {
    const agent = this.data.agents.find((a) => a.id === id);
    if (!agent) throw apiError('NOT_FOUND');
    return agent;
  }

  private findProvider(id: string): Provider {
    const provider = this.data.providers.find((p) => p.id === id);
    if (!provider) throw apiError('NOT_FOUND');
    return provider;
  }

  private findWorkflowDefinition(id: string): WorkflowDefinition {
    const flow = this.data.flows.find((definition) => definition.id === id);
    if (!flow) throw apiError('NOT_FOUND');
    return flow;
  }

  /** A project the actor cannot read looks the same as a missing one. */
  private findProject(id: string): Project {
    const project = this.data.projects.find((p) => p.id === id);
    if (!project || !hasPermission(this.data.session, 'project.read', id)) throw apiError('NOT_FOUND');
    return project;
  }

  /** A task in a project the actor cannot read looks the same as a missing one. */
  private findTask(id: string): Task {
    const task = this.data.tasks.find((t) => t.id === id);
    if (!task || !hasPermission(this.data.session, 'project.read', task.project_id)) {
      throw apiError('NOT_FOUND');
    }
    return task;
  }

  private hasActiveRun(taskId: string): boolean {
    return this.data.runs.some((r) => r.task_id === taskId && !TERMINAL_STATES.includes(r.state));
  }

  /** Blocked while any task it waits on is not done. */
  private isBlocked(task: Task): boolean {
    return task.blocked_by.some((id) => this.data.tasks.find((t) => t.id === id)?.status !== 'done');
  }

  /** A run in a project the actor cannot read looks the same as a missing one. */
  private findRun(id: string): WorkflowRunDetail {
    const run = this.data.runs.find((r) => r.id === id);
    if (!run || !hasPermission(this.data.session, 'project.read', run.project_id)) {
      throw apiError('NOT_FOUND');
    }
    return run;
  }

  approve(id: string, persistence: 'one_time' | 'persistent' = 'one_time'): Promise<Approval> {
    return this.decide(id, 'approved', null, persistence);
  }

  reject(id: string, reason: string | null): Promise<Approval> {
    return this.decide(id, 'rejected', reason?.trim() || null, null);
  }

  private decide(id: string, status: 'approved' | 'rejected', reason: string | null, granted: Approval['granted_persistence']) {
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
      const run = this.data.runs.find((r) => r.id === approval.workflow_run_id);
      // No Developer self-approval: they may reject a gate in a run they started, never approve it.
      if (status === 'approved' && run && isSelfApproval(session, run)) throw apiError('PERMISSION_DENIED');
      // A policy scope needs a request that asked for one, and an Owner or Admin: `project.manage` is not a member permission.
      if (
        granted === 'persistent' &&
        (approval.persistence !== 'persistent' || !hasPermission(session, 'project.manage', approval.project_id))
      ) {
        throw apiError('PERMISSION_DENIED');
      }
      if (approval.status !== 'pending') throw apiError('CONFLICT');

      approval.status = status;
      approval.granted_persistence = granted;
      approval.decided_by_user_id = session.user.id;
      approval.decided_at = new Date().toISOString();
      approval.decision_reason = reason;
      // A snapshot: a later role change never rewrites it.
      approval.decision_authority = {
        organization_role: session.user.role,
        project_role: session.memberships.find((m) => m.project_id === approval.project_id)?.role ?? null,
        permissions: granted === 'persistent' ? ['approval.grant', 'project.manage'] : ['approval.grant'],
      };
      this.record({ ...approvalDecided(approval, session.user.display_name), task_id: run?.task_id ?? null });
      return structuredClone(approval);
    });
  }

  /** What the actor may do to a member: needs `organization.manage`, never an Owner for an Admin, never themselves. */
  private manageableMember(userId: string): OrganizationMemberRecord {
    const { session, organizationMembers } = this.data;
    if (!hasPermission(session, 'organization.manage')) throw apiError('PERMISSION_DENIED');
    const target = organizationMembers.find((m) => m.user_id === userId);
    if (!target) throw apiError('NOT_FOUND');
    if (target.role === 'owner' && session.user.role !== 'owner') throw apiError('PERMISSION_DENIED');
    // Nobody demotes or removes themselves, so the last Owner always stays.
    if (target.user_id === session.user.id) throw apiError('CONFLICT');
    return target;
  }

  /** The member as the actor may see them: addresses need `organization.manage`. */
  private memberView(m: OrganizationMemberRecord): OrganizationMember {
    const { session, members } = this.data;
    return {
      ...m,
      email: hasPermission(session, 'organization.manage') ? m.email : null,
      project_count: new Set(members.filter((x) => x.user_id === m.user_id).map((x) => x.project_id)).size,
    };
  }

  private userTarget(m: OrganizationMemberRecord): NonNullable<AuditEvent['target']> {
    return { kind: 'user', id: m.user_id, label: m.display_name };
  }

  /** A reference with the providers that point at it added to its own consumers. */
  private secretView(record: SecretReference): SecretReference {
    const providers = this.data.providers.filter((p) => p.secret_ref === record.reference).map((p) => p.name);
    return { ...structuredClone(record), used_by: [...new Set([...record.used_by, ...providers])] };
  }

  private secretTarget(record: SecretReference): NonNullable<AuditEvent['target']> {
    return { kind: 'secret_reference', id: record.id, label: record.reference };
  }

  private providerTarget(provider: Provider): NonNullable<AuditEvent['target']> {
    return { kind: 'provider', id: provider.id, label: provider.name };
  }

  private taskTarget(task: Task): NonNullable<AuditEvent['target']> {
    return { kind: 'task', id: task.id, label: task.title };
  }

  /** `change` is the version's own word: created, edited, enabled or disabled, as in the fixtures. */
  private recordAgentProfile(change: string, agent: AgentProfile): void {
    this.recordOrganization(
      `agent_profile.${change}`,
      { kind: 'agent_profile', id: agent.id, label: agent.name },
      [{ key: 'version', value: String(agent.version) }],
      'agent.manage',
    );
  }

  private recordWorkflowDefinition(change: 'created' | 'updated', flow: WorkflowDefinition): void {
    this.recordOrganization(
      `workflow_definition.${change}`,
      { kind: 'workflow_definition', id: flow.id, label: flow.name },
      [{ key: 'version', value: String(flow.version) }],
      'agent.manage',
    );
  }

  /** An organization-level audit event by the actor, such as a member, invitation or account change. */
  private recordOrganization(
    action: string,
    target: NonNullable<AuditEvent['target']>,
    details: { key: string; value: string }[],
    permission: string | null = 'organization.manage',
  ): void {
    this.recordProject(action, null, null, target, details, permission);
  }

  /** An audit event by the actor, scoped to a project (and task) or, with `projectId` null, to the organization. */
  private recordProject(
    action: string,
    projectId: string | null,
    taskId: string | null,
    target: NonNullable<AuditEvent['target']>,
    details: { key: string; value: string }[],
    permission: string | null,
  ): void {
    const { session } = this.data;
    this.record({
      organization_id: session.organization.id,
      project_id: projectId,
      actor: { kind: 'user', id: session.user.id, label: session.user.display_name },
      action,
      result: 'success',
      occurred_at: new Date().toISOString(),
      target,
      permission,
      reason: null,
      task_id: taskId,
      workflow_run_id: null,
      agent_run_id: null,
      model: null,
      correlation_id: `sim-${crypto.randomUUID().slice(0, 8)}`,
      details: details.map((d) => ({ ...d, redacted: false })),
    });
  }

  /** Appends to the log. Nothing edits or removes an event. */
  private record(draft: Omit<AuditEvent, 'id'>): void {
    const id = `evt-${String(this.data.audit.length + 1).padStart(4, '0')}`;
    this.data.audit.unshift({ ...draft, id });
  }

  /** The actor's deliverable notifications (live records, not copies): readable projects, and in-app kinds still on. */
  private ownNotifications(): Notification[] {
    const { session, notifications, notificationPreferences } = this.data;
    const inApp = new Set(notificationPreferences.filter((p) => p.channels.in_app).map((p) => p.kind));
    return notifications.filter(
      (n) =>
        inApp.has(n.kind) &&
        (n.project_id === null
          ? hasPermission(session, 'organization.manage')
          : hasPermission(session, 'project.read', n.project_id)),
    );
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
