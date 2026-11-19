import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { allAudit, button, provideMockApi, root, text, until } from '../../../testing/page';
import { Audit } from './audit';

interface Inputs {
  q?: string;
  project?: string;
  actor?: string;
  result?: string;
  run?: string;
  event?: string;
}

/** `prepare` runs before the first render, so a spy sees the first request. */
function setup(scenario: ScenarioId, inputs: Inputs = {}, prepare?: (api: SaioApi) => void): ComponentFixture<Audit> {
  TestBed.configureTestingModule({
    imports: [Audit],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Audit);
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  prepare?.(TestBed.inject(SaioApi));
  fixture.detectChanges();
  return fixture;
}

/** Makes the server answer with small pages, so paging shows up without hundreds of fixtures. */
function smallPages(size: number, calls: unknown[] = []): (api: SaioApi) => void {
  return (api) => {
    const real = api.listAuditEvents.bind(api);
    vi.spyOn(api, 'listAuditEvents').mockImplementation((query) => {
      calls.push(query);
      return real({ ...query, limit: size });
    });
  };
}

const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];
const drawer = (f: ComponentFixture<unknown>) => root(f).querySelector<HTMLElement>('[role="dialog"]');

afterEach(() => sessionStorage.clear());

describe('Audit page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(rows(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('The audit log could not be loaded');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows the empty state when nothing has been audited', async () => {
    const fixture = setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain('Nothing has been audited yet'));
    expect(root(fixture).querySelector('table')).toBeNull();
  });

  it('tells a Viewer they cannot read the log instead of showing an empty one', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(text(fixture)).toContain('You cannot read the audit log'));
    expect(root(fixture).querySelector('table')).toBeNull();
    expect(button(fixture, 'Try again')).toBeUndefined();
  });

  it('lists events newest first with actor, action, result and a notice that the log is append-only', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(text(fixture)).toContain('Append-only log');
    expect(text(fixture)).toContain('Everything on this page is simulated local mock data');
    expect(root(fixture).querySelectorAll('tbody button').length).toBe(0);

    const times = [...root(fixture).querySelectorAll('tbody time')].map((t) => t.getAttribute('datetime')!);
    expect(times).toEqual([...times].sort().reverse());

    const denied = rows(fixture).find((r) => r.textContent?.includes('tool.call'))!;
    expect(denied.textContent).toContain('explorer');
    expect(denied.textContent).toContain('Agent');
    expect(denied.textContent).toContain('Denied');
    expect(denied.querySelector('a')?.getAttribute('href')).toMatch(/^\/audit\?event=evt-/);
  });

  it('marks the current person as you', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(text(fixture)).toContain('Sam Solo');
    expect(root(fixture).querySelector('tbody .badge--neutral')?.textContent).toContain('you');
  });

  it('scopes a Developer to their own projects and says so', async () => {
    const admin = setup('team-admin');
    await until(admin, () => expect(rows(admin).length).toBeGreaterThan(0));
    const all = rows(admin).length;
    expect(text(admin)).toContain('provider.credential.updated');
    TestBed.resetTestingModule();

    const dev = setup('team-developer');
    await until(dev, () => expect(rows(dev).length).toBeGreaterThan(0));
    expect(rows(dev).length).toBeLessThan(all);
    expect(text(dev)).not.toContain('provider.credential.updated');
    expect(text(dev)).not.toContain('Cobalt Infra');
    expect(text(dev)).toContain('Showing events of your projects only');
  });

  it('filters by the query parameters and says how many events match', async () => {
    const fixture = setup('team-admin', { result: 'denied', actor: 'agent' });
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(rows(fixture).every((r) => r.textContent?.includes('Denied') && r.textContent.includes('Agent'))).toBe(true);
    expect(text(fixture)).toMatch(/\d+ events?/);
    expect(button(fixture, 'Clear filters').disabled).toBe(false);
  });

  it('searches by action and shows events of the organization with no project', async () => {
    const fixture = setup('team-admin', { q: 'credential', project: 'organization' });
    await until(fixture, () => expect(rows(fixture).length).toBe(1));
    expect(rows(fixture)[0].textContent).toContain('provider.credential.updated');
    expect(rows(fixture)[0].textContent).toContain('Organization');
  });

  it('offers to clear filters when nothing matches', async () => {
    const fixture = setup('team-admin', { q: 'no-such-event' });
    await until(fixture, () => expect(text(fixture)).toContain('No audit events match these filters'));
    expect(rows(fixture).length).toBe(0);

    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    button(fixture, 'Clear filters').click();
    expect(navigate).toHaveBeenCalledWith(['/audit'], {
      queryParams: { q: null, project: null, actor: null, result: null, run: null },
      queryParamsHandling: 'merge',
    });
  });

  it('opens an event when its row is clicked', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    const row = rows(fixture)[0];
    row.querySelector('td')!.click();
    expect(navigate).toHaveBeenCalledWith(['/audit'], {
      queryParams: { event: row.querySelector('a')!.getAttribute('href')!.split('event=')[1] },
      queryParamsHandling: 'merge',
    });
  });

  it('shows redacted values in the drawer without their content, and closes it with Escape', async () => {
    const fixture = setup('team-admin');
    const events = await allAudit(TestBed.inject(SaioApi));
    const event = events.find((e) => e.action === 'provider.credential.updated')!;
    fixture.componentRef.setInput('event', event.id);
    await until(fixture, () => expect(drawer(fixture)).not.toBeNull());

    const dialog = drawer(fixture)!;
    expect(dialog.getAttribute('aria-label')).toBe('Audit event');
    expect(dialog.textContent).toContain(event.id);
    expect(dialog.textContent).toContain('provider.manage');
    expect(dialog.textContent).toContain(event.correlation_id);
    expect(dialog.textContent?.match(/\[redacted\]/g)?.length).toBe(2);
    expect(dialog.textContent).toContain('Value redacted');
    expect(dialog.querySelectorAll('button').length).toBe(1);

    dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/audit'));
  });

  it('links the task and the run of an event from its drawer', async () => {
    const fixture = setup('team-admin');
    const events = await allAudit(TestBed.inject(SaioApi));
    const event = events.find((e) => e.action === 'approval.requested')!;
    fixture.componentRef.setInput('event', event.id);
    await until(fixture, () => expect(drawer(fixture)).not.toBeNull());

    const hrefs = [...drawer(fixture)!.querySelectorAll('a')].map((a) => a.getAttribute('href'));
    expect(hrefs).toContain(`/workflows/${event.workflow_run_id}`);
    expect(hrefs.some((h) => h?.startsWith('/tasks?task='))).toBe(true);
  });

  it('opens nothing for an event id that is not in the log', async () => {
    const fixture = setup('team-admin', { event: 'evt-9999' });
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(drawer(fixture)).toBeNull();
  });

  it('asks the server to filter and page, and never filters in the browser', async () => {
    const calls: unknown[] = [];
    const fixture = setup(
      'team-admin',
      { q: ' tool ', project: 'organization', actor: 'agent', result: 'denied', run: 'r-1' },
      smallPages(50, calls),
    );
    await until(fixture, () => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0]).toEqual({
      q: 'tool',
      project_id: 'organization',
      actor_kind: 'agent',
      result: 'denied',
      workflow_run_id: 'r-1',
      limit: 50,
    });

    // A value that is not a known actor kind or result is not sent.
    fixture.componentRef.setInput('actor', 'robot');
    fixture.componentRef.setInput('result', 'maybe');
    await until(fixture, () => expect(calls.length).toBeGreaterThan(1));
    expect(calls[calls.length - 1]).toEqual({ q: 'tool', project_id: 'organization', workflow_run_id: 'r-1', limit: 50 });
  });

  it('loads older events on demand until the log ends', async () => {
    const fixture = setup('team-admin', {}, smallPages(3));
    await until(fixture, () => expect(rows(fixture).length).toBe(3));
    expect(text(fixture)).toContain('Newest 3 events shown');

    const total = (await allAudit(TestBed.inject(SaioApi))).length;
    expect(total).toBeGreaterThan(3);
    while (rows(fixture).length < total) {
      const shown = rows(fixture).length;
      button(fixture, 'Load older events').click();
      await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(shown));
    }
    expect(button(fixture, 'Load older events')).toBeUndefined();
    expect(text(fixture)).toMatch(new RegExp(`${total} events`));

    const ids = rows(fixture).map((r) => r.querySelector('a')!.getAttribute('href'));
    expect(new Set(ids).size).toBe(total);
  });

  it('starts over from the newest page when a filter changes', async () => {
    const fixture = setup('team-admin', {}, smallPages(3));
    await until(fixture, () => expect(rows(fixture).length).toBe(3));
    button(fixture, 'Load older events').click();
    await until(fixture, () => expect(rows(fixture).length).toBe(6));

    fixture.componentRef.setInput('result', 'denied');
    await until(fixture, () => expect(rows(fixture).length).toBeLessThanOrEqual(3));
    expect(rows(fixture).every((r) => r.textContent?.includes('Denied'))).toBe(true);
  });

  it('opens an event that is on an older page than the ones loaded', async () => {
    const fixture = setup('team-admin', {}, smallPages(3));
    await until(fixture, () => expect(rows(fixture).length).toBe(3));
    const oldest = (await allAudit(TestBed.inject(SaioApi))).at(-1)!;

    fixture.componentRef.setInput('event', oldest.id);
    await until(fixture, () => expect(drawer(fixture)).not.toBeNull());
    expect(drawer(fixture)!.textContent).toContain(oldest.id);
  });

  it('keeps the api boundary as the only data source', () => {
    setup('solo');
    expect(TestBed.inject(SaioApi).simulation).not.toBeNull();
  });
});
