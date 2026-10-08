import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Artifacts } from './artifacts';

function setup(scenario: ScenarioId, inputs: { project?: string; schema?: string; run?: string } = {}): ComponentFixture<Artifacts> {
  TestBed.configureTestingModule({
    imports: [Artifacts],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Artifacts);
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  fixture.detectChanges();
  return fixture;
}

const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];

afterEach(() => sessionStorage.clear());

describe('Artifacts page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(rows(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Artifacts could not be loaded');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows the empty state when no run produced an artifact', async () => {
    const fixture = setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain('No artifacts yet'));
    expect(root(fixture).querySelector('table')).toBeNull();
  });

  it('lists artifact versions with schema, version, task, run, role and a short hash', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    expect(text(fixture)).toContain('Everything on this page is simulated local mock data');

    const plan = rows(fixture).find((r) => r.textContent?.includes('implementation_plan.v1') && r.textContent.includes('r-9'))!;
    expect(plan.textContent).toContain('2 versions');
    expect(plan.textContent).toContain('planner');
    expect(plan.querySelector('code')?.textContent).toMatch(/^sha256:[0-9a-f]{8}$/);
    expect(plan.querySelector('code')?.getAttribute('title')).toMatch(/^sha256:/);
    expect(plan.querySelector('a')?.getAttribute('href')).toMatch(/^\/artifacts\/art-/);
  });

  it('filters by the query parameters and says how many versions match', async () => {
    const fixture = setup('team-admin', { run: 'r-9', schema: 'implementation_plan.v1' });
    await until(fixture, () => expect(rows(fixture).length).toBe(2));
    expect(rows(fixture).every((r) => r.textContent?.includes('r-9'))).toBe(true);
    expect(text(fixture)).toContain('2 artifact versions');
    expect(button(fixture, 'Clear filters').disabled).toBe(false);
  });

  it('offers to clear filters when nothing matches', async () => {
    const fixture = setup('team-admin', { run: 'nope' });
    await until(fixture, () => expect(text(fixture)).toContain('No artifacts match these filters'));
    expect(rows(fixture).length).toBe(0);

    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    button(fixture, 'Clear filters').click();
    expect(navigate).toHaveBeenCalledWith(['/artifacts'], { queryParams: { project: null, schema: null, run: null } });
  });

  it('opens a version when its row is clicked', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    const row = rows(fixture)[0];
    row.querySelector('td')!.click();
    expect(navigate).toHaveBeenCalledWith(['/artifacts', row.querySelector('a')!.getAttribute('href')!.split('/').pop()]);
  });

  it('shows a Viewer only the artifacts of their own projects', async () => {
    const admin = setup('team-admin');
    await until(admin, () => expect(rows(admin).length).toBeGreaterThan(0));
    const all = rows(admin).length;
    TestBed.resetTestingModule();

    const viewer = setup('team-viewer');
    await until(viewer, () => expect(root(viewer).querySelector('table, .state')).not.toBeNull());
    expect(rows(viewer).length).toBeLessThan(all);
  });

  it('keeps the api boundary as the only data source', () => {
    setup('solo');
    expect(TestBed.inject(SaioApi).simulation).not.toBeNull();
  });
});
