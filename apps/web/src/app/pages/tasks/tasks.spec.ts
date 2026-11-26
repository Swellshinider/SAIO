import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { Task } from '../../core/models';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Tasks } from './tasks';

function setup(scenario: ScenarioId, task?: string, projectId = 'p-solo'): ComponentFixture<Tasks> {
  TestBed.configureTestingModule({
    imports: [Tasks],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Tasks);
  fixture.componentRef.setInput('projectId', projectId);
  if (task) fixture.componentRef.setInput('task', task);
  fixture.detectChanges();
  return fixture;
}

const cards = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('li.task')];
const card = (f: ComponentFixture<unknown>, title: string) =>
  cards(f).find((c) => c.querySelector('.task__title')?.textContent?.trim() === title) as HTMLElement;
const column = (f: ComponentFixture<unknown>, name: string) =>
  [...root(f).querySelectorAll<HTMLElement>('section.col')].find(
    (c) => c.querySelector('h2')?.textContent?.trim() === name,
  ) as HTMLElement;
const titlesIn = (f: ComponentFixture<unknown>, name: string) =>
  [...column(f, name).querySelectorAll('.task__title')].map((a) => a.textContent?.trim());
const control = <T extends HTMLElement>(parent: ParentNode, selector: string) =>
  parent.querySelector(selector) as T;

function choose(select: HTMLSelectElement, value: string): void {
  select.value = value;
  select.dispatchEvent(new Event('change'));
}

/** Drops the card with this title on the status column, as a drag would. */
async function dropOn(f: ComponentFixture<Tasks>, title: string, status: string): Promise<void> {
  const tasks = await TestBed.inject(SaioApi).listTasks('p-solo');
  const dragged = tasks.find((t) => t.title === title) as Task;
  const page = f.componentInstance as unknown as { drop(event: unknown): void };
  page.drop({ previousContainer: {}, container: { data: status }, item: { data: dragged } });
}

function startButton(c: HTMLElement): HTMLButtonElement {
  return c.querySelector('button.icon-button') as HTMLButtonElement;
}

afterEach(() => sessionStorage.clear());

