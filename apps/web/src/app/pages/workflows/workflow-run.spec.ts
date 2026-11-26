import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { run as runFixture } from '../../core/mock/scenarios';
import { WorkflowRunDetail } from '../../core/models';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { WorkflowRunPage } from './workflow-run';

const PROJECT = 'p-solo';

function setup(scenario: ScenarioId, id: string, record?: WorkflowRunDetail): ComponentFixture<WorkflowRunPage> {
  TestBed.configureTestingModule({
    imports: [WorkflowRunPage],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi(scenario)],
  });
  if (record) vi.spyOn(TestBed.inject(SaioApi), 'getWorkflowRun').mockResolvedValue(record);
  const fixture = TestBed.createComponent(WorkflowRunPage);
  fixture.componentRef.setInput('projectId', PROJECT);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

afterEach(() => sessionStorage.clear());

describe('Workflow run page', () => {
  it('links to artifacts owned by the selected run from the timeline and artifact list', async () => {
    const fixture = setup('solo', 'r-s1');
    await until(fixture, () => expect(root(fixture).querySelector('.timeline')).not.toBeNull());
    const prefix = '/projects/p-solo/workflows/r-s1/artifacts/art-';
    const links = [...root(fixture).querySelectorAll<HTMLAnchorElement>('.timeline a')];
    expect(links.length).toBeGreaterThan(0);
    expect(links.every((a) => a.getAttribute('href')?.startsWith(prefix))).toBe(true);
    expect(links[0].textContent).toContain('View artifact');
    // A transition that produced nothing has no link.
    expect(root(fixture).querySelectorAll('.timeline li').length).toBeGreaterThan(links.length);
    await until(fixture, () => expect(root(fixture).querySelector(`[aria-labelledby="artifacts-heading"] a[href^="${prefix}"]`)).not.toBeNull());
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
    const fixture = setup('solo', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This item was not found'));
    expect(root(fixture).querySelector('a[href="/projects/p-solo/workflows"]')).not.toBeNull();
  });

  it('renders the graph, timeline, costs, events and errors', async () => {
    const fixture = setup('solo', 'r-s3', runFixture('r-s3', PROJECT, 'IMPLEMENTING'));
    await until(fixture, () => expect(text(fixture)).toContain('Workflow run r-s3'));
    const content = text(fixture);
    expect(content).toContain('Implementing');
    expect(content).toContain('Execution graph');
    expect(content).toContain('Stage 1');
    expect(root(fixture).querySelectorAll('saio-workflow-diagram button.node').length).toBe(13);
    expect(content).toContain('Timeline');
    expect(content).toContain('Triaged → Exploring');
    expect(content).toContain('WorkflowCreated');
    // Events and errors start closed, with their counts in the summary.
    const folds = [...root(fixture).querySelectorAll('details')].filter((d) => d.querySelector('#events-heading, #errors-heading'));
    expect(folds.length).toBe(2);
    expect(folds.every((d) => !d.open)).toBe(true);
    // A subscription client reports no cost; it is never shown as a price.
    expect(content).toContain('Not reported by the provider');
    expect(content).toContain('the cost total is partial');
    expect(content).toContain('No errors recorded.');
  });

  it('summarises tokens, cost, running agents and the most context-pressured agent', async () => {
    const fixture = setup('solo', 'r-s3', runFixture('r-s3', PROJECT, 'IMPLEMENTING'));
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
    const fixture = setup('solo', 'r-s3', runFixture('r-s3', PROJECT, 'IMPLEMENTING'));
    const details = () => root(fixture).querySelector('saio-agent-details')?.textContent ?? '';
    await until(fixture, () => expect(details()).toContain('worker_a'));
    expect(details()).not.toContain('Tokens and cost');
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
    const fixture = setup('solo', 'r-s3', runFixture('r-s3', PROJECT, 'FAILED', {
      from: 'INTEGRATING',
      reason: 'The worker branches do not merge cleanly.',
      failure: {
        category: 'MERGE_CONFLICT', node_id: 'integrate', summary: 'Conflict in src/checkout/cart.ts', retryable: false,
      },
    }));
    await until(fixture, () => expect(text(fixture)).toContain('Merge conflict'));
    expect(text(fixture)).toContain('Conflict in src/checkout/cart.ts');
    expect(text(fixture)).toContain('Not retryable');
    expect(text(fixture)).toContain('Reason: The worker branches do not merge cleanly.');
  });

  it('approves a request once and shows the attributed decision and its event', async () => {
    const fixture = setup('solo', 'r-s1');
    await until(fixture, () => expect(button(fixture, 'Approve once')).toBeTruthy());
    expect(text(fixture)).toContain('Approve the plan to add rate limiting');
    expect(text(fixture)).not.toContain('Run the database reset script');
    button(fixture, 'Approve once').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated approval'));
    expect(text(fixture)).toContain('Decided by u-solo');
    expect(button(fixture, 'Approve once')).toBeUndefined();
    await until(fixture, () => expect(text(fixture)).toContain('approval.approved'));
  });

  it('confirms denial and includes the reason in the run-scoped decision', async () => {
    const fixture = setup('solo', 'r-s2');
    await until(fixture, () => expect(button(fixture, 'Deny')).toBeTruthy());
    button(fixture, 'Deny').click();
    fixture.detectChanges();
    const reason = root(fixture).querySelector('textarea')!;
    reason.value = '  Use the existing dependency.  ';
    button(fixture, 'Confirm denial').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated denial'));
    expect(text(fixture)).toContain('Use the existing dependency.');
    const decisions = await TestBed.inject(SaioApi).listApprovals(PROJECT, 'r-s2');
    expect(decisions.find((decision) => decision.status === 'rejected')?.decision_reason).toBe('Use the existing dependency.');
    expect(decisions.filter((decision) => decision.status === 'pending')).toHaveLength(1);
  });

  it('pauses and resumes, labeling each result as a simulation', async () => {
    const fixture = setup('solo', 'r-s3');
    await until(fixture, () => expect(button(fixture, 'Pause run')).toBeTruthy());
    button(fixture, 'Pause run').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated pause'));
    expect(text(fixture)).toContain('Testing → Paused');
    button(fixture, 'Resume run').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated resume'));
    expect(button(fixture, 'Pause run')).toBeTruthy();
  });

  it('asks for confirmation before cancelling', async () => {
    const fixture = setup('solo', 'r-s3');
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

  it('clears the run when navigating to another project with the same run ID', async () => {
    const fixture = setup('solo', 'r-s3');
    await until(fixture, () => expect(text(fixture)).toContain('Workflow run r-s3'));
    fixture.componentRef.setInput('projectId', 'p-beacon');
    await until(fixture, () => expect(text(fixture)).toContain('This item was not found'));
    expect(button(fixture, 'Pause run')).toBeUndefined();
  });

  it('shows the backend error when a command is refused and refreshes the run', async () => {
    const fixture = setup('solo', 'r-s3');
    await until(fixture, () => expect(button(fixture, 'Pause run')).toBeTruthy());
    // Someone else pauses first; this page still shows the stale running run.
    await TestBed.inject(SaioApi).controlWorkflowRun(PROJECT, 'r-s3', 'pause');
    button(fixture, 'Pause run').click();
    await until(fixture, () => expect(root(fixture).querySelector('.error')).not.toBeNull());
    expect(text(fixture)).toContain('This item changed in the meantime');
    await until(fixture, () => expect(button(fixture, 'Resume run')).toBeTruthy());
  });

  it('says so when a run has no transitions, events or agent runs yet', async () => {
    const record = runFixture('r-s1', PROJECT, 'AWAITING_APPROVAL');
    const fixture = setup('solo', record.id, { ...record, transitions: [], events: [], agent_runs: [] });
    await until(fixture, () => expect(text(fixture)).toContain('No transitions yet.'));
    expect(text(fixture)).toContain('No events yet.');
    expect(text(fixture)).toContain('No agent has run yet.');
  });
});
