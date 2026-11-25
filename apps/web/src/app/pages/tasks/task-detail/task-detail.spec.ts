import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { TaskDetail } from './task-detail';

function setup(scenario: ScenarioId, id: string, projectId = 'p-solo'): ComponentFixture<TaskDetail> {
  TestBed.configureTestingModule({
    imports: [TaskDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(TaskDetail);
  fixture.componentRef.setInput('projectId', projectId);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

const link = (f: ComponentFixture<unknown>, href: string) => root(f).querySelector(`a[href="${href}"]`);
const moveSelect = (f: ComponentFixture<unknown>) =>
  root(f).querySelector('.actions select') as HTMLSelectElement;

function choose(select: HTMLSelectElement, value: string): void {
  select.value = value;
  select.dispatchEvent(new Event('change'));
}

afterEach(() => sessionStorage.clear());

describe('Task detail', () => {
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

  it('shows not found for an unknown task, with a way to close', async () => {
    const fixture = setup('solo', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This item was not found'));
    expect(button(fixture, 'Try again')).toBeUndefined();
    const closed = vi.fn();
    fixture.componentInstance.closed.subscribe(closed);
    button(fixture, 'Close').click();
    expect(closed).toHaveBeenCalled();
  });

  it('renders an external task with its source, relationships and runs, and offers Sync but not Edit', async () => {
    const fixture = setup('solo', 't-r-1', 'p-beacon');
    await until(fixture, () => expect(root(fixture).querySelector('h2')?.textContent).toContain('Track refresh token families'));
    const content = text(fixture);
    expect(content).toContain('In progress');
    expect(content).toContain('High priority');
    expect(content).toContain('GitHub');
    expect(content).toContain('#482');
    expect(content).toContain('A reused refresh token revokes its whole family');
    expect(content).toContain('Fields from GitHub are read-only in SAIO');

    // A related task links back to the board with its status.
    const related = link(fixture, '/projects/p-beacon/tasks?task=t-r-5');
    expect(related?.textContent).toContain('Add rate limiting to the public API');
    expect(related?.parentElement?.textContent).toContain('In progress');

    // The source link is opened safely.
    const external = link(fixture, 'https://github.example.test/dev/beacon/issues/482');
    expect(external?.getAttribute('target')).toBe('_blank');
    expect(external?.getAttribute('rel')).toBe('noopener noreferrer');

    expect(link(fixture, '/projects/p-beacon/workflows/r-1')?.textContent).toContain('Workflow run r-1');
    expect(button(fixture, 'Sync from source')).toBeTruthy();
    expect(root(fixture).querySelector('a[href$="/edit"]')).toBeNull();
  });

  it('offers Edit but not Sync for a task created in SAIO, and says when it has no runs', async () => {
    const fixture = setup('solo', 't-s-3');
    await until(fixture, () => expect(text(fixture)).toContain('Update the screenshots in the README'));
    expect(link(fixture, '/projects/p-solo/tasks/t-s-3/edit')).not.toBeNull();
    expect(button(fixture, 'Sync from source')).toBeUndefined();
    expect(text(fixture)).toContain('Created in SAIO');
    expect(text(fixture)).toContain('No runs yet');
    // The dependency on an open task shows its title and status.
    expect(link(fixture, '/projects/p-solo/tasks?task=t-s-1')?.parentElement?.textContent).toContain('Open');
  });

  it('syncs an external task and labels the result as a simulation', async () => {
    const fixture = setup('solo', 't-r-1', 'p-beacon');
    await until(fixture, () => expect(button(fixture, 'Sync from source')).toBeTruthy());
    const changed = vi.fn();
    fixture.componentInstance.changed.subscribe(changed);
    button(fixture, 'Sync from source').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated sync'));
    expect(changed).toHaveBeenCalled();
  });

  it('changes the status from the Move to select and labels the result as a simulation', async () => {
    const fixture = setup('solo', 't-s-2');
    await until(fixture, () => expect(moveSelect(fixture)).toBeTruthy());
    const changed = vi.fn();
    fixture.componentInstance.changed.subscribe(changed);
    choose(moveSelect(fixture), 'done');
    await until(fixture, () => expect(text(fixture)).toContain('Simulated status change'));
    expect(root(fixture).querySelector('header .badge')?.textContent).toContain('Done');
    expect(changed).toHaveBeenCalled();
  });

  it('names the rule when the backend refuses a status change', async () => {
    const fixture = setup('solo', 't-r-s1');
    await until(fixture, () => expect(moveSelect(fixture)).toBeTruthy());
    choose(moveSelect(fixture), 'done');
    await until(fixture, () => expect(text(fixture)).toContain('workflow run that is still active'));
    expect(text(fixture)).toContain('Reference: sim-');
  });

  it('starts a workflow and opens the new run', async () => {
    const fixture = setup('solo', 't-s-1');
    await until(fixture, () => expect(button(fixture, 'Start workflow')).toBeTruthy());
    button(fixture, 'Start workflow').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toMatch(/^\/projects\/p-solo\/workflows\/r-/));
  });

  it('loads the next task when the project and task id change', async () => {
    const fixture = setup('solo', 't-r-1', 'p-beacon');
    await until(fixture, () => expect(root(fixture).querySelector('h2')?.textContent).toContain('Track refresh token'));
    fixture.componentRef.setInput('projectId', 'p-solo');
    fixture.componentRef.setInput('id', 't-s-1');
    await until(fixture, () => expect(root(fixture).querySelector('h2')?.textContent).toContain('Set up the release workflow'));
  });
});
