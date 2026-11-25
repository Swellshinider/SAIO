import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { TaskForm } from './task-form';

function setup(scenario: ScenarioId, id?: string, projectId = 'p-solo'): ComponentFixture<TaskForm> {
  TestBed.configureTestingModule({
    imports: [TaskForm],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(TaskForm);
  fixture.componentRef.setInput('projectId', projectId);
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

afterEach(() => sessionStorage.clear());

describe('Task form', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading', 't-s-1');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error', 't-s-1');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found when editing an unknown task', async () => {
    const fixture = setup('solo', 'nope');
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
    expect((await TestBed.inject(SaioApi).listTasks('p-solo')).length).toBe(7);
  });

  it('creates the task in this project and opens it', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'Save')).toBeTruthy());
    expect(field(fixture, 'project')).toBeNull();
    expect(text(fixture)).toContain('Task changes are simulated');

    type(field(fixture, 'title'), '  Ship the beta  ');
    type(field(fixture, 'acceptance'), 'First\n\n  Second  \n');
    type(field(fixture, 'labels'), 'api, ,  ci ');
    field<HTMLSelectElement>(fixture, 'priority').value = 'high';
    field<HTMLSelectElement>(fixture, 'priority').dispatchEvent(new Event('change'));
    button(fixture, 'Save').click();

    await until(fixture, () => expect(TestBed.inject(Router).url).toMatch(/^\/projects\/p-solo\/tasks\?task=t-/));
    const created = (await TestBed.inject(SaioApi).listTasks('p-solo')).find((t) => t.title === 'Ship the beta');
    expect(created).toMatchObject({
      project_id: 'p-solo',
      source: 'saio',
      status: 'open',
      priority: 'high',
      acceptance_criteria: ['First', 'Second'],
      labels: ['api', 'ci'],
    });
  });

  it('prefills the form when editing a SAIO task, and saves the changes in this project', async () => {
    const fixture = setup('solo', 't-r-5', 'p-beacon');
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'title')?.value).toBe('Add rate limiting to the public API'));
    expect(root(fixture).querySelector('h1')?.textContent).toContain('Edit task');
    expect(field<HTMLTextAreaElement>(fixture, 'acceptance').value).toBe(
      'Limits apply per API key\nOver-limit calls return 429 with Retry-After',
    );
    expect(field<HTMLInputElement>(fixture, 'labels').value).toBe('api, security, reliability');
    expect(field<HTMLSelectElement>(fixture, 'priority').value).toBe('high');
    expect(field(fixture, 'project')).toBeNull();

    type(field(fixture, 'title'), 'Rate limit every endpoint');
    button(fixture, 'Save').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-beacon/tasks?task=t-r-5'));
    expect((await TestBed.inject(SaioApi).getTask('p-beacon', 't-r-5')).title).toBe('Rate limit every endpoint');
  });

  it('shows an external task read-only, with no Save', async () => {
    const fixture = setup('solo', 't-r-1', 'p-beacon');
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'title')?.value).toContain('Track refresh token'));
    expect(text(fixture)).toContain('Managed in GitHub');
    for (const id of ['title', 'description', 'acceptance', 'priority', 'labels']) {
      expect((field(fixture, id) as HTMLInputElement).disabled).toBe(true);
    }
    expect(button(fixture, 'Save')).toBeUndefined();
    expect(root(fixture).querySelector('a[href="/projects/p-beacon/tasks"]')).not.toBeNull();
  });
});
