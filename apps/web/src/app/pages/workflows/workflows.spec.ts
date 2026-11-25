import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Workflows } from './workflows';

function setup(scenario: ScenarioId, projectId = 'p-solo'): ComponentFixture<Workflows> {
  TestBed.configureTestingModule({
    imports: [Workflows],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Workflows);
  fixture.componentRef.setInput('projectId', projectId);
  fixture.detectChanges();
  return fixture;
}

const cards = (f: ComponentFixture<unknown>) => root(f).querySelectorAll('article');

afterEach(() => sessionStorage.clear());

describe('Workflows page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(cards(fixture).length).toBe(0);
  });

  it('shows the empty state for a new project', async () => {
    const fixture = setup('solo');
    const project = await TestBed.inject(SaioApi).createProject({
      name: 'New project', description: '', repository_path: 'C:/Projects/new',
    });
    fixture.componentRef.setInput('projectId', project.id);
    await until(fixture, () => expect(text(fixture)).toContain('No workflow runs'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('groups runs into active and finished, with a link to each run', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    expect(text(fixture)).toContain('Active runs: 3');
    const finished = root(fixture).querySelector('[aria-labelledby="finished-heading"]');
    expect(finished?.querySelectorAll('article').length).toBe(1);
    expect(finished?.textContent).toContain('Completed');
    const hrefs = [...root(fixture).querySelectorAll('article a')].map((a) => a.getAttribute('href'));
    expect(hrefs).toContain('/projects/p-solo/workflows/r-s3');
  });

  it('loads only the visible project when the project input changes', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    const api = TestBed.inject(SaioApi);
    const list = vi.spyOn(api, 'listWorkflowRuns');
    fixture.componentRef.setInput('projectId', 'p-beacon');
    await until(fixture, () => expect(list).toHaveBeenCalledWith('p-beacon'));
    expect(root(fixture).querySelector('a[href*="/projects/p-solo/"]')).toBeNull();
  });
});
