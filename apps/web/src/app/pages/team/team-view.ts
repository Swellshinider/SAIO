import { Role } from '../../core/models';

/** 16x16 stroke icon paths. A badge is never colour alone: each also carries a translated name. */
export const ICONS = {
  shield: 'M8 2l5 2v4c0 3-2.2 4.8-5 6-2.8-1.2-5-3-5-6V4z M5.8 8l1.7 1.7 3-3.2',
  lock: 'M4.7 7h6.6a1.2 1.2 0 0 1 1.2 1.2v4.1a1.2 1.2 0 0 1-1.2 1.2H4.7a1.2 1.2 0 0 1-1.2-1.2V8.2A1.2 1.2 0 0 1 4.7 7z M5.5 7V5.2a2.5 2.5 0 0 1 5 0V7',
  team: 'M6 7.7a2.2 2.2 0 1 0 0-4.4 2.2 2.2 0 0 0 0 4.4z M2 13c0-2.3 1.8-3.7 4-3.7s4 1.4 4 3.7 M10.5 3.6a2.2 2.2 0 0 1 0 3.8 M12 9.5c1.3.5 2 1.6 2 3.5',
  mail: 'M3.5 3.5h9a1.5 1.5 0 0 1 1.5 1.5v6a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 11V5a1.5 1.5 0 0 1 1.5-1.5z M2.5 5l5.5 4 5.5-4',
  clock: 'M8 2.25a5.75 5.75 0 1 0 0 11.5 5.75 5.75 0 0 0 0-11.5z M8 4.8V8l2.2 1.4',
  more: 'M3.5 8h.01M8 8h.01M12.5 8h.01',
  plus: 'M8 3v10M3 8h10',
  warn: 'M8 2.5l6 10.5H2z M8 6.8v3M8 11.4h.01',
} as const;

export const ROLE_ICON: Record<Role, string> = {
  owner: ICONS.shield,
  admin: ICONS.shield,
  developer: ICONS.team,
  reviewer: ICONS.team,
  viewer: ICONS.lock,
};

/** Owner and Admin stand out: they manage the organization. */
export const ROLE_TONE: Record<Role, 'info' | 'neutral'> = {
  owner: 'info',
  admin: 'info',
  developer: 'neutral',
  reviewer: 'neutral',
  viewer: 'neutral',
};

/** An invitation closer to its end than this is flagged. */
export const EXPIRES_SOON_DAYS = 2;

export const EMAIL = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;

export function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((word) => word[0])
    .join('')
    .toUpperCase();
}

/** Whole days left, rounded up, never below zero. */
export function daysLeft(iso: string, now = Date.now()): number {
  return Math.max(0, Math.ceil((Date.parse(iso) - now) / 86_400_000));
}
