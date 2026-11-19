import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { ApiError } from '../../../core/models';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { AgentDetail } from './agent-detail';

function setup(scenario: ScenarioId, id = 'worker-impl', prepare?: (api: SaioApi) => void): ComponentFixture<AgentDetail> {
  TestBed.configureTestingModule({
    imports: [AgentDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  prepare?.(TestBed.inject(SaioApi));
  const fixture = TestBed.createComponent(AgentDetail);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

afterEach(() => sessionStorage.clear());

describe('Agent detail', () => {
  it('shows the profile: model, permissions, limits and versions', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(root(fixture).querySelector('h1')?.textContent).toContain('Worker'));
    const page = text(fixture);
    expect(page).toContain('claude-opus');
    expect(page).toContain('backend/**');
    expect(page).toContain('Maximum parallel instances');
    expect(page).toContain('×4 parallel');
    // Newest version first.
    const versions = [...root(fixture).querySelectorAll('#agent-versions ~ table tbody th')].map((th) => th.textContent?.trim());
    expect(versions[0]).toBe('v7');
    expect(versions.at(-1)).toBe('v1');
  });

  it('shows the permission matrix with text, not colour alone', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(root(fixture).querySelector('#agent-permissions')).not.toBeNull());
    expect(text(fixture)).toContain('Write: Allowed');
    expect(text(fixture)).toContain('Delete: Denied');
    expect(text(fixture)).toContain('Push: Denied');
  });

  it('lets an admin disable a profile and announces the new version as a simulation', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(button(fixture, 'Disable')).toBeTruthy());
    button(fixture, 'Disable').click();
    await until(fixture, () => expect(text(fixture)).toContain('Worker disabled. New version v8.'));
    expect((await TestBed.inject(SaioApi).getAgentProfile('worker-impl')).enabled).toBe(false);
    expect(button(fixture, 'Enable')).toBeTruthy();
    await until(fixture, () =>
      expect(document.querySelector('.cdk-live-announcer-element')?.textContent).toContain('Simulated agent change'),
    );
  });

  it('opens the duplicate form from the profile', async () => {
    const fixture = setup('team-admin');
    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
    await until(fixture, () => expect(button(fixture, 'Duplicate')).toBeTruthy());
    button(fixture, 'Duplicate').click();
    expect(navigate).toHaveBeenCalledWith(['/agents/new'], { queryParams: { from: 'worker-impl' } });
  });

  it('hides the manage actions from roles that cannot manage agents, and says why', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(text(fixture)).toContain('Only owners and admins can change agents and flows.'));
    expect(button(fixture, 'Disable')).toBeUndefined();
    expect(button(fixture, 'Duplicate')).toBeUndefined();
    expect(root(fixture).querySelector('a[href="/agents/worker-impl/edit"]')).toBeNull();
  });

  it('marks a multiplied agent only when it can run in parallel', async () => {
    const fixture = setup('team-admin', 'manager-triage');
    await until(fixture, () => expect(root(fixture).querySelector('h1')?.textContent).toContain('Manager triage'));
    expect(text(fixture)).not.toMatch(/×\d+ parallel/);
  });

  it('says so when the profile does not exist', async () => {
    const fixture = setup('team-admin', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This agent was not found'));
    expect(root(fixture).querySelector('a[href="/agents"]')).not.toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const failure: ApiError = { code: 'INTERNAL_ERROR', correlation_id: 'sim-agent', retryable: true };
    const fixture = setup('team-admin', 'worker-impl', (api) => vi.spyOn(api, 'getAgentProfile').mockRejectedValue(failure));
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-agent');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows the translated refusal when the backend denies the change', async () => {
    const fixture = setup('team-admin');
    const denied: ApiError = { code: 'PERMISSION_DENIED', correlation_id: 'sim-denied', retryable: false };
    vi.spyOn(TestBed.inject(SaioApi), 'updateAgentProfile').mockRejectedValue(denied);
    await until(fixture, () => expect(button(fixture, 'Disable')).toBeTruthy());
    button(fixture, 'Disable').click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"].alert')).not.toBeNull());
    expect(text(fixture)).toContain('You are not allowed to do this.');
  });

  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });
});
