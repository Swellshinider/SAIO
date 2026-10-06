import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Dashboard } from './dashboard';

function setup(scenario: ScenarioId): ComponentFixture<Dashboard> {
  TestBed.configureTestingModule({
    imports: [Dashboard],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Dashboard);
  fixture.detectChanges();
  return fixture;
}

/** Tile counts in order: pending approvals, active runs, runs needing attention, open tasks. */
const tileCounts = (f: ComponentFixture<unknown>) =>
  [...root(f).querySelectorAll('.tile__count')].map((c) => Number(c.textContent));

const reviewLinks = (f: ComponentFixture<unknown>) =>
  [...root(f).querySelectorAll('a.saio-button')].filter((a) => a.textContent?.trim() === 'Review');

afterEach(() => sessionStorage.clear());

describe('Dashboard page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(root(fixture).querySelector('.tiles')).toBeNull();
  });

  it('shows the empty state with a way to create a task', async () => {
    const fixture = setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain('Nothing to show yet'));
    expect(root(fixture).querySelector('a[href="/tasks/new"]')).not.toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('summarises approvals, runs and tasks with a simulation notice', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(root(fixture).querySelector('.tiles')).not.toBeNull());
    expect(tileCounts(fixture)).toEqual([3, 3, 0, 6]);
    expect(text(fixture)).toContain('simulated local mock data');
    expect(text(fixture)).toContain('Needs attention');
    expect(root(fixture).querySelectorAll('.bar').length).toBe(4);
  });

  it('lists the pending approvals with a review link for a user who can decide', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(root(fixture).querySelector('.tiles')).not.toBeNull());
    expect(tileCounts(fixture)[0]).toBeGreaterThan(0);
    expect(reviewLinks(fixture).length).toBeGreaterThan(0);
    expect(text(fixture)).not.toContain('View only');
  });

  it('shows approvals as view only for a role that cannot decide them', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(root(fixture).querySelector('.tiles')).not.toBeNull());
    expect(reviewLinks(fixture).length).toBe(0);
    expect(text(fixture)).toContain('View only');
    expect(text(fixture)).toContain('Your role cannot manage tasks');
  });
});
