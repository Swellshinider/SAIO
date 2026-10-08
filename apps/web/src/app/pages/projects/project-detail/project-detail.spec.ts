import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { ApiError } from '../../../core/models';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { ProjectDetail } from './project-detail';

function setup(scenario: ScenarioId, id = 'p-atlas'): ComponentFixture<ProjectDetail> {
  TestBed.configureTestingModule({
    imports: [ProjectDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(ProjectDetail);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

const rows = (f: ComponentFixture<unknown>, section: string) =>
  [...root(f).querySelectorAll<HTMLElement>(`section[aria-labelledby="${section}"] tbody tr`)];
const memberRow = (f: ComponentFixture<unknown>, name: string) =>
  rows(f, 'project-members').find((r) => r.querySelector('th')?.textContent?.includes(name)) as HTMLElement;
const grant = (f: ComponentFixture<unknown>, name: string) =>
  memberRow(f, name).querySelector('[role="switch"]') as HTMLButtonElement;

afterEach(() => sessionStorage.clear());

describe('Project detail', () => {
  it('links to the audit log of the project, but only for someone who may read it', async () => {
    const admin = setup('team-admin');
    await until(admin, () => expect(root(admin).querySelector('h1')).not.toBeNull());
    expect(root(admin).querySelector('a[href="/audit?project=p-atlas"]')).not.toBeNull();
    TestBed.resetTestingModule();

    const viewer = setup('team-viewer');
    await until(viewer, () => expect(root(viewer).querySelector('h1')).not.toBeNull());
    expect(root(viewer).querySelector('a[href^="/audit"]')).toBeNull();
  });

  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(root(fixture).querySelector('h1')).toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found for a project the actor does not belong to', async () => {
    const fixture = setup('team-viewer', 'p-cobalt');
    await until(fixture, () => expect(text(fixture)).toContain('This project could not be found'));
    expect(root(fixture).querySelector('h1')?.textContent).toContain('Project not found');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(root(fixture).querySelectorAll('a[href="/projects"]').length).toBe(2);
    expect(root(fixture).querySelector('table')).toBeNull();
  });

  it('shows the header, the repositories and the members', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(root(fixture).querySelector('h1')?.textContent).toContain('Atlas API'));
    expect(text(fixture)).toContain('Public REST API.');
    expect(text(fixture)).toContain('My role: Admin');
    expect(text(fixture)).toContain('Created Sep 1, 2026 UTC');
    expect(root(fixture).querySelector('a[href="/projects"]')?.textContent).toContain('All projects');
    expect(root(fixture).querySelector('.meta a[href="/tasks"]')?.textContent).toContain('View tasks');
    expect(text(fixture)).toContain('Everything on this page is local mock data');

    const repos = rows(fixture, 'project-repositories');
    expect(repos.length).toBe(2);
    expect(repos[0].querySelector('th')?.textContent?.trim()).toBe('atlas-api');
    expect(repos[0].querySelector('.table__url')?.textContent?.trim()).toBe('https://git.example.test/acme/atlas-api');
    expect(repos[0].textContent).toContain('main');
    expect(text(fixture)).toContain('2 repositories');

    expect(rows(fixture, 'project-members').map((r) => r.querySelector('th .who')?.textContent?.trim())).toEqual([
      'Olivia Owner',
      'Adam Admin (you)',
      'Dana Developer',
      'Jun Developer',
      'Rita Reviewer',
      'Victor Viewer',
    ]);
    expect(text(fixture)).toContain('6 members');
    expect(memberRow(fixture, 'Adam Admin').textContent).toContain('(you)');
    expect(memberRow(fixture, 'Rita Reviewer').textContent).toContain('Reviewer');
    expect(memberRow(fixture, 'Rita Reviewer').textContent).toContain('No');
    expect(memberRow(fixture, 'Adam Admin').textContent).toContain('Always');
  });

  it('says so when a project has no repositories', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(text(fixture)).toContain('Atlas API'));
    vi.spyOn(TestBed.inject(SaioApi), 'listRepositories').mockResolvedValue([]);
    fixture.componentRef.setInput('id', 'p-beacon');
    await until(fixture, () => expect(text(fixture)).toContain('No repositories are linked to this project yet.'));
    expect(text(fixture)).toContain('0 repositories');
  });

  it('lets an Admin change the grant of Developers, but locks the Owner row', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(grant(fixture, 'Dana Developer')).toBeTruthy());
    expect(grant(fixture, 'Dana Developer').disabled).toBe(false);
    expect(grant(fixture, 'Dana Developer').getAttribute('aria-checked')).toBe('true');
    expect(grant(fixture, 'Jun Developer').getAttribute('aria-checked')).toBe('false');
    expect(grant(fixture, 'Jun Developer').getAttribute('aria-label')).toBe('Can approve: Jun Developer');
    expect(text(fixture)).not.toContain('Restricted');

    const owner = grant(fixture, 'Olivia Owner');
    expect(owner.disabled).toBe(true);
    expect(owner.getAttribute('aria-checked')).toBe('true');
    expect(memberRow(fixture, 'Olivia Owner').textContent).toContain('Admins cannot change Owners.');
    const note = root(fixture).querySelector(`#${owner.getAttribute('aria-describedby')}`);
    expect(note?.textContent).toContain('Admins cannot change Owners.');
    // Other roles have no switch.
    expect(memberRow(fixture, 'Rita Reviewer').querySelector('[role="switch"]')).toBeNull();
    expect(memberRow(fixture, 'Adam Admin').querySelector('[role="switch"]')).toBeNull();
  });

  it('shows an Owner no locked row', async () => {
    const fixture = setup('solo', 'p-solo');
    await until(fixture, () => expect(root(fixture).querySelector('h1')?.textContent).toContain('Side project'));
    expect(text(fixture)).toContain('My role: Owner');
    expect(root(fixture).querySelector('[role="switch"]')).toBeNull();
    expect(text(fixture)).not.toContain('Admins cannot change Owners.');
    expect(text(fixture)).toContain('1 member');
  });

  it('turns the grant on or off through the API and announces that it is a simulation', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(grant(fixture, 'Jun Developer')).toBeTruthy());

    grant(fixture, 'Jun Developer').click();
    await until(fixture, () => expect(grant(fixture, 'Jun Developer').getAttribute('aria-checked')).toBe('true'));
    const api = TestBed.inject(SaioApi);
    const members = await api.listProjectMembers('p-atlas');
    expect(members.find((m) => m.display_name === 'Jun Developer')?.approval_grant_enabled).toBe(true);
    expect(text(fixture)).toContain('Approval grant for Jun Developer turned on.');
    expect(text(fixture)).toContain('Simulated approval grant change');
    await until(fixture, () => {
      const said = document.querySelector('.cdk-live-announcer-element')?.textContent ?? '';
      expect(said).toContain('Approval grant for Jun Developer turned on.');
      expect(said).toContain('Simulated approval grant change');
    });

    grant(fixture, 'Jun Developer').click();
    await until(fixture, () => expect(grant(fixture, 'Jun Developer').getAttribute('aria-checked')).toBe('false'));
    expect(text(fixture)).toContain('Approval grant for Jun Developer turned off.');
  });

  it('shows the translated refusal and refreshes when the backend reports a conflict', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(grant(fixture, 'Jun Developer')).toBeTruthy());
    const conflict: ApiError = { code: 'CONFLICT', correlation_id: 'sim-conflict', retryable: false };
    const api = TestBed.inject(SaioApi);
    vi.spyOn(api, 'setApprovalGrant').mockRejectedValue(conflict);
    const reload = vi.spyOn(api, 'listProjectMembers');

    grant(fixture, 'Jun Developer').click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"].alert')).not.toBeNull());
    expect(text(fixture)).toContain('This item changed in the meantime.');
    expect(text(fixture)).toContain('Reference: sim-conflict');
    await until(fixture, () => expect(reload).toHaveBeenCalled());
    expect(grant(fixture, 'Jun Developer').getAttribute('aria-checked')).toBe('false');
  });

  it('keeps the switches off for a Developer who may approve, and says why', async () => {
    const fixture = setup('team-developer-approver');
    await until(fixture, () => expect(grant(fixture, 'Dana Developer')).toBeTruthy());
    for (const name of ['Dana Developer', 'Jun Developer']) {
      expect(grant(fixture, name).disabled).toBe(true);
      expect(grant(fixture, name).getAttribute('aria-describedby')).toBe('project-members-restricted');
    }
    expect(text(fixture)).toContain('My role: Developer');
    expect(text(fixture)).toContain('Restricted: Only Owners and Admins can change who can approve.');
    // A disabled switch does not toggle.
    grant(fixture, 'Jun Developer').click();
    expect(grant(fixture, 'Jun Developer').getAttribute('aria-checked')).toBe('false');
  });

  it('keeps the switches off for a Viewer, and says why', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(grant(fixture, 'Dana Developer')).toBeTruthy());
    expect(grant(fixture, 'Dana Developer').disabled).toBe(true);
    expect(text(fixture)).toContain('My role: Viewer');
    expect(text(fixture)).toContain('Restricted: Only Owners and Admins can change who can approve.');
    expect(memberRow(fixture, 'Olivia Owner').querySelector('[role="switch"]')).toBeNull();
    expect(memberRow(fixture, 'Olivia Owner').textContent).toContain('Always');
  });
});
