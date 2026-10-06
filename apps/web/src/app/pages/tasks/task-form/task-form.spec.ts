import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { TaskForm } from './task-form';

function setup(scenario: ScenarioId, id?: string): ComponentFixture<TaskForm> {
  TestBed.configureTestingModule({
    imports: [TaskForm],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(TaskForm);
  if (id) fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

const field = <T extends HTMLElement>(f: ComponentFixture<unknown>, id: string) =>
  root(f).querySelector(`#task-${id}`) as T;

function type(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('input'));
}

const projectNames = (f: ComponentFixture<unknown>) =>
  [...field<HTMLSelectElement>(f, 'project').options].map((o) => o.textContent?.trim());

afterEach(() => sessionStorage.clear());

describe('Task form', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found when editing an unknown task', async () => {
    const fixture = setup('team-admin', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This item was not found'));
    expect(field(fixture, 'title')).toBeNull();
  });

  it('requires a title and does not save without one', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'Save')).toBeTruthy());
    expect(root(fixture).querySelector('#task-title-error')).toBeNull();

    type(field(fixture, 'title'), '   ');
    button(fixture, 'Save').click();
    await until(fixture, () => expect(root(fixture).querySelector('#task-title-error')?.getAttribute('role')).toBe('alert'));
    expect(text(fixture)).toContain('Title is required');
    expect(field(fixture, 'title').getAttribute('aria-invalid')).toBe('true');
    expect(TestBed.inject(Router).url).toBe('/');
    expect((await TestBed.inject(SaioApi).listTasks()).length).toBe(7);
  });

  it('preselects the only project, creates the task and opens it', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(field<HTMLSelectElement>(fixture, 'project')?.value).toBe('p-solo'));
    expect(text(fixture)).toContain('Task changes are simulated');

    type(field(fixture, 'title'), '  Ship the beta  ');
    type(field(fixture, 'acceptance'), 'First\n\n  Second  \n');
    type(field(fixture, 'labels'), 'api, ,  ci ');
    field<HTMLSelectElement>(fixture, 'priority').value = 'high';
    field<HTMLSelectElement>(fixture, 'priority').dispatchEvent(new Event('change'));
    button(fixture, 'Save').click();

    await until(fixture, () => expect(TestBed.inject(Router).url).toMatch(/^\/tasks\?task=t-/));
    const created = (await TestBed.inject(SaioApi).listTasks()).find((t) => t.title === 'Ship the beta');
    expect(created).toMatchObject({
      project_id: 'p-solo',
      source: 'saio',
      status: 'open',
      priority: 'high',
      acceptance_criteria: ['First', 'Second'],
      labels: ['api', 'ci'],
    });
  });

  it('lists only the projects the actor can manage when creating', async () => {
    const admin = setup('team-admin');
    await until(admin, () => expect(projectNames(admin)).toEqual(['Atlas API', 'Beacon Web', 'Cobalt Infra']));
    TestBed.resetTestingModule();
    const developer = setup('team-developer');
    await until(developer, () => expect(projectNames(developer)).toEqual(['Atlas API', 'Beacon Web']));
  });

  it('cannot save for a role that cannot manage tasks, and says why', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(text(fixture)).toContain('The backend enforces this'));
    expect(button(fixture, 'Save')).toBeUndefined();
    expect(field<HTMLInputElement>(fixture, 'title').disabled).toBe(true);
    expect(projectNames(fixture)).toEqual([]);
  });

  it('prefills the form when editing a SAIO task, keeps its project fixed and saves the changes', async () => {
    const fixture = setup('team-admin', 't-r-5');
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'title')?.value).toBe('Add rate limiting to the public API'));
    expect(root(fixture).querySelector('h1')?.textContent).toContain('Edit task');
    expect(field<HTMLTextAreaElement>(fixture, 'acceptance').value).toBe(
      'Limits apply per API key\nOver-limit calls return 429 with Retry-After',
    );
    expect(field<HTMLInputElement>(fixture, 'labels').value).toBe('api, security, reliability');
    expect(field<HTMLSelectElement>(fixture, 'priority').value).toBe('high');
    expect(field<HTMLSelectElement>(fixture, 'project').disabled).toBe(true);
    expect(projectNames(fixture)).toEqual(['Atlas API']);

    type(field(fixture, 'title'), 'Rate limit every endpoint');
    button(fixture, 'Save').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/tasks?task=t-r-5'));
    expect((await TestBed.inject(SaioApi).getTask('t-r-5')).title).toBe('Rate limit every endpoint');
  });

  it('shows an external task read-only, with no Save', async () => {
    const fixture = setup('team-admin', 't-r-1');
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'title')?.value).toContain('Track refresh token'));
    expect(text(fixture)).toContain('Managed in GitHub');
    for (const id of ['project', 'title', 'description', 'acceptance', 'priority', 'labels']) {
      expect((field(fixture, id) as HTMLInputElement).disabled).toBe(true);
    }
    expect(button(fixture, 'Save')).toBeUndefined();
    expect(root(fixture).querySelector('a[href="/tasks"]')).not.toBeNull();
  });
});
