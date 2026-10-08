import { DiagnosticResult, Provider, ProviderStatus } from '../../core/models';
import { TaskTone } from '../tasks/task-tone';

/** 16x16 stroke icon paths. Colour is never the only signal: every badge also carries a translated name. */
export const ICONS = {
  check: 'M3.5 8.5l3 3 6-7',
  x: 'M4 4l8 8M12 4l-8 8',
  minus: 'M4 8h8',
  warn: 'M8 2.5l6 10.5H2zM8 6.8v3M8 11.4h.01',
  clock: 'M8 2.25a5.75 5.75 0 1 0 0 11.5 5.75 5.75 0 0 0 0-11.5z M8 4.8V8l2.2 1.4',
  info: 'M8 2.25a5.75 5.75 0 1 0 0 11.5 5.75 5.75 0 0 0 0-11.5z M8 7.4v3.4M8 5.2h.01',
  cloud: 'M4.5 12.5a3 3 0 0 1-.4-5.97A4 4 0 0 1 12 7a2.8 2.8 0 0 1-.5 5.5z',
  terminal: 'M3.5 3h9A1.5 1.5 0 0 1 14 4.5v7a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11.5v-7A1.5 1.5 0 0 1 3.5 3z M5 7l2 1.5L5 10M8.5 10.5H11',
  lock: 'M4.7 7h6.6a1.2 1.2 0 0 1 1.2 1.2v4.1a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V8.2A1.2 1.2 0 0 1 4.7 7z M5.5 7V5.2a2.5 2.5 0 0 1 5 0V7',
  shield: 'M8 2l5 2v4c0 3-2.2 4.8-5 6-2.8-1.2-5-3-5-6V4z M5.8 8l1.7 1.7 3-3.2',
  gear: 'M3 5h10M3 11h10 M7.6 5a1.6 1.6 0 1 1-3.2 0 1.6 1.6 0 0 1 3.2 0z M12.1 11a1.6 1.6 0 1 1-3.2 0 1.6 1.6 0 0 1 3.2 0z',
  tools: 'M10.5 2.5a3 3 0 0 0-2.7 4L2.5 11.8l1.7 1.7 5.3-5.3a3 3 0 0 0 4-2.7l-2 2-1.5-.4-.4-1.5z',
  structured: 'M6 3C4.5 3 4.5 4 4.5 5.5S4 8 3 8c1 0 1.5.5 1.5 2.5S4.5 13 6 13M10 3c1.5 0 1.5 1 1.5 2.5S12 8 13 8c-1 0-1.5.5-1.5 2.5S11.5 13 10 13',
  images:
    'M4 3.5h8A1.5 1.5 0 0 1 13.5 5v6a1.5 1.5 0 0 1-1.5 1.5H4A1.5 1.5 0 0 1 2.5 11V5A1.5 1.5 0 0 1 4 3.5z M7 6.5a1 1 0 1 1-2 0 1 1 0 0 1 2 0z M3 12l3.5-3.5 2.5 2.5 1.5-1.5L13 12',
  reasoning: 'M8 2.5a4 4 0 0 0-2 7.5v1.5h4V10a4 4 0 0 0-2-7.5zM6.5 13.5h3',
} as const;

const STATUS_TONES: Record<ProviderStatus, TaskTone> = {
  configured: 'info',
  authenticated: 'success',
  available: 'success',
  rate_limited: 'warning',
  unavailable: 'danger',
  misconfigured: 'danger',
};

const STATUS_ICONS: Record<ProviderStatus, string> = {
  configured: ICONS.gear,
  authenticated: ICONS.shield,
  available: ICONS.check,
  rate_limited: ICONS.clock,
  unavailable: ICONS.x,
  misconfigured: ICONS.warn,
};

const RESULT_TONES: Record<DiagnosticResult, TaskTone> = {
  pass: 'success',
  fail: 'danger',
  not_applicable: 'neutral',
  unknown: 'neutral',
};

const RESULT_ICONS: Record<DiagnosticResult, string> = {
  pass: ICONS.check,
  fail: ICONS.x,
  not_applicable: ICONS.minus,
  unknown: ICONS.minus,
};

export const statusTone = (status: ProviderStatus): TaskTone => STATUS_TONES[status];
export const statusIcon = (status: ProviderStatus): string => STATUS_ICONS[status];
export const resultTone = (result: DiagnosticResult): TaskTone => RESULT_TONES[result];
export const resultIcon = (result: DiagnosticResult): string => RESULT_ICONS[result];

/** Subscription-backed and API-billed execution are always shown apart (architecture.md#providers-and-models). */
export const billing = (provider: Provider): 'subscription' | 'api_billed' =>
  provider.auth_method === 'NATIVE_SUBSCRIPTION' ? 'subscription' : 'api_billed';

export type Availability = 'disabled' | 'available' | 'rate_limited' | 'unverified' | 'unavailable';

/** What a model can be used for right now, which follows its connection. */
export function availability(provider: Provider): { key: Availability; tone: TaskTone; icon: string } {
  if (!provider.enabled) return { key: 'disabled', tone: 'neutral', icon: ICONS.x };
  switch (provider.status) {
    case 'available':
    case 'authenticated':
      return { key: 'available', tone: 'success', icon: ICONS.check };
    case 'rate_limited':
      return { key: 'rate_limited', tone: 'warning', icon: ICONS.clock };
    case 'configured':
      return { key: 'unverified', tone: 'info', icon: ICONS.info };
    default:
      return { key: 'unavailable', tone: 'danger', icon: ICONS.x };
  }
}

export const formatDateTime = (lang: string | undefined, iso: string): string =>
  new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(iso));

export const formatDate = (lang: string | undefined, iso: string): string =>
  new Intl.DateTimeFormat(lang, { dateStyle: 'medium' }).format(new Date(iso));
