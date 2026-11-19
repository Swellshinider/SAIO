import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { ApiError } from '../../../core/models';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { ProjectForm } from './project-form';

function setup(scenario: ScenarioId, prepare?: (api: SaioApi) => void): ComponentFixture<ProjectForm> {
  TestBed.configureTestingModule({
    imports: [ProjectForm],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  prepare?.(TestBed.inject(SaioApi));
  const fixture = TestBed.createComponent(ProjectForm);
  fixture.detectChanges();
  return fixture;
}

const field = <T extends HTMLElement>(f: ComponentFixture<unknown>, id: string) =>
  root(f).querySelector(`#project-${id}`) as T;

function type(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('input'));
}

afterEach(() => sessionStorage.clear());

describe('Project form', () => {
  it('shows the loading state while data is pending', async () => {
    // The mock never delays the session, so the pending request is simulated here.
    const fixture = setup('team-admin', (api) => vi.spyOn(api, 'getSession').mockReturnValue(new Promise(() => undefined)));
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(field(fixture, 'name')).toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const failure: ApiError = { code: 'INTERNAL_ERROR', correlation_id: 'sim-session', retryable: true };
    const fixture = setup('team-admin', (api) => vi.spyOn(api, 'getSession').mockRejectedValue(failure));
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-session');
    expect(button(fixture, 'Try again')).toBeTruthy();
    expect(field(fixture, 'name')).toBeNull();
  });

  it('requires a name and does not create without one', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(button(fixture, 'Create project')).toBeTruthy());
    expect(text(fixture)).toContain('Everything on this page is local mock data');
    expect(root(fixture).querySelector('#project-name-error')).toBeNull();

    type(field(fixture, 'name'), '   ');
    button(fixture, 'Create project').click();
    await until(fixture, () =>
      expect(root(fixture).querySelector('#project-name-error')?.getAttribute('role')).toBe('alert'),
    );
    expect(text(fixture)).toContain('Enter a project name.');
    expect(field(fixture, 'name').getAttribute('aria-invalid')).toBe('true');
    expect(field(fixture, 'name').getAttribute('aria-describedby')).toContain('project-name-error');
    expect(TestBed.inject(Router).url).toBe('/');
    expect((await TestBed.inject(SaioApi).listProjects()).length).toBe(3);

    type(field(fixture, 'name'), 'Delta');
    await until(fixture, () => expect(root(fixture).querySelector('#project-name-error')).toBeNull());
  });

  it('creates the project, announces the simulation and opens the new project', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(button(fixture, 'Create project')).toBeTruthy());

    type(field(fixture, 'name'), '  Delta Service  ');
    type(field(fixture, 'description'), '  Billing backend.  ');
    button(fixture, 'Create project').click();

    await until(fixture, () => expect(TestBed.inject(Router).url).toMatch(/^\/projects\/p-/));
    const created = (await TestBed.inject(SaioApi).listProjects()).find((p) => p.name === 'Delta Service');
    expect(created).toMatchObject({ description: 'Billing backend.', repository_ids: [] });
    expect(TestBed.inject(Router).url).toBe(`/projects/${created?.id}`);
    await until(fixture, () =>
      expect(document.querySelector('.cdk-live-announcer-element')?.textContent).toContain('Simulated project creation'),
    );
  });

  it('cannot create for a role that cannot manage projects, and says why', async () => {
    const fixture = setup('team-developer');
    await until(fixture, () => expect(text(fixture)).toContain('Restricted: Only Owners and Admins can create projects.'));
    expect(button(fixture, 'Create project')).toBeUndefined();
    expect(field<HTMLInputElement>(fixture, 'name').disabled).toBe(true);
    expect(field<HTMLTextAreaElement>(fixture, 'description').disabled).toBe(true);
    expect(root(fixture).querySelector('a[href="/projects"]')).not.toBeNull();
  });

  it('shows the translated refusal when the backend denies the creation', async () => {
    const fixture = setup('team-admin');
    const denied: ApiError = { code: 'PERMISSION_DENIED', correlation_id: 'sim-denied', retryable: false };
    vi.spyOn(TestBed.inject(SaioApi), 'createProject').mockRejectedValue(denied);
    await until(fixture, () => expect(button(fixture, 'Create project')).toBeTruthy());

    type(field(fixture, 'name'), 'Delta');
    button(fixture, 'Create project').click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"].alert')).not.toBeNull());
    expect(text(fixture)).toContain('You are not allowed to do this.');
    expect(text(fixture)).toContain('Reference: sim-denied');
    expect(TestBed.inject(Router).url).toBe('/');
  });

  it('shows progress while saving, so a pending save is not mistaken for a frozen form', async () => {
    const fixture = setup('team-admin');
    vi.spyOn(TestBed.inject(SaioApi), 'createProject').mockReturnValue(new Promise(() => undefined));
    await until(fixture, () => expect(button(fixture, 'Create project')).toBeTruthy());
    type(field(fixture, 'name'), 'Delta');
    button(fixture, 'Create project').click();
    await until(fixture, () => expect(button(fixture, 'Saving…')).toBeTruthy());
    expect(button(fixture, 'Saving…').disabled).toBe(true);
    expect(button(fixture, 'Saving…').getAttribute('aria-busy')).toBe('true');
  });
});