describe('Tasks page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(cards(fixture).length).toBe(0);
  });

  it('shows the empty state', async () => {
    const fixture = setup('solo');
    const newProject = await TestBed.inject(SaioApi).createProject({
      name: 'Empty project',
      description: '',
      repository_path: 'C:/Projects/empty',
    });
    fixture.componentRef.setInput('projectId', newProject.id);
    await until(fixture, () => expect(text(fixture)).toContain('No tasks yet'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('groups tasks into the four status columns with their counts', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    expect([...root(fixture).querySelectorAll('section.col h2')].map((h) => h.textContent?.trim())).toEqual([
      'Open',
      'In progress',
      'Blocked',
      'Done',
    ]);
    expect(titlesIn(fixture, 'Open').length).toBe(2);
    expect(titlesIn(fixture, 'In progress').length).toBe(3);
    expect(titlesIn(fixture, 'Blocked')).toEqual(['Update the screenshots in the README']);
    expect(titlesIn(fixture, 'Done')).toEqual(['Write the contributor guide']);
    expect(column(fixture, 'In progress').querySelector('.mono')?.textContent).toContain('3');
    expect(root(fixture).querySelector('.notice')).toBeNull();
    expect(text(fixture)).toContain('Tasks shown: 7');
  });

  it('shows source, runs and labels with a scoped link to the task', async () => {
    const fixture = setup('solo', undefined, 'p-beacon');
    await until(fixture, () => expect(cards(fixture).length).toBeGreaterThan(0));

    const external = card(fixture, 'Track refresh token families on sessions');
    expect(external.textContent).toContain('GitHub');
    expect(external.textContent).toContain('#482');
    expect(external.querySelector('[role="img"]')?.getAttribute('aria-label')).toContain('Managed in GitHub');
    expect(external.textContent).toContain('Runs: 1');
    expect(external.textContent).toContain('Awaiting approval');
    expect(external.querySelector('a')?.getAttribute('href')).toBe('/projects/p-beacon/tasks?task=t-r-1');

    // Three labels: two shown, the rest collapse into "+1" with the hidden one named.
    const many = card(fixture, 'Add rate limiting to the public API');
    expect(many.querySelector('[aria-label^="and 1 more"]')?.textContent).toContain('+1');
    expect(many.querySelector('.task__meta')?.textContent).toContain('+1');
    expect(many.querySelector('select')).toBeNull();
  });

  it('filters by search text and by priority, and clears the filters', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    const clear = () => button(fixture, 'Clear filters');
    expect(clear().disabled).toBe(true);

    const search = control<HTMLInputElement>(root(fixture), 'input[type="search"]');
    search.value = 'RATE';
    search.dispatchEvent(new Event('input'));
    await until(fixture, () => expect(cards(fixture).length).toBe(1));
    expect(text(fixture)).toContain('Tasks shown: 1');
    expect(clear().disabled).toBe(false);

    clear().click();
    await until(fixture, () => expect(cards(fixture).length).toBe(7));

    const priority = [...root(fixture).querySelectorAll('select')].find((s) =>
      s.closest('label')?.textContent?.includes('Priority'),
    ) as HTMLSelectElement;
    choose(priority, 'low');
    await until(fixture, () => expect(cards(fixture).length).toBe(3));
  });

  it('says so when no task matches and offers to clear the filters', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    const search = control<HTMLInputElement>(root(fixture), 'input[type="search"]');
    search.value = 'zzz-nothing';
    search.dispatchEvent(new Event('input'));
    await until(fixture, () => expect(text(fixture)).toContain('No tasks match these filters'));
    expect(cards(fixture).length).toBe(0);

    root(fixture)
      .querySelectorAll('button')
      .forEach((b) => b.textContent?.includes('Clear filters') && !b.disabled && b.click());
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
  });

  it('shows an empty column as a drop zone', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    const priority = [...root(fixture).querySelectorAll('select')].find((s) =>
      s.closest('label')?.textContent?.includes('Priority'),
    ) as HTMLSelectElement;
    choose(priority, 'high');
    await until(fixture, () => expect(column(fixture, 'Done').textContent).toContain('No tasks'));
  });

  it('reloads the board when the project changes without retaining the previous tasks', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(text(fixture)).toContain('Set up the release workflow'));

    fixture.componentRef.setInput('projectId', 'p-beacon');
    await until(fixture, () => expect(text(fixture)).toContain('Improve the checkout flow'));
    expect(text(fixture)).not.toContain('Set up the release workflow');
  });

  it('moves a card by dropping it, reloads from the backend and announces it', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    const title = 'Handle empty responses in the CLI';
    expect(titlesIn(fixture, 'Open')).toContain(title);

    await dropOn(fixture, title, 'in_progress');
    await until(fixture, () => expect(titlesIn(fixture, 'In progress')).toContain(title));
    expect(titlesIn(fixture, 'Open')).not.toContain(title);
    expect(text(fixture)).toContain('Moved “Handle empty responses in the CLI” to In progress.');
    await until(fixture, () =>
      expect(document.querySelector('.cdk-live-announcer-element')?.textContent).toContain('Moved “Handle empty'),
    );
  });

  it('moves a card when it is dropped on another column', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    await dropOn(fixture, 'Set up the release workflow', 'in_progress');
    await until(fixture, () => expect(titlesIn(fixture, 'In progress')).toContain('Set up the release workflow'));
  });

  it('names the rule when a task that waits on others cannot start work', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBeGreaterThan(0));
    await dropOn(fixture, 'Update the screenshots in the README', 'in_progress');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"].alert')).not.toBeNull());
    expect(text(fixture)).toContain('waiting on unfinished tasks: 1');
    expect(text(fixture)).toContain('Reference: sim-');
    // The card snaps back: it is still where the backend says it is.
    expect(titlesIn(fixture, 'Blocked')).toContain('Update the screenshots in the README');
    expect(card(fixture, 'Update the screenshots in the README').textContent).toContain('Blocked by 1');
  });

  it('names the rule when a task with an active run cannot be completed', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBeGreaterThan(0));
    await dropOn(fixture, 'Adopt the new lint rule set', 'done');
    await until(fixture, () => expect(text(fixture)).toContain('workflow run that is still active'));
    expect(titlesIn(fixture, 'In progress')).toContain('Adopt the new lint rule set');
  });

  it('starts a workflow from a card and opens the new run', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    startButton(card(fixture, 'Set up the release workflow')).click();
    const router = TestBed.inject(Router);
    await until(fixture, () => expect(router.url).toMatch(/^\/projects\/p-solo\/workflows\/r-/));
  });

  it('shows why a workflow cannot start when the backend refuses', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBeGreaterThan(0));
    startButton(card(fixture, 'Add rate limiting to the public endpoints')).click();
    await until(fixture, () => expect(text(fixture)).toContain('workflow run that is still active'));
    expect(TestBed.inject(Router).url).not.toContain('/workflows/');
  });

  it('opens the form for a new task', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'New task').disabled).toBe(false));
    button(fixture, 'New task').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-solo/tasks/new'));
  });

  it('shows the task of the query parameter in a drawer and closes it with Escape', async () => {
    const fixture = setup('solo', 't-s-1');
    await until(fixture, () => expect(root(fixture).querySelector('saio-task-detail h2')?.textContent).toContain('Set up the release workflow'));
    const dialog = root(fixture).querySelector('[role="dialog"]') as HTMLElement;
    expect(dialog.getAttribute('aria-label')).toBe('Task details');
    dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-solo/tasks'));
  });

  it('shows one status column at a time on narrow screens, picked from the tab bar', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(7));
    const tabs = [...root(fixture).querySelectorAll<HTMLButtonElement>('.tabs button')];
    expect(tabs.map((t) => t.textContent?.replace(/\s+/g, ' ').trim())).toEqual([
      '2 Open',
      '3 In progress',
      '1 Blocked',
      '1 Done',
    ]);
    expect(column(fixture, 'Open').classList).toContain('col--active');
    tabs[2].click();
    await until(fixture, () => expect(column(fixture, 'Blocked').classList).toContain('col--active'));
    expect(column(fixture, 'Open').classList).not.toContain('col--active');
    expect(tabs[2].getAttribute('aria-pressed')).toBe('true');
  });
});
