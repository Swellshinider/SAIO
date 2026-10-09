import { HealthCheck, PlatformSettings, Plugin, Provider, SecretReference } from '../models';

// Platform fixtures. Reference names, plugin descriptions and health details stand in for backend data and are not
// translated. Provider-backed references are derived from the scenario's providers, so each one points at a real connection.

/** A stored reference. `used_by` lists consumers that are not providers; provider names are added when listing. */
export type SecretRecord = SecretReference;

export interface PlatformData {
  settings: PlatformSettings;
  secrets: SecretRecord[];
  plugins: Plugin[];
  health: HealthCheck[];
}

const CHECKED = '2026-10-09T08:50:00Z';

/** What a workspace starts with before anyone configures it. */
export function defaultSettings(): PlatformSettings {
  return {
    budget: {
      max_cost_per_task: 10,
      max_agent_runs: 10,
      max_total_tokens: 500_000,
      max_runtime_minutes: 60,
      warning_threshold_percent: 80,
      on_threshold: 'warn',
    },
    tool_policy: {
      network_mode: 'disabled',
      allowlist: [],
      denied_paths: ['/etc/**', '~/.ssh/**', '**/.env'],
      denied_commands: ['rm -rf /', 'sudo *'],
      escalation_default: 'human_approval',
    },
  };
}

function configuredSettings(): PlatformSettings {
  return {
    budget: {
      max_cost_per_task: 20,
      max_agent_runs: 20,
      max_total_tokens: 2_000_000,
      max_runtime_minutes: 90,
      warning_threshold_percent: 80,
      on_threshold: 'pause_for_approval',
    },
    tool_policy: {
      network_mode: 'allowlist',
      allowlist: ['github.com', 'api.github.com', 'registry.npmjs.org', 'pypi.org', '*.pythonhosted.org'],
      denied_paths: ['/etc/**', '~/.ssh/**', '**/.env', '**/*.pem'],
      denied_commands: ['rm -rf /', 'curl * | sh', 'sudo *', 'git push --force*'],
      escalation_default: 'human_approval',
    },
  };
}

function secrets(providers: Provider[]): SecretRecord[] {
  const fromProviders: SecretRecord[] = providers
    .filter((p) => p.secret_ref !== null)
    .map((p, i) => ({
      id: `s-${i + 1}`,
      reference: p.secret_ref as string,
      scope: 'organization',
      used_by: [],
      resolve_status: 'resolved',
      updated_at: `2026-09-${String(28 - i * 7).padStart(2, '0')}T10:12:00Z`,
    }));
  const own = (n: number, reference: string, scope: SecretRecord['scope'], used_by: string[], status: SecretRecord['resolve_status'], at: string): SecretRecord =>
    ({ id: `s-${fromProviders.length + n}`, reference, scope, used_by, resolve_status: status, updated_at: at });
  return [
    ...fromProviders,
    own(1, 'secret://source-control/github/app-key', 'organization', ['GitHub integration'], 'misconfigured', '2026-10-02T08:05:00Z'),
    own(2, 'secret://projects/atlas-api/deploy-token', 'project', [], 'unresolved', '2026-10-05T11:50:00Z'),
    own(3, 'secret://notifications/slack/webhook', 'organization', [], 'unresolved', '2026-10-08T17:20:00Z'),
  ];
}

