import { ComponentFixture, TestBed } from '@angular/core/testing';
import { run as runFixture } from '../../../core/mock/scenarios';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, root, until } from '../../../../testing/page';
import { WorkflowDiagram } from './workflow-diagram';

async function setup(): Promise<ComponentFixture<WorkflowDiagram>> {
  TestBed.configureTestingModule({
    imports: [WorkflowDiagram],
    providers: [provideTestTransloco()],
  });
  const run = runFixture('r-6', 'p-solo', 'IMPLEMENTING');
  const fixture = TestBed.createComponent(WorkflowDiagram);
  fixture.componentRef.setInput('runId', run.id);
  fixture.componentRef.setInput('nodes', run.nodes);
  fixture.componentRef.setInput('agentRuns', run.agent_runs);
  fixture.detectChanges();
  await until(fixture, () => expect(root(fixture).textContent).toContain('Execution graph'));
  return fixture;
}

const node = (f: ComponentFixture<unknown>, id: string) =>
  root(f).querySelector<HTMLButtonElement>(`.node[data-id="${id}"]`)!;
const zoom = (f: ComponentFixture<unknown>) => root(f).querySelector('.zoom-value')!.textContent;
const key = (el: Element, k: string) =>
  el.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true }));

afterEach(() => sessionStorage.clear());

