import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { Notification } from '../../core/models';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { UnreadNotifications } from '../../core/unread-notifications';
import { provideTestTransloco } from '../../../testing/transloco';
import { allNotifications, button, provideMockApi, root, text, until } from '../../../testing/page';
import { Notifications } from './notifications';
import { groupByDay, relativeTime, targetLink } from './notifications-view';

interface Inputs {
  tab?: string;
  kind?: string;
  project?: string;
  unread?: string;
}

/** `pageSize` makes the server answer with small pages, so paging shows up without hundreds of fixtures. */
function setup(scenario: ScenarioId, inputs: Inputs = {}, pageSize?: number): ComponentFixture<Notifications> {
  TestBed.configureTestingModule({
    imports: [Notifications],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Notifications);
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  if (pageSize) {
    const api = TestBed.inject(SaioApi);
    const real = api.listNotifications.bind(api);
    vi.spyOn(api, 'listNotifications').mockImplementation((query) => real({ ...query, limit: pageSize }));
  }
  fixture.detectChanges();
  return fixture;
}

const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('li.nrow')];
const unreadRows = (f: ComponentFixture<unknown>) => rows(f).filter((r) => r.querySelector('[role="img"]'));
const groups = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('section.day')];
const toggleOf = (row: HTMLElement) => row.querySelector<HTMLButtonElement>('.nact button')!;
const ready = (f: ComponentFixture<unknown>) => until(f, () => expect(rows(f).length).toBeGreaterThan(0));

async function unreadService(f: ComponentFixture<unknown>): Promise<UnreadNotifications> {
  const service = TestBed.inject(UnreadNotifications);
  await until(f, () => expect(service.count()).toBeGreaterThan(0));
  return service;
}

afterEach(() => sessionStorage.clear());

