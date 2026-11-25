import { ComponentFixture, TestBed } from '@angular/core/testing';
import { root, text, until } from '../../../../testing/page';
import { provideTestTransloco } from '../../../../testing/transloco';
import { run as runFixture } from '../../../core/mock/scenarios';
import { WorkflowNode, WorkflowRunDetail } from '../../../core/models';
import { AgentDetails } from './agent-details';

async function load(runId: string): Promise<WorkflowRunDetail> {
  TestBed.configureTestingModule({
    imports: [AgentDetails],
    providers: [provideTestTransloco()],
  });
  if (runId === 'r-10') {
    return runFixture(runId, 'p-solo', 'FAILED', {
      from: 'INTEGRATING',
      failure: {
        category: 'MERGE_CONFLICT', node_id: 'integrate', summary: 'Conflict in src/checkout/cart.ts', retryable: false,
      },
    });
  }
  return runFixture(runId, 'p-solo', 'IMPLEMENTING');
}

async function show(
  detail: WorkflowRunDetail,
  nodeId: string | null,
  nodes: WorkflowNode[] = detail.nodes,
): Promise<ComponentFixture<AgentDetails>> {
  const fixture = TestBed.createComponent(AgentDetails);
  fixture.componentRef.setInput('node', nodes.find((n) => n.id === nodeId) ?? null);
  fixture.componentRef.setInput('nodes', nodes);
  fixture.componentRef.setInput('agentRuns', detail.agent_runs);
  fixture.componentRef.setInput('failures', detail.failures);
  fixture.componentRef.setInput('budget', detail.budget);
  await until(fixture, () => expect(text(fixture)).toContain('Agent details'));
  return fixture;
}

const costArea = (f: ComponentFixture<unknown>) =>
  root(f).querySelector('[data-testid="cost"]')?.textContent ?? '';

afterEach(() => sessionStorage.clear());

