import {
  ApiErrorCode,
  BudgetAction,
  HealthStatus,
  PlatformBudget,
  SecretResolveStatus,
  ToolPolicy,
} from '../../core/models';
import { ICONS as NOTIFICATION_ICONS } from '../notifications/notifications-view';
import { ICONS as PROVIDER_ICONS } from '../providers/provider-view';
import { TaskTone } from '../tasks/task-tone';

/** 16x16 stroke icon paths. A badge is never colour alone: each also carries a translated name. */
export const ICONS = {
  check: PROVIDER_ICONS.check,
  x: PROVIDER_ICONS.x,
  warn: PROVIDER_ICONS.warn,
  lock: PROVIDER_ICONS.lock,
  gauge: NOTIFICATION_ICONS.budget,
  key: NOTIFICATION_ICONS.key,
  dot: 'M8 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8z',
} as const;

export const TABS = ['budgets', 'policy', 'secrets', 'plugins', 'diagnostics'] as const;
export type Tab = (typeof TABS)[number];

// Budgets

export const BUDGET_FIELDS = [
  { key: 'max_cost_per_task', whole: false, mode: 'decimal' },
  { key: 'max_agent_runs', whole: true, mode: 'numeric' },
  { key: 'max_total_tokens', whole: true, mode: 'numeric' },
  { key: 'max_runtime_minutes', whole: true, mode: 'numeric' },
  { key: 'warning_threshold_percent', whole: true, mode: 'numeric' },
] as const;
export type BudgetField = (typeof BUDGET_FIELDS)[number]['key'];
export type BudgetProblem = 'positive' | 'whole' | 'percent';
export type BudgetDraft = Record<BudgetField, string> & { on_threshold: BudgetAction };

export const budgetDraft = (budget: PlatformBudget): BudgetDraft => ({
  max_cost_per_task: String(budget.max_cost_per_task),
  max_agent_runs: String(budget.max_agent_runs),
  max_total_tokens: String(budget.max_total_tokens),
  max_runtime_minutes: String(budget.max_runtime_minutes),
  warning_threshold_percent: String(budget.warning_threshold_percent),
  on_threshold: budget.on_threshold,
});

/**
 * Mirrors what the backend accepts: a positive number, whole numbers for runs, tokens and minutes, and a whole
 * threshold from 1 to 100. The backend still decides, so a `VALIDATION_FAILED` answer is handled as well.
 */
export function validateBudget(draft: BudgetDraft): { budget: PlatformBudget | null; problems: Partial<Record<BudgetField, BudgetProblem>> } {
  const problems: Partial<Record<BudgetField, BudgetProblem>> = {};
  for (const { key, whole } of BUDGET_FIELDS) {
    const value = draft[key].trim();
    if (key === 'warning_threshold_percent') {
      if (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > 100) problems[key] = 'percent';
    } else if (!/^\d+(\.\d+)?$/.test(value) || Number(value) <= 0) problems[key] = 'positive';
    else if (whole && !/^\d+$/.test(value)) problems[key] = 'whole';
  }
  if (Object.keys(problems).length > 0) return { budget: null, problems };
  return {
    budget: {
      max_cost_per_task: Number(draft.max_cost_per_task),
      max_agent_runs: Number(draft.max_agent_runs),
      max_total_tokens: Number(draft.max_total_tokens),
      max_runtime_minutes: Number(draft.max_runtime_minutes),
      warning_threshold_percent: Number(draft.warning_threshold_percent),
      on_threshold: draft.on_threshold,
    },
    problems,
  };
}

// Tool policy

export const POLICY_LISTS = ['allowlist', 'denied_paths', 'denied_commands'] as const;
export type PolicyList = (typeof POLICY_LISTS)[number];

export const MAX_ENTRY_LENGTH = 120;