describe('Notifications page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading notifications…'));
    expect(rows(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Notifications could not be loaded');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('tells a person with nothing to read that they are all caught up', async () => {
    const fixture = setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain("You're all caught up"));
    expect(rows(fixture).length).toBe(0);
    expect(button(fixture, 'Mark all read').disabled).toBe(true);
    expect(text(fixture)).toContain('Everything on this page is simulated local mock data');
  });

  it('groups the inbox by day and counts what is unread', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const api = TestBed.inject(SaioApi);
    const all = await allNotifications(api);

    expect(rows(fixture).length).toBe(all.length);
    expect(groups(fixture).length).toBeGreaterThan(1);
    expect(groups(fixture).reduce((sum, g) => sum + g.querySelectorAll('li.nrow').length, 0)).toBe(all.length);
    expect(text(fixture)).toContain(`${all.filter((n) => !n.read_at).length} unread of ${all.length} notifications`);
    expect(text(fixture)).toMatch(/Inbox\s*\d+ unread/);
    expect(unreadRows(fixture).length).toBe(all.filter((n) => !n.read_at).length);

    // An Admin also receives organization-level alerts.
    expect(rows(fixture).some((r) => r.querySelector('.nmeta')?.textContent?.includes('Organization'))).toBe(true);
    expect(text(fixture)).toContain('Your notifications only.');
    expect(text(fixture)).toContain('organization-level alerts');
    expect(root(fixture).querySelector('#notifications-project')?.textContent).toContain('Organization-level');
    const first = rows(fixture)[0];
    expect(first.querySelector('time')?.getAttribute('title')).toBeTruthy();
    expect(first.querySelector('a')?.getAttribute('href')).toMatch(/^\/(approvals|workflows|providers|platform)/);
  });

  it('filters by kind and by unread, and offers to clear filters when nothing matches', async () => {
    const fixture = setup('team-admin', { kind: 'approval_required' });
    await ready(fixture);
    expect(rows(fixture).every((r) => r.querySelector('.badge')?.textContent?.includes('Approval required'))).toBe(true);
    expect(text(fixture)).toMatch(/\d+ notifications? shown, \d+ unread in total/);

    fixture.componentRef.setInput('kind', undefined);
    fixture.componentRef.setInput('unread', 'true');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(unreadRows(fixture).length).toBe(rows(fixture).length);
    expect(root(fixture).querySelector('#notifications-unread')?.getAttribute('aria-checked')).toBe('true');

    // Read notifications of that kind exist, so combining the filters leaves nothing.
    fixture.componentRef.setInput('kind', 'merge_conflict');
    await until(fixture, () => expect(text(fixture)).toContain('No notifications match these filters'));
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    button(fixture, 'Clear filters').click();
    expect(navigate).toHaveBeenCalledWith(['/notifications'], {
      queryParams: { kind: null, project: null, unread: null },
      queryParamsHandling: 'merge',
    });
  });

  it('filters by project and by organization-level alerts', async () => {
    const fixture = setup('team-admin', { project: 'organization' });
    await ready(fixture);
    expect(rows(fixture).every((r) => r.querySelector('.nmeta')?.textContent?.includes('Organization'))).toBe(true);
    const all = await allNotifications(TestBed.inject(SaioApi));
    expect(rows(fixture).length).toBe(all.filter((n) => n.project_id === null).length);
  });

  it('writes a filter into the query parameters', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    const select = root(fixture).querySelector<HTMLSelectElement>('#notifications-kind')!;
    select.value = 'workflow_failed';
    select.dispatchEvent(new Event('change'));
    expect(navigate).toHaveBeenCalledWith(['/notifications'], { queryParams: { kind: 'workflow_failed' }, queryParamsHandling: 'merge' });

    root(fixture).querySelector<HTMLButtonElement>('#notifications-unread')!.click();
    expect(navigate).toHaveBeenCalledWith(['/notifications'], { queryParams: { unread: 'true' }, queryParamsHandling: 'merge' });
  });

  it('marks a notification read and unread and refreshes the unread count', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const service = await unreadService(fixture);
    const before = service.count();

    const row = unreadRows(fixture)[0];
    const id = toggleOf(row).id;
    expect(toggleOf(row).textContent).toContain('Mark read');
    toggleOf(row).click();
    await until(fixture, () => expect(root(fixture).querySelector<HTMLElement>(`#${id}`)!.textContent).toContain('Mark unread'));
    expect(root(fixture).querySelector(`#${id}`)!.closest('li')!.querySelector('[role="img"]')).toBeNull();
    await until(fixture, () => expect(service.count()).toBe(before - 1));
    expect(text(fixture)).toContain('marked as read.');
    expect(text(fixture)).toContain('Simulated. Only local mock data changed');

    root(fixture).querySelector<HTMLButtonElement>(`#${id}`)!.click();
    await until(fixture, () => expect(root(fixture).querySelector<HTMLElement>(`#${id}`)!.textContent).toContain('Mark read'));
    await until(fixture, () => expect(service.count()).toBe(before));
    expect(text(fixture)).toContain('marked as unread.');
  });

  it('marks every unread notification read', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const service = await unreadService(fixture);
    const count = service.count();

    button(fixture, 'Mark all read').click();
    await until(fixture, () => expect(unreadRows(fixture).length).toBe(0));
    await until(fixture, () => expect(service.count()).toBe(0));
    expect(text(fixture)).toContain(`${count} notifications marked read.`);
    expect(button(fixture, 'Mark all read').disabled).toBe(true);

    // With nothing unread, "Unread only" is an all-caught-up page and not an error.
    fixture.componentRef.setInput('unread', 'true');
    await until(fixture, () => expect(text(fixture)).toContain('There are no unread notifications'));
    expect(button(fixture, 'Show all notifications')).toBeTruthy();
  });

  it('marks all read as of the moment the inbox was loaded, not by listing ids', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const mark = vi.spyOn(TestBed.inject(SaioApi), 'markNotifications');

    button(fixture, 'Mark all read').click();
    await until(fixture, () => expect(unreadRows(fixture).length).toBe(0));
    expect(mark).toHaveBeenCalledTimes(1);
    expect(mark.mock.calls[0][0]).toEqual({ all: true, up_to: expect.any(String) });
  });

  it('loads older notifications on demand and keeps them when one is marked', async () => {
    const fixture = setup('team-admin', {}, 3);
    await ready(fixture);
    expect(rows(fixture).length).toBe(3);
    expect(text(fixture)).toMatch(/3 notifications shown, \d+ unread in total/);

    const total = (await allNotifications(TestBed.inject(SaioApi))).length;
    expect(total).toBeGreaterThan(6);
    button(fixture, 'Load older notifications').click();
    await until(fixture, () => expect(rows(fixture).length).toBe(6));

    // Marking one does not throw the loaded pages away.
    toggleOf(rows(fixture)[0]).click();
    await until(fixture, () => expect(text(fixture)).toContain('marked as'));
    expect(rows(fixture).length).toBe(6);

    while (rows(fixture).length < total) {
      const shown = rows(fixture).length;
      button(fixture, 'Load older notifications').click();
      await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(shown));
    }
    expect(button(fixture, 'Load older notifications')).toBeUndefined();
  });

  it('takes the unread total from the server, whatever the filters show', async () => {
    const fixture = setup('team-admin', { kind: 'merge_conflict' });
    await ready(fixture);
    const unread = (await allNotifications(TestBed.inject(SaioApi))).filter((n) => !n.read_at).length;
    expect(text(fixture)).toContain(`${unread} unread in total`);
    expect(root(fixture).querySelector('[role="tab"] .badge')?.textContent).toContain(String(unread));
  });

  it('opens the source of a notification and marks it read on the way', async () => {
    const fixture = setup('team-admin', { kind: 'approval_required' });
    await ready(fixture);
    const service = await unreadService(fixture);
    const before = service.count();

    const link = unreadRows(fixture)[0].querySelector<HTMLAnchorElement>('a.ntitle')!;
    expect(link.getAttribute('href')).toBe('/approvals');
    link.click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/approvals'));
    await until(fixture, () => expect(service.count()).toBe(before - 1));
  });

  it('links a workflow run notification to the run', async () => {
    const fixture = setup('team-admin', { kind: 'workflow_failed' });
    await ready(fixture);
    expect(rows(fixture)[0].querySelector('a.ntitle')?.getAttribute('href')).toMatch(/^\/workflows\/.+/);
  });

  it('moves between the tabs with the keyboard', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    const tab = root(fixture).querySelector<HTMLElement>('#notifications-tab-inbox')!;
    tab.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    expect(navigate).toHaveBeenCalledWith(['/notifications'], { queryParams: { tab: 'preferences' }, queryParamsHandling: 'merge' });
    tab.dispatchEvent(new KeyboardEvent('keydown', { key: 'Home', bubbles: true }));
    expect(navigate).toHaveBeenCalledWith(['/notifications'], { queryParams: { tab: null }, queryParamsHandling: 'merge' });
  });

  describe('preferences', () => {
    const checkbox = (f: ComponentFixture<unknown>, id: string) => root(f).querySelector<HTMLInputElement>(`#${id}`)!;
    const untilPreferences = (f: ComponentFixture<unknown>) => until(f, () => expect(root(f).querySelector('table')).not.toBeNull());

    it('only lets in-app delivery be turned on', async () => {
      const fixture = setup('team-admin', { tab: 'preferences' });
      await untilPreferences(fixture);
      const boxes = [...root(fixture).querySelectorAll<HTMLInputElement>('tbody input[type="checkbox"]')];
      expect(boxes.length).toBe(8 * 6);
      expect(boxes.filter((b) => !b.disabled).length).toBe(8);
      expect(boxes.filter((b) => b.disabled).every((b) => !b.checked)).toBe(true);
      expect(root(fixture).querySelectorAll('thead .badge').length).toBe(5);
      expect(text(fixture)).toContain('Slack notifications for Approval required: available later');
      expect(button(fixture, 'Save preferences').disabled).toBe(true);
      expect(button(fixture, 'Reset').disabled).toBe(true);
      expect(text(fixture)).toContain('Preferences are saved.');
    });

    it('enables saving and resetting once something changes', async () => {
      const fixture = setup('team-admin', { tab: 'preferences' });
      await untilPreferences(fixture);
      const box = checkbox(fixture, 'notifications-pref-budget_threshold');
      box.checked = false;
      box.dispatchEvent(new Event('change'));
      fixture.detectChanges();
      expect(text(fixture)).toContain('Unsaved changes');
      expect(button(fixture, 'Save preferences').disabled).toBe(false);

      button(fixture, 'Reset').click();
      fixture.detectChanges();
      expect(checkbox(fixture, 'notifications-pref-budget_threshold').checked).toBe(true);
      expect(button(fixture, 'Save preferences').disabled).toBe(true);
      expect(text(fixture)).toContain('Unsaved changes discarded.');
    });

    it('saves a change, says it is simulated and removes that kind from the inbox', async () => {
      const fixture = setup('team-admin', { tab: 'preferences' });
      await untilPreferences(fixture);
      const service = await unreadService(fixture);
      const api = TestBed.inject(SaioApi);
      const all = await allNotifications(api);
      const hidden = all.filter((n) => n.kind === 'approval_required');
      expect(hidden.length).toBeGreaterThan(0);

      const box = checkbox(fixture, 'notifications-pref-approval_required');
      box.checked = false;
      box.dispatchEvent(new Event('change'));
      fixture.detectChanges();
      button(fixture, 'Save preferences').click();
      await until(fixture, () => expect(text(fixture)).toContain('Preferences saved.'));
      expect(text(fixture)).toContain('Simulated. Only local mock data changed');
      expect(button(fixture, 'Save preferences').disabled).toBe(true);
      expect(checkbox(fixture, 'notifications-pref-approval_required').checked).toBe(false);
      await until(fixture, () => expect(service.count()).toBe(all.filter((n) => !n.read_at && n.kind !== 'approval_required').length));

      fixture.componentRef.setInput('tab', 'inbox');
      await until(fixture, () => expect(rows(fixture).length).toBe(all.length - hidden.length));
      expect(rows(fixture).some((r) => r.querySelector('.badge')?.textContent?.includes('Approval required'))).toBe(false);
    });
  });

  describe('roles', () => {
    it('shows a Viewer only the notifications of the projects they can read', async () => {
      const admin = setup('team-admin');
      await ready(admin);
      const adminCount = rows(admin).length;
      TestBed.resetTestingModule();

      const viewer = setup('team-viewer');
      await until(viewer, () => expect(text(viewer)).toContain('As Viewer you can read'));
      const api = TestBed.inject(SaioApi);
      const own: Notification[] = await allNotifications(api);
      expect(own.every((n) => n.project_id !== null)).toBe(true);
      expect(rows(viewer).length).toBe(own.length);
      expect(rows(viewer).length).toBeLessThan(adminCount);
      expect(text(viewer)).not.toContain('organization-level alerts');
      expect(root(viewer).querySelector('#notifications-project')?.textContent).not.toContain('Organization-level');
    });
  });
});

