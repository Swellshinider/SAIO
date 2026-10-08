import { AuditActorKind, AuditResult } from '../../core/models';

/** 16x16 stroke icon paths. A badge is never colour alone: each also carries a translated name. */
export const ICONS = {
  user: 'M8 8a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5z M3 13.5c0-2.5 2.2-4 5-4s5 1.5 5 4',
  agent: 'M5 5.5h6a2 2 0 0 1 2 2V11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7.5a2 2 0 0 1 2-2z M8 5.5V3M6 9h.01M10 9h.01',
  system: 'M3 5h10M3 11h10M6 3.4v3.2M10.5 9.4v3.2',
  lock: 'M4.7 7h6.6a1.2 1.2 0 0 1 1.2 1.2v4.1a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V8.2A1.2 1.2 0 0 1 4.7 7z M5.5 7V5.2a2.5 2.5 0 0 1 5 0V7',
} as const;

export const ACTOR_ICON: Record<AuditActorKind, string> = {
  user: ICONS.user,
  agent: ICONS.agent,
  system: ICONS.system,
};

export const RESULT_ICON: Record<AuditResult, string> = {
  success: 'M3.5 8.5l3 3 6-7',
  denied: 'M8 2.5a5.5 5.5 0 1 0 0 11 5.5 5.5 0 0 0 0-11z M4.2 11.8l7.6-7.6',
  failure: 'M4 4l8 8M12 4l-8 8',
};

export const RESULT_TONE: Record<AuditResult, 'success' | 'warning' | 'danger'> = {
  success: 'success',
  denied: 'warning',
  failure: 'danger',
};

/** The project filter value for events that belong to no project. */
export const ORGANIZATION = 'org';