describe('AgentDetails', () => {
  it('shows the empty state and hints when no node is selected', async () => {
    const fixture = await show(await load('r-6'), null);
    expect(text(fixture)).toContain('No node selected.');
    expect(text(fixture)).toContain('Keyboard:');
    expect(root(fixture).querySelector('h3')).toBeNull();
    expect(root(fixture).querySelector('#agent-details-heading')?.tagName).toBe('H2');
  });

  it('shows model, tokens and no price for a native subscription agent', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    const run = detail.agent_runs.find((r) => r.node_id === 'worker_a')!;

    expect(run.auth_method).toBe('NATIVE_SUBSCRIPTION');
    expect(text(fixture)).toContain(run.provider);
    expect(root(fixture).querySelector('code')?.textContent).toBe('worker_a');
    expect(text(fixture)).toContain(run.model);
    expect(text(fixture)).toContain('Running');
    expect(costArea(fixture)).toContain('Not reported by the provider (native subscription)');
    expect(text(fixture)).not.toContain('$');
    expect(text(fixture)).toContain('Running since');
    expect(text(fixture)).not.toContain('Duration');
  });

  it('shows context numbers and the near limit level', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    const run = detail.agent_runs.find((r) => r.node_id === 'worker_a')!;
    const fmt = (n: number) => new Intl.NumberFormat('en').format(n);

    expect(text(fixture)).toContain(`${fmt(run.context_window)} tokens`);
    expect(text(fixture)).toContain(`${fmt(run.context_used)} tokens`);
    expect(text(fixture)).toContain('74% - near limit');
    expect(root(fixture).querySelector('.badge--warn')).not.toBeNull();
    const bar = root(fixture).querySelector('[role="img"]');
    expect(bar?.getAttribute('aria-label')).toContain(fmt(run.context_used));
    expect(bar?.getAttribute('aria-label')).toContain(fmt(run.context_breakdown.tool_results));
  });

  it('adds the context segments up to the context used', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    const run = detail.agent_runs.find((r) => r.node_id === 'worker_a')!;

    const numbers = [...root(fixture).querySelectorAll('.legend .num')].map((e) =>
      Number((e.textContent ?? '').replace(/[^\d]/g, '')),
    );
    expect(numbers).toHaveLength(4);
    expect(numbers.reduce((sum, n) => sum + n, 0)).toBe(run.context_used);
  });

  it('shows a dollar cost, retries and a duration for an API agent', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'plan');

    expect(text(fixture)).toContain('85% - near limit');
    expect(costArea(fixture)).toContain('Actual cost');
    expect(costArea(fixture)).toContain('$5.71');
    expect(costArea(fixture)).toContain('$5.20');
    expect(costArea(fixture)).not.toContain('Not reported');
    expect(text(fixture)).toContain('2 of 3');
    expect(text(fixture)).toContain('(retried)');
    expect(text(fixture)).toContain('Duration');
    expect(text(fixture)).toContain('Cost budget share');
  });

  it('labels the actual cost of a running API agent as so far', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_b');
    expect(costArea(fixture)).toContain('Actual so far');
    expect(costArea(fixture)).toContain('$1.27');
  });

  it('shows a note instead of agent sections for nodes without an agent', async () => {
    const detail = await load('r-6');

    const approve = await show(detail, 'approve_plan');
    expect(text(approve)).toContain('No agent. A person decides.');
    expect(text(approve)).not.toContain('Context window');
    expect(text(approve)).not.toContain('Tokens and cost');
    approve.destroy();

    const tests = await show(detail, 'tests');
    expect(text(tests)).toContain('No agent. Runs deterministic commands');
    expect(text(tests)).not.toContain('Context window');
  });

  it('says a pending agent node has not started', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'integrate');
    expect(detail.agent_runs.some((r) => r.node_id === 'integrate')).toBe(false);
    expect(text(fixture)).toContain('Not started - no agent run yet.');
    expect(text(fixture)).not.toContain('Context window');
  });

  it('shows the failure of a node', async () => {
    const detail = await load('r-10');
    const fixture = await show(detail, 'integrate');
    expect(text(fixture)).toContain('Failure');
    expect(text(fixture)).toContain('Merge conflict');
    expect(text(fixture)).toContain('Conflict in src/checkout/cart.ts');
    expect(text(fixture)).toContain('Not retryable');
    expect(text(fixture)).toContain('Reference: corr-r-10-failure');
    expect(root(fixture).querySelector('.badge--failed')).not.toBeNull();
  });

  it('explains a skipped node that is blocked by a failed ancestor, transitively', async () => {
    const detail = await load('r-10');
    const nodes = detail.nodes.map((n) =>
      ['tests', 'review'].includes(n.id) ? { ...n, status: 'skipped' as const } : n,
    );
    const fixture = await show(detail, 'review', nodes);
    expect(text(fixture)).toContain('Blocked');
    expect(text(fixture)).toContain('Skipped because integrate failed. Fix and retry it to unblock this step.');
    expect(text(fixture)).not.toContain('Merge conflict');
  });

  it('does not show a blocked note for a node that is only pending', async () => {
    const detail = await load('r-10');
    const fixture = await show(detail, 'tests');
    expect(text(fixture)).not.toContain('Skipped because');
  });

  it('lists dependencies as chips that select a node', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    const selected: string[] = [];
    fixture.componentInstance.selectNode.subscribe((id) => selected.push(id));

    const chip = root(fixture).querySelector<HTMLButtonElement>('button[aria-label^="Select approve_plan"]')!;
    expect(chip.getAttribute('aria-label')).toBe('Select approve_plan, Succeeded');
    chip.click();
    root(fixture).querySelector<HTMLButtonElement>('button[aria-label^="Select integrate"]')!.click();
    expect(selected).toEqual(['approve_plan', 'integrate']);
  });

  it('says when a node has nothing to depend on or unblock', async () => {
    const detail = await load('r-6');
    expect(text(await show(detail, 'triage'))).toContain('This is an entry node.');
    const last = await show(detail, 'pull_request');
    expect(text(last)).toContain('This is the final step.');
  });

  it('shows activity lists with the most recent entries', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    expect(text(fixture)).toContain('Showing 4 most recent of 64.');
    expect(text(fixture)).toContain('apps/api/src/routes/orders.ts');
    expect(text(fixture)).toContain('worktrees/t-r-6/worker_a');
    expect(text(fixture)).toContain('Active');
    expect(text(fixture)).toContain('None yet.');
  });

  it('emits cleared from the Clear selection button', async () => {
    const detail = await load('r-6');
    const fixture = await show(detail, 'worker_a');
    let cleared = 0;
    fixture.componentInstance.cleared.subscribe(() => cleared++);
    [...root(fixture).querySelectorAll('button')].find((b) => b.textContent?.includes('Clear selection'))!.click();
    expect(cleared).toBe(1);
  });
});
