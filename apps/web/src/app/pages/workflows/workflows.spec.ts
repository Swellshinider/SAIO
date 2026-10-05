import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Workflows } from './workflows';

function setup(scenario: ScenarioId): ComponentFixture<Workflows> {
  TestBed.configureTestingModule({
    imports: [Workflows],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Workflows);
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

  it('shows the empty state', async () => {
    const fixture = setup('empty');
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
    expect(hrefs).toContain('/workflows/r-s3');
  });

  it('lists every run to an admin and only readable projects to a reviewer', async () => {
    const admin = setup('team-admin');
    await until(admin, () => expect(cards(admin).length).toBe(11));
    TestBed.resetTestingModule();
    const reviewer = setup('team-reviewer');
    await until(reviewer, () => expect(cards(reviewer).length).toBe(5));
    expect(text(reviewer)).not.toContain('Beacon Web');
  });
});