function plugins(): Plugin[] {
  const p = (id: string, name: string, extension_point: Plugin['extension_point'], version: string, description: string,
    capabilities: string[], enabled: boolean, has_adapter = true): Plugin =>
    ({ id, name, extension_point, version, description, capabilities, enabled, has_adapter });
  return [
    p('github', 'GitHub', 'SourceControlProvider', '1.4.0', 'Clones repositories, pushes branches and opens pull requests.',
      ['repo.read', 'branch.write', 'pull_request.create', 'webhook.receive'], true),
    p('docker-sandbox', 'Docker sandbox', 'SandboxProvider', '1.2.1', 'Runs workers in isolated containers, one Git worktree each.',
      ['container.run', 'workspace.mount_worktree', 'network.enforce_policy'], true),
    p('local-artifacts', 'Local artifact storage', 'ArtifactStorage', '1.0.3', 'Stores versioned artifacts on a local volume.',
      ['artifact.read', 'artifact.write'], true),
    p('anthropic', 'Anthropic API', 'ProviderAdapter', '0.9.0', 'Invokes Claude models through a secret reference.',
      ['model.invoke', 'secret.resolve_own_reference'], true),
    p('codex-client', 'Codex native client', 'NativeClientAdapter', '0.6.2', 'Drives the locally installed Codex client with its own sign-in.',
      ['process.spawn_in_sandbox', 'native_auth.status_only'], true),
    p('linear', 'Linear', 'TaskSource', '0.3.0', 'Imports issues as tasks and posts status comments.',
      ['issue.read', 'comment.write'], false),
    p('slack', 'Slack notifications', 'NotificationProvider', '0.1.0', 'Would deliver notifications to a Slack channel.',
      ['message.send'], false, false),
  ];
}

const check = (id: string, status: HealthCheck['status'], detail: string, checked_at: string | null = CHECKED): HealthCheck =>
  ({ id, status, detail, checked_at });

function health(): HealthCheck[] {
  return [
    check('postgresql', 'healthy', 'Primary accepting connections. All 14 migrations applied.'),
    check('redis', 'degraded', 'Replica lag 340 ms. Redis is a queue and cache, never the only store.'),
    check('artifact_storage', 'healthy', 'Local volume writable. 62% of 200 GB used.'),
    check('job_queue', 'healthy', '3 jobs queued, 0 stuck. Oldest wait 4 s.'),
    check('sandbox_runtime', 'healthy', 'Docker reachable through the sandbox provider. No host Docker socket mounted.'),
    check('source_control', 'unavailable', 'GitHub webhook deliveries are failing with HTTP 401. Last success 2 h ago.'),
    check('provider_connections', 'degraded', 'Anthropic and OpenAI respond. Codex is not signed in.'),
    check('native_clients', 'unknown', 'Codex sign-in state has not been verified since the worker restarted.', '2026-10-08T17:00:00Z'),
  ];
}

/** The result of "Run checks": scripted, because no real service is probed. */
export const SCRIPTED_HEALTH: Record<string, Pick<HealthCheck, 'status' | 'detail'>> = {
  postgresql: { status: 'healthy', detail: 'Primary accepting connections. All 14 migrations applied.' },
  redis: { status: 'healthy', detail: 'Replica lag 12 ms.' },
  artifact_storage: { status: 'healthy', detail: 'Local volume writable. 62% of 200 GB used.' },
  job_queue: { status: 'healthy', detail: '2 jobs queued, 0 stuck. Oldest wait 2 s.' },
  sandbox_runtime: { status: 'healthy', detail: 'Docker reachable through the sandbox provider. No host Docker socket mounted.' },
  source_control: { status: 'degraded', detail: 'Webhook deliveries recovered. API rate limit at 82% of the hourly quota.' },
  provider_connections: { status: 'degraded', detail: 'Anthropic and OpenAI respond. Codex is not signed in.' },
  native_clients: { status: 'degraded', detail: 'Codex native client is not signed in on the worker machine.' },
};

/** A configured workspace, or a fresh one: defaults, no references or plugins, and checks that never ran. */
export function platformFor(providers: Provider[], withData: boolean): PlatformData {
  if (!withData) {
    return {
      settings: defaultSettings(),
      secrets: [],
      plugins: [],
      health: health().map((h) => check(h.id, 'unknown', 'Not checked yet.', null)),
    };
  }
  return { settings: configuredSettings(), secrets: secrets(providers), plugins: plugins(), health: health() };
}
