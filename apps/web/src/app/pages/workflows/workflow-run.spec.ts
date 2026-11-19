import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { WorkflowRunPage } from './workflow-run';

function setup(scenario: ScenarioId, id: string): ComponentFixture<WorkflowRunPage> {
  TestBed.configureTestingModule({
    imports: [WorkflowRunPage],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(WorkflowRunPage);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

afterEach(() => sessionStorage.clear());

describe('Workflow run page', () => {
  it('links to the audit events of the run, but only for someone who may read them', async () => {
    const admin = setup('team-admin', 'r-1');
    await until(admin, () => expect(root(admin).querySelector('h1')).not.toBeNull());
    expect(root(admin).querySelector('a[href="/audit?run=r-1"]')).not.toBeNull();
    TestBed.resetTestingModule();

    const viewer = setup('team-viewer', 'r-1');
    await until(viewer, () => expect(root(viewer).querySelector('h1')).not.toBeNull());
    expect(root(viewer).querySelector('a[href^="/audit"]')).toBeNull();
  });

  it('links a timeline transition to the artifact it produced', async () => {
    const fixture = setup('team-admin', 'r-1');
    await until(fixture, () => expect(root(fixture).querySelector('.timeline')).not.toBeNull());
    const links = [...root(fixture).querySelectorAll<HTMLAnchorElement>('.timeline a')];
    expect(links.length).toBeGreaterThan(0);
    expect(links.every((a) => a.getAttribute('href')?.startsWith('/artifacts/art-'))).toBe(true);
    expect(links[0].textContent).toContain('View artifact');
    // A transition that produced nothing has no link.
    expect(root(fixture).querySelectorAll('.timeline li').length).toBeGreaterThan(links.length);
  });

  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading', 'r-s3');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error', 'r-s3');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found for an unknown run, with a way back', async () => {
    const fixture = setup('team-admin', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This item was not found'));
    expect(root(fixture).querySelector('a[href="/workflows"]')).not.toBeNull();
  });

  it('renders the graph, timeline, costs, events and errors', async () => {
    const fixture = setup('team-admin', 'r-6');
    await until(fixture, () => expect(text(fixture)).toContain('Workflow run r-6'));
    const content = text(fixture);
    expect(content).toContain('Implementing');
    expect(content).toContain('Execution graph');
    expect(content).toContain('Stage 1');
    expect(root(fixture).querySelectorAll('saio-workflow-diagram button.node').length).toBe(13);
    expect(content).toContain('Timeline');
    expect(content).toContain('Triaged → Exploring');
    expect(content).toContain('WorkflowCreated');
    // A subscription client reports no cost; it is never shown as a price.
    expect(content).toContain('Not reported by the provider');
    expect(content).toContain('the cost total is partial');
    expect(content).toContain('No errors recorded.');
  });

  it('summarises tokens, cost, running agents and the most context-pressured agent', async () => {
    const fixture = setup('team-admin', 'r-6');
    await until(fixture, () => expect(text(fixture)).toContain('Tokens used'));
    const summary = root(fixture).querySelector('.summary')?.textContent ?? '';
    expect(summary).toContain('901,600 of 2,000,000');
    expect(summary).toContain('Running: 2');
    expect(summary).toContain('worker_a');
    // Subscription agents report no cost, so the cost total is flagged as partial.
    expect(summary).toContain('Partial: agents reporting no cost: 4');
    expect(summary).toContain('85% - near limit');
  });

  it('shows the details of the running agent first and follows the selection', async () => {
    const fixture = setup('team-admin', 'r-6');
    const details = () => root(fixture).querySelector('saio-agent-details')?.textContent ?? '';
    await until(fixture, () => expect(details()).toContain('worker_a'));
    expect(details()).toContain('Not reported by the provider (native subscription)');
    expect(details()).toContain('74% - near limit');

    // Picking the most context-pressured agent from the summary selects it everywhere.
    (root(fixture).querySelector('.summary button') as HTMLButtonElement).click();
    await until(fixture, () => expect(details()).toContain('Anthropic API'));
    expect(details()).toContain('85% - near limit');
    const pressed = root(fixture).querySelector('button.node[aria-pressed="true"]');
    expect(pressed?.getAttribute('data-id')).toBe('plan');

    // Clicking a node in the diagram updates the panel.
    (root(fixture).querySelector('button.node[data-id="triage"]') as HTMLButtonElement).click();
    await until(fixture, () => expect(details()).toContain('manager-triage'));
  });

  it('shows failures and why the run stopped', async () => {
    const fixture = setup('team-admin', 'r-10');
    await until(fixture, () => expect(text(fixture)).toContain('Merge conflict'));
    expect(text(fixture)).toContain('Conflict in src/checkout/cart.ts');
    expect(text(fixture)).toContain('Not retryable');
    expect(text(fixture)).toContain('Reason: The worker branches do not merge cleanly.');
  });

  it('links a run that waits for approval to the approvals page', async () => {
    const fixture = setup('team-admin', 'r-1');
    await until(fixture, () => expect(root(fixture).querySelector('a[href="/approvals"]')).not.toBeNull());
  });

  it('pauses and resumes, labeling each result as a simulation', async () => {
    const fixture = setup('team-admin', 'r-6');
    await until(fixture, () => expect(button(fixture, 'Pause run')).toBeTruthy());
    button(fixture, 'Pause run').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated pause'));
    expect(text(fixture)).toContain('Implementing → Paused');
    button(fixture, 'Resume run').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated resume'));
    expect(button(fixture, 'Pause run')).toBeTruthy();
  });

  it('asks for confirmation before cancelling', async () => {
    const fixture = setup('team-admin', 'r-6');
    await until(fixture, () => expect(button(fixture, 'Cancel run')).toBeTruthy());
    button(fixture, 'Cancel run').click();
    fixture.detectChanges();
    expect(text(fixture)).toContain('Cancel this run?');
    button(fixture, 'Keep the run').click();
    fixture.detectChanges();
    expect(text(fixture)).not.toContain('Cancel this run?');

    button(fixture, 'Cancel run').click();
    fixture.detectChanges();
    button(fixture, 'Confirm cancellation').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated cancellation'));
    expect(text(fixture)).toContain('This run has finished');
    expect(button(fixture, 'Pause run')).toBeUndefined();
  });

  it('disables the controls for a role without authority and says why', async () => {
    const fixture = setup('team-viewer', 'r-6');
    await until(fixture, () => expect(button(fixture, 'Pause run')).toBeTruthy());
    expect(button(fixture, 'Pause run').disabled).toBe(true);
    expect(button(fixture, 'Cancel run').disabled).toBe(true);
    expect(text(fixture)).toContain('The backend enforces this');
  });

  it('shows the backend error when a command is refused and refreshes the run', async () => {
    const fixture = setup('team-admin', 'r-6');
    await until(fixture, () => expect(button(fixture, 'Pause run')).toBeTruthy());
    // Someone else pauses first; this page still shows the stale running run.
    await TestBed.inject(SaioApi).controlWorkflowRun('r-6', 'pause');
    button(fixture, 'Pause run').click();
    await until(fixture, () => expect(root(fixture).querySelector('.error')).not.toBeNull());
    expect(text(fixture)).toContain('This item changed in the meantime');
    await until(fixture, () => expect(button(fixture, 'Resume run')).toBeTruthy());
  });

  it('says so when a run has no transitions, events or agent runs yet', async () => {
    TestBed.configureTestingModule({
      imports: [WorkflowRunPage],
      providers: [provideRouter([]), provideTestTransloco(), provideMockApi('team-admin')],
    });
    const api = TestBed.inject(SaioApi);
    const run = await api.getWorkflowRun('r-1');
    vi.spyOn(api, 'getWorkflowRun').mockResolvedValue({ ...run, transitions: [], events: [], agent_runs: [] });
    const fixture = TestBed.createComponent(WorkflowRunPage);
    fixture.componentRef.setInput('id', 'r-1');
    fixture.detectChanges();
    await until(fixture, () => expect(text(fixture)).toContain('No transitions yet.'));
    expect(text(fixture)).toContain('No events yet.');
    expect(text(fixture)).toContain('No agent has run yet.');
  });
});