describe('notification helpers', () => {
  const at = (iso: string): Notification =>
    ({ id: iso, created_at: iso, read_at: null, kind: 'workflow_failed', project_id: null }) as Notification;

  it('describes a time relative to now in the given language', () => {
    const now = Date.parse('2026-10-09T12:00:00Z');
    expect(relativeTime('en', '2026-10-09T11:55:00Z', now)).toBe('5 minutes ago');
    expect(relativeTime('en', '2026-10-09T09:00:00Z', now)).toBe('3 hours ago');
    expect(relativeTime('en', '2026-10-06T12:00:00Z', now)).toBe('3 days ago');
    expect(relativeTime('en', '2026-10-08T12:00:00Z', now)).toBe('yesterday');
    expect(relativeTime('pt-BR', '2026-10-06T12:00:00Z', now)).toBe('há 3 dias');
  });

  it('groups a newest-first list by local calendar day', () => {
    const now = new Date(2026, 9, 9, 15, 0).getTime();
    const items = [at(new Date(2026, 9, 9, 8, 0).toISOString()), at(new Date(2026, 9, 9, 1, 0).toISOString()), at(new Date(2026, 9, 8, 22, 0).toISOString()), at(new Date(2026, 9, 1, 10, 0).toISOString())];
    const result = groupByDay(items, now);
    expect(result.map((g) => [g.label, g.items.length])).toEqual([
      ['today', 2],
      ['yesterday', 1],
      ['date', 1],
    ]);
  });

  it('sends each target kind to its area', () => {
    expect(targetLink({ kind: 'approval', id: 'ap-1', label: '' })).toEqual(['/approvals']);
    expect(targetLink({ kind: 'workflow_run', id: 'r-1', label: '' })).toEqual(['/workflows', 'r-1']);
    expect(targetLink({ kind: 'provider', id: 'p-1', label: '' })).toEqual(['/providers']);
    expect(targetLink({ kind: 'organization', id: 'o-1', label: '' })).toEqual(['/platform']);
  });
});