/** A host such as `api.example.com` or `*.example.com`, without scheme or path (same rule as the backend). */
export const HOST = /^(\*\.)?[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+(:\d{1,5})?$/i;

export type EntryProblem = 'empty' | 'length' | 'host' | 'duplicate';

/** The value to add, or why it cannot be. A duplicate is a conflict; everything else fails validation. */
export function checkEntry(list: PolicyList, raw: string, current: readonly string[]): { value: string } | { problem: EntryProblem; code: 'VALIDATION_FAILED' | 'CONFLICT' } {
  const value = raw.trim();
  if (!value) return { problem: 'empty', code: 'VALIDATION_FAILED' };
  if (value.length > MAX_ENTRY_LENGTH) return { problem: 'length', code: 'VALIDATION_FAILED' };
  if (list === 'allowlist' && !HOST.test(value)) return { problem: 'host', code: 'VALIDATION_FAILED' };
  if (current.includes(value)) return { problem: 'duplicate', code: 'CONFLICT' };
  return { value };
}

export const samePolicy = (a: ToolPolicy, b: ToolPolicy): boolean => JSON.stringify(a) === JSON.stringify(b);

/** The rules no role, project, plugin or setting can change (security.md). */
export const HARD_RULES = ['dockerSocket', 'hostFilesystem', 'secrets', 'repository', 'tests'] as const;

// Secrets

export const SECRET_REFERENCE = /^secret:\/\/[\w./-]+$/;
/** Well-known API key prefixes. A match is refused and never kept, because it is a value and not a reference. */
const KEY_PREFIX = /^(sk|pk|rk)-|^(ghp|gho|ghu|ghs|github_pat)_|^xox[a-z]-|^AKIA|^AIza|^eyJ/i;
const LONG_TOKEN = /^[A-Za-z0-9_+=-]{24,}$/;

export type ReferenceProblem = 'empty' | 'keylike' | 'format' | 'duplicate';

export function checkReference(raw: string, existing: readonly string[]): { value: string } | { problem: ReferenceProblem; code: 'VALIDATION_FAILED' | 'CONFLICT' } {
  const value = raw.trim();
  if (!value) return { problem: 'empty', code: 'VALIDATION_FAILED' };
  if (!value.startsWith('secret://') && (KEY_PREFIX.test(value) || LONG_TOKEN.test(value))) {
    return { problem: 'keylike', code: 'VALIDATION_FAILED' };
  }
  if (!SECRET_REFERENCE.test(value)) return { problem: 'format', code: 'VALIDATION_FAILED' };
  if (existing.includes(value)) return { problem: 'duplicate', code: 'CONFLICT' };
  return { value };
}

export const RESOLVE_TONE: Record<SecretResolveStatus, TaskTone> = {
  resolved: 'success',
  unresolved: 'warning',
  misconfigured: 'danger',
};

export const RESOLVE_ICON: Record<SecretResolveStatus, string> = {
  resolved: ICONS.check,
  unresolved: ICONS.warn,
  misconfigured: ICONS.x,
};

// Diagnostics

export const HEALTH_COMPONENTS = [
  'postgresql',
  'redis',
  'artifact_storage',
  'job_queue',
  'sandbox_runtime',
  'source_control',
  'provider_connections',
  'native_clients',
] as const;

export const HEALTH_TONE: Record<HealthStatus, TaskTone> = {
  healthy: 'success',
  degraded: 'warning',
  unavailable: 'danger',
  unknown: 'neutral',
};

export const HEALTH_ICON: Record<HealthStatus, string> = {
  healthy: ICONS.check,
  degraded: ICONS.warn,
  unavailable: ICONS.x,
  unknown: ICONS.dot,
};

/** A component that is not healthy but was checked: degraded or unavailable. Unknown is not an issue yet. */
export const isIssue = (status: HealthStatus): boolean => status === 'degraded' || status === 'unavailable';

// Errors

export type ActionName = 'budget' | 'policy' | 'secretRemove' | 'secretAdd' | 'plugin' | 'checks';

/** Codes that have their own wording for an action, because the generic message would mislead there. */
const SPECIFIC: Record<ActionName, readonly ApiErrorCode[]> = {
  budget: ['VALIDATION_FAILED'],
  policy: ['VALIDATION_FAILED'],
  secretAdd: ['VALIDATION_FAILED', 'CONFLICT'],
  secretRemove: ['CONFLICT'],
  plugin: ['CONFLICT'],
  checks: [],
};

/** The catalog key explaining an API failure for this action, falling back to the generic one. */
export function errorKey(action: ActionName, code: ApiErrorCode): string {
  return SPECIFIC[action].includes(code) ? `platform.errors.${action}.${code}` : `errors.${code}`;
}

/** Space-separated ids for `aria-describedby`, skipping the ones that do not apply. */
export function describedBy(...ids: (string | false | null | undefined)[]): string | null {
  const list = ids.filter(Boolean);
  return list.length > 0 ? list.join(' ') : null;
}
