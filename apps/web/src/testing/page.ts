import { ComponentFixture } from '@angular/core/testing';
import { vi } from 'vitest';
import { MockSaioApi } from '../app/core/mock/mock-saio-api';
import { AuditEvent, AuditQuery, Notification, NotificationQuery } from '../app/core/models';
import { SaioApi, ScenarioId } from '../app/core/saio-api';

/** Selects the scenario and provides a zero-latency mock in place of the real API. */
export function provideMockApi(scenario: ScenarioId) {
  sessionStorage.setItem('saio.mock.scenario', scenario);
  return {
    provide: SaioApi,
    useFactory: () => {
      const api = new MockSaioApi();
      api.latencyMs = 0;
      return api;
    },
  };
}

export const root = (f: ComponentFixture<unknown>) => f.nativeElement as HTMLElement;
export const text = (f: ComponentFixture<unknown>) => root(f).textContent ?? '';

/** Re-renders until `check` stops throwing. */
export async function until(fixture: ComponentFixture<unknown>, check: () => void): Promise<void> {
  await vi.waitFor(() => {
    fixture.detectChanges();
    check();
  });
}

export function button(fixture: ComponentFixture<unknown>, label: string): HTMLButtonElement {
  return [...root(fixture).querySelectorAll('button')].filter((b) => b.textContent?.includes(label))[0];
}

/** Every item of a keyset-paged list, following the cursors. */
async function allPages<T>(fetch: (cursor?: string) => Promise<{ items: T[]; next_cursor: string | null }>): Promise<T[]> {
  const items: T[] = [];
  let cursor: string | undefined;
  do {
    const page = await fetch(cursor);
    items.push(...page.items);
    cursor = page.next_cursor ?? undefined;
  } while (cursor);
  return items;
}

/** Every audit event the actor can read, newest first. */
export const allAudit = (api: SaioApi, query: AuditQuery = {}): Promise<AuditEvent[]> =>
  allPages((cursor) => api.listAuditEvents({ ...query, limit: 200, cursor }));

/** Every notification the actor can read, newest first. */
export const allNotifications = (api: SaioApi, query: NotificationQuery = {}): Promise<Notification[]> =>
  allPages((cursor) => api.listNotifications({ ...query, limit: 200, cursor }));
