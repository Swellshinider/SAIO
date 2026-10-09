import { Notification, NotificationKind } from '../../core/models';
import { ICONS as TEAM_ICONS } from '../team/team-view';

/** 16x16 stroke icon paths. A kind is never colour alone: each also carries a translated name. */
export const ICONS = {
  lock: TEAM_ICONS.lock,
  warn: TEAM_ICONS.warn,
  approval: TEAM_ICONS.shield,
  blocked: 'M8 2.25a5.75 5.75 0 1 0 0 11.5 5.75 5.75 0 0 0 0-11.5z M6.5 5.5v5M9.5 5.5v5',
  failed: 'M4 4l8 8M12 4l-8 8',
  completed: 'M3.5 8.5l3 3 6-7',
  budget: 'M2.5 11.5a5.5 5.5 0 1 1 11 0M8 11l2.5-3.5M4 11.5h.01M12 11.5h.01',
  key: 'M5.5 8a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z M7.3 8.7L13 3M10.5 5.5l1.5 1.5',
  conflict:
    'M4 1.9a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M4 10.5a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M12 10.5a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M4 5.5v5M12 10.5V7M9.5 3.5l3 3M12.5 3.5l-3 3',
  pullRequest:
    'M4 1.9a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M4 10.5a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M12 10.5a1.8 1.8 0 1 0 0 3.6 1.8 1.8 0 0 0 0-3.6z M4 5.5v5M12 10.5V6.5c0-1.4-1-2.5-2.5-2.5H8M9.6 2.4L8 4l1.6 1.6',
  check: 'M3.5 8.5l3 3 6-7',
} as const;

export type Tone = 'warning' | 'danger' | 'success' | 'info';

export const KIND_ICON: Record<NotificationKind, string> = {
  approval_required: ICONS.approval,
  workflow_blocked: ICONS.blocked,
  workflow_failed: ICONS.failed,
  workflow_completed: ICONS.completed,
  budget_threshold: ICONS.budget,
  provider_auth_required: ICONS.key,
  merge_conflict: ICONS.conflict,
  pull_request_created: ICONS.pullRequest,
};

export const KIND_TONE: Record<NotificationKind, Tone> = {
  approval_required: 'warning',
  workflow_blocked: 'warning',
  budget_threshold: 'warning',
  workflow_failed: 'danger',
  provider_auth_required: 'danger',
  merge_conflict: 'danger',
  workflow_completed: 'success',
  pull_request_created: 'info',
};

/** Where opening a notification leads. */
export function targetLink(target: Notification['target']): string[] {
  switch (target.kind) {
    case 'approval':
      return ['/approvals'];
    case 'workflow_run':
      return ['/workflows', target.id];
    case 'provider':
      return ['/providers'];
    case 'organization':
      return ['/platform'];
  }
}

/** "5 minutes ago", "yesterday", in the given language. Whole units, the largest that fits. */
export function relativeTime(lang: string | undefined, iso: string, now = Date.now()): string {
  const seconds = (Date.parse(iso) - now) / 1000;
  const format = new Intl.RelativeTimeFormat(lang, { numeric: 'auto' });
  const abs = Math.abs(seconds);
  if (abs >= 86_400) return format.format(Math.round(seconds / 86_400), 'day');
  if (abs >= 3_600) return format.format(Math.round(seconds / 3_600), 'hour');
  return format.format(Math.round(seconds / 60), 'minute');
}

export interface DayGroup {
  /** Local calendar day, `YYYY-MM-DD`. */
  key: string;
  label: 'today' | 'yesterday' | 'date';
  /** Any instant of that day, for formatting a `date` label. */
  iso: string;
  items: Notification[];
}

const dayKey = (date: Date): string =>
  `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;

/** Groups a newest-first list by local calendar day, keeping the order. */
export function groupByDay(items: Notification[], now = Date.now()): DayGroup[] {
  const today = dayKey(new Date(now));
  const before = new Date(now);
  before.setDate(before.getDate() - 1);
  const yesterday = dayKey(before);

  const groups: DayGroup[] = [];
  for (const item of items) {
    const key = dayKey(new Date(item.created_at));
    let group = groups.find((g) => g.key === key);
    if (!group) {
      group = { key, label: key === today ? 'today' : key === yesterday ? 'yesterday' : 'date', iso: item.created_at, items: [] };
      groups.push(group);
    }
    group.items.push(item);
  }
  return groups;
}
