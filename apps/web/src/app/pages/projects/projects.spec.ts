import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Projects } from './projects';

function setup(scenario: ScenarioId, prepare?: (api: SaioApi) => void): ComponentFixture<Projects> {
  TestBed.configureTestingModule({
    imports: [Projects],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  prepare?.(TestBed.inject(SaioApi));
  const fixture = TestBed.createComponent(Projects);
  fixture.detectChanges();
  return fixture;
}

const cards = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('article.card')];
const names = (f: ComponentFixture<unknown>) => cards(f).map((c) => c.querySelector('h2')?.textContent?.trim());
const card = (f: ComponentFixture<unknown>, name: string) =>
  cards(f).find((c) => c.querySelector('h2')?.textContent?.trim() === name) as HTMLElement;
const search = (f: ComponentFixture<unknown>) => root(f).querySelector('input[type="search"]') as HTMLInputElement;
const newProject = (f: ComponentFixture<unknown>) =>
  [...root(f).querySelectorAll<HTMLElement>('a, button')].find((e) => e.textContent?.includes('New project'));

function type(el: HTMLInputElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('input'));
}

afterEach(() => sessionStorage.clear());

describe('Projects page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(cards(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Projects could not be loaded');
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows the empty state, with a way to start for a manager', async () => {
    const fixture = setup('team-admin', (api) => vi.spyOn(api, 'listProjects').mockResolvedValue([]));
    await until(fixture, () => expect(text(fixture)).toContain('No projects yet'));
    expect(text(fixture)).toContain('Create your first project');
    expect(newProject(fixture)?.getAttribute('href')).toBe('/projects/new');
    expect(root(fixture).querySelector('input[type="search"]')).toBeNull();
  });

  it('says so in the empty state when the role cannot create projects', async () => {
    const fixture = setup('team-viewer', (api) => vi.spyOn(api, 'listProjects').mockResolvedValue([]));
    await until(fixture, () => expect(text(fixture)).toContain('No projects yet'));
    expect(text(fixture)).toContain('You are not a member of any project yet');
    expect((newProject(fixture) as HTMLButtonElement).disabled).toBe(true);
  });

  it('lists every project to an Admin with repository count, role badge and task link', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(3));
    expect(names(fixture)).toEqual(['Atlas API', 'Beacon Web', 'Cobalt Infra']);
    expect(text(fixture)).toContain('3 projects');
    expect(text(fixture)).toContain('Everything on this page is local mock data');

    const atlas = card(fixture, 'Atlas API');
    expect(atlas.textContent).toContain('Public REST API.');
    expect(atlas.textContent).toContain('2 repositories');
    expect(atlas.textContent).toContain('My role: Admin');
    expect(atlas.querySelector('h2 a')?.getAttribute('href')).toBe('/projects/p-atlas');
    const tasks = atlas.querySelector('.card__foot a') as HTMLAnchorElement;
    expect(tasks.getAttribute('href')).toBe('/tasks');
    expect(tasks.getAttribute('aria-label')).toBe('View tasks for Atlas API');
    expect(card(fixture, 'Beacon Web').textContent).toContain('1 repository');

    expect(newProject(fixture)?.getAttribute('href')).toBe('/projects/new');
    expect(text(fixture)).not.toContain('Restricted');
  });

  it('shows a Viewer only their projects, with the role and a disabled New project that says why', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(cards(fixture).length).toBe(2));
    expect(names(fixture)).toEqual(['Atlas API', 'Beacon Web']);
    expect(card(fixture, 'Atlas API').textContent).toContain('My role: Viewer');
    const create = newProject(fixture) as HTMLButtonElement;
    expect(create.disabled).toBe(true);
    expect(create.getAttribute('aria-describedby')).toBe('projects-restricted');
    expect(text(fixture)).toContain('Restricted: Only Owners and Admins can create projects.');
  });

  it('shows a solo Owner their one project and an enabled New project', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(cards(fixture).length).toBe(1));
    expect(text(fixture)).toContain('1 project');
    expect(card(fixture, 'Side project').textContent).toContain('My role: Owner');
    expect(newProject(fixture)?.getAttribute('href')).toBe('/projects/new');
  });

  it('filters by name or description and reports the matches', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(3));

    type(search(fixture), '  cobalt ');
    await until(fixture, () => expect(names(fixture)).toEqual(['Cobalt Infra']));
    expect(text(fixture)).toContain('1 of 3 projects match “cobalt”');

    type(search(fixture), 'web app');
    await until(fixture, () => expect(names(fixture)).toEqual(['Beacon Web']));
  });

  it('says so when nothing matches and clears the search from the button', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(3));

    type(search(fixture), 'zzz');
    await until(fixture, () => expect(text(fixture)).toContain('No projects match “zzz”'));
    expect(cards(fixture).length).toBe(0);
    expect(text(fixture)).toContain('0 of 3 projects match “zzz”');

    button(fixture, 'Clear search').click();
    await until(fixture, () => expect(cards(fixture).length).toBe(3));
    expect(search(fixture).value).toBe('');
    expect(document.activeElement).toBe(search(fixture));
  });
});