describe('WorkflowDiagram', () => {
  it('renders a button per node with its status as text', async () => {
    const fixture = await setup();
    expect(root(fixture).querySelector('h2#graph-heading')?.textContent).toContain('Execution graph');
    expect(root(fixture).querySelectorAll('.node').length).toBe(13);
    expect(node(fixture, 'triage').textContent).toContain('Succeeded');
    expect(node(fixture, 'integrate').textContent).toContain('Pending');
    expect(node(fixture, 'worker_a').getAttribute('aria-label')).toContain('Status: Running');
  });

  it('shows the two parallel workers as running', async () => {
    const fixture = await setup();
    const running = [...root(fixture).querySelectorAll('.node.st-running')];
    expect(running.map((el) => el.getAttribute('data-id'))).toEqual(['worker_a', 'worker_b']);
    running.forEach((el) => expect(el.textContent).toContain('Running'));
  });

  it('selects a node on click and marks it pressed', async () => {
    const fixture = await setup();
    expect(node(fixture, 'worker_b').getAttribute('aria-pressed')).toBe('false');
    node(fixture, 'worker_b').click();
    fixture.detectChanges();
    expect(fixture.componentInstance.selectedId()).toBe('worker_b');
    expect(node(fixture, 'worker_b').getAttribute('aria-pressed')).toBe('true');
    expect(node(fixture, 'worker_a').getAttribute('aria-pressed')).toBe('false');
    // Roving tabindex follows the selection.
    expect(node(fixture, 'worker_b').tabIndex).toBe(0);
    expect(node(fixture, 'worker_a').tabIndex).toBe(-1);
  });

  it('clears the selection with Escape', async () => {
    const fixture = await setup();
    fixture.componentRef.setInput('selectedId', 'plan');
    fixture.detectChanges();
    expect(node(fixture, 'plan').getAttribute('aria-pressed')).toBe('true');
    key(document.body, 'Escape');
    fixture.detectChanges();
    expect(fixture.componentInstance.selectedId()).toBeNull();
    expect(node(fixture, 'plan').getAttribute('aria-pressed')).toBe('false');
  });

  it('moves along dependencies with the arrow keys', async () => {
    const fixture = await setup();
    node(fixture, 'triage').focus();
    key(node(fixture, 'triage'), 'ArrowRight');
    fixture.detectChanges();
    expect(fixture.componentInstance.selectedId()).toBe('orchestrate');
    expect(document.activeElement).toBe(node(fixture, 'orchestrate'));

    key(node(fixture, 'orchestrate'), 'ArrowRight');
    expect(fixture.componentInstance.selectedId()).toBe('explore_api');
    key(node(fixture, 'explore_api'), 'ArrowDown');
    expect(fixture.componentInstance.selectedId()).toBe('explore_ui');
    key(node(fixture, 'explore_ui'), 'ArrowLeft');
    expect(fixture.componentInstance.selectedId()).toBe('orchestrate');
    key(node(fixture, 'orchestrate'), 'End');
    expect(fixture.componentInstance.selectedId()).toBe('pull_request');
    key(node(fixture, 'pull_request'), 'Home');
    expect(fixture.componentInstance.selectedId()).toBe('triage');
  });

  it('says "Not reported" for a subscription agent and shows a price for an API agent', async () => {
    const fixture = await setup();
    expect(node(fixture, 'worker_a').textContent).toContain('Not reported');
    expect(node(fixture, 'worker_a').textContent).not.toContain('$');
    expect(node(fixture, 'worker_b').textContent).toContain('$1.27');
    expect(node(fixture, 'context').textContent).toContain('$1.84');
  });

  it('warns about context pressure with text, not only colour', async () => {
    const fixture = await setup();
    // 148,600 of 200,000 tokens.
    expect(node(fixture, 'worker_a').textContent).toContain('74% near limit');
    expect(node(fixture, 'plan').textContent).toContain('85% near limit');
    // 61,200 of 1,000,000 tokens: a plain percent.
    expect(node(fixture, 'orchestrate').textContent).toContain('6%');
    expect(node(fixture, 'orchestrate').textContent).not.toContain('limit');
    expect(node(fixture, 'worker_a').getAttribute('aria-label')).toContain('74% near limit');
  });

  it('notes nodes without an agent run', async () => {
    const fixture = await setup();
    expect(node(fixture, 'approve_plan').textContent).toContain('No agent');
    expect(node(fixture, 'tests').textContent).toContain('No agent');
    expect(node(fixture, 'integrate').textContent).toContain('Not started');
  });

  it('describes the edges for assistive technology', async () => {
    const fixture = await setup();
    const svg = root(fixture).querySelector('svg.edges')!;
    expect(svg.getAttribute('role')).toBe('img');
    expect(svg.querySelectorAll('g.edge').length).toBe(14);
    expect(svg.querySelector('desc')?.textContent).toContain('triage to orchestrate');
    expect(svg.querySelector('title')?.textContent).toContain('r-6');
  });

  it('switches to a table with one row per node', async () => {
    const fixture = await setup();
    expect(root(fixture).querySelector('table')).toBeNull();
    button(fixture, 'List').click();
    fixture.detectChanges();
    expect(root(fixture).querySelectorAll('tbody tr').length).toBe(13);
    expect(root(fixture).querySelector('caption')?.textContent).toContain('r-6');
    expect(root(fixture).querySelectorAll('th[scope="col"]').length).toBe(7);

    const worker = [...root(fixture).querySelectorAll('tbody tr')].find((r) => r.textContent?.includes('worker_b'))!;
    expect(worker.textContent).toContain('$1.27');
    worker.querySelector('button')!.click();
    fixture.detectChanges();
    expect(fixture.componentInstance.selectedId()).toBe('worker_b');
    expect(worker.querySelector('button')!.getAttribute('aria-pressed')).toBe('true');
  });

  it('keeps one compact toolbar and a legend that opens on demand', async () => {
    const fixture = await setup();
    const labels = [...root(fixture).querySelectorAll('[role="toolbar"] button')].map((b) => b.textContent?.trim());
    expect(labels).not.toContain('Reset');
    expect(labels).toContain('Fit');
    const legend = root(fixture).querySelector<HTMLDetailsElement>('details.legend')!;
    const toggle = legend.querySelector('summary')!;
    expect(toggle.getAttribute('aria-label')).toBe('Legend');
    expect(legend.open).toBe(false);
    toggle.click();
    expect(legend.open).toBe(true);
    expect(legend.textContent).toContain('Node type');
    toggle.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(legend.open).toBe(false);
  });

  it('zooms with the buttons and the keyboard', async () => {
    const fixture = await setup();
    expect(zoom(fixture)).toBe('85%');
    root(fixture).querySelector<HTMLButtonElement>('button[aria-label="Zoom in"]')!.click();
    fixture.detectChanges();
    expect(zoom(fixture)).toBe('106%');
    root(fixture).querySelector<HTMLButtonElement>('button[aria-label="Zoom out"]')!.click();
    root(fixture).querySelector<HTMLButtonElement>('button[aria-label="Zoom out"]')!.click();
    fixture.detectChanges();
    expect(zoom(fixture)).toBe('68%');
    key(root(fixture).querySelector('.viewport')!, '+');
    fixture.detectChanges();
    expect(zoom(fixture)).toBe('85%');
  });

  it('zooms with the wheel without scrolling the page, within 25% and 200%', async () => {
    const fixture = await setup();
    const viewport = root(fixture).querySelector('.viewport')!;
    const wheel = new WheelEvent('wheel', { deltaY: -100, bubbles: true, cancelable: true });
    viewport.dispatchEvent(wheel);
    fixture.detectChanges();
    expect(wheel.defaultPrevented).toBe(true);
    expect(Number.parseInt(zoom(fixture)!)).toBeGreaterThan(85);

    for (let i = 0; i < 20; i++) viewport.dispatchEvent(new WheelEvent('wheel', { deltaY: -500, cancelable: true }));
    fixture.detectChanges();
    expect(zoom(fixture)).toBe('200%');
    for (let i = 0; i < 40; i++) viewport.dispatchEvent(new WheelEvent('wheel', { deltaY: 500, cancelable: true }));
    fixture.detectChanges();
    expect(zoom(fixture)).toBe('25%');
  });

  it('toggles the stage bands', async () => {
    const fixture = await setup();
    const world = root(fixture).querySelector('.world')!;
    const toggle = root(fixture).querySelector<HTMLButtonElement>('button[role="switch"]')!;
    expect(root(fixture).querySelectorAll('.stage').length).toBe(11);
    expect(toggle.getAttribute('aria-checked')).toBe('true');
    toggle.click();
    fixture.detectChanges();
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    expect(world.classList.contains('no-stages')).toBe(true);
  });

  it('dims unrelated nodes while one is selected', async () => {
    const fixture = await setup();
    const world = root(fixture).querySelector('.world')!;
    expect(world.classList.contains('dimming')).toBe(false);
    node(fixture, 'integrate').click();
    fixture.detectChanges();
    expect(world.classList.contains('dimming')).toBe(true);
    const related = [...root(fixture).querySelectorAll('.node.rel')].map((el) => el.getAttribute('data-id'));
    expect(related.sort()).toEqual(['integrate', 'tests', 'worker_a', 'worker_b']);
    expect(root(fixture).querySelectorAll('g.edge.hl').length).toBe(3);
  });
});
