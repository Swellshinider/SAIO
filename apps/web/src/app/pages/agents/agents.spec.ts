import { ComponentFixture, TestBed } from '@angular/core/testing';
import { By } from '@angular/platform-browser';
import { Router, provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { ApiError } from '../../core/models';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Agents } from './agents';
import { FlowCanvas } from './flow-canvas/flow-canvas';

function setup(scenario: ScenarioId, prepare?: (api: SaioApi) => void): ComponentFixture<Agents> {
  TestBed.configureTestingModule({
    imports: [Agents],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  prepare?.(TestBed.inject(SaioApi));
  const fixture = TestBed.createComponent(Agents);
  fixture.componentRef.setInput('projectId', 'p-solo');
  fixture.detectChanges();
  return fixture;
}

const all = <T extends Element>(f: ComponentFixture<unknown>, selector: string) => [...root(f).querySelectorAll<T>(selector)];
const one = <T extends Element>(f: ComponentFixture<unknown>, selector: string) => root(f).querySelector(selector) as T;
/** The step card whose id is `id`. */
const node = (f: ComponentFixture<unknown>, id: string) => one<HTMLElement>(f, `.node[data-node-id="${id}"]`);
const main = (f: ComponentFixture<unknown>, id: string) => node(f, id).querySelector<HTMLButtonElement>('.node__main')!;

function choose(el: HTMLSelectElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('change'));
}

function type(el: HTMLInputElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('input'));
}

async function ready(f: ComponentFixture<unknown>): Promise<void> {
  await until(f, () => expect(all(f, '.node').length).toBeGreaterThan(0));
}

/** Opens the Hotfix flow in edit mode. */
async function editHotfix(f: ComponentFixture<unknown>): Promise<void> {
  await ready(f);
  choose(one(f, '#flow-select'), 'wf-hotfix');
  await until(f, () => expect(all(f, '.node').length).toBe(5));
  button(f, 'Edit flow').click();
  await until(f, () => expect(one(f, 'saio-flow-palette')).not.toBeNull());
}

afterEach(() => sessionStorage.clear());

describe('Agents flow', () => {
  it('shows the loading state, then a coded error with a way to retry', async () => {
    const failure: ApiError = { code: 'INTERNAL_ERROR', correlation_id: 'sim-flows', retryable: true };
    const fixture = setup('solo', (api) => vi.spyOn(api, 'listWorkflowDefinitions').mockRejectedValue(failure));
    await until(fixture, () => expect(one(fixture, '[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-flows');
    expect(button(fixture, 'Try again')).toBeTruthy();
    expect(all(fixture, '.node').length).toBe(0);
  });

  it('closes the More menu with Escape and with a click outside it', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    const menu = one<HTMLDetailsElement>(fixture, 'details.more');
    menu.open = true;
    fixture.nativeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(menu.open).toBe(false);
    menu.open = true;
    document.body.click();
    expect(menu.open).toBe(false);
  });

  it('draws the default flow in execution order', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    const ids = all<HTMLElement>(fixture, '.node').map((n) => n.dataset['nodeId']);
    expect(ids[0]).toBe('manager');
    expect(ids.at(-1)).toBe('pull_request');
    expect(ids).toHaveLength(13);
    const stages = all(fixture, '.stage b').map((s) => s.textContent?.trim());
    expect(stages[0]).toBe('Stage 1');
    expect(stages).toContain('Stage 10');
    expect(all<HTMLSelectElement>(fixture, '#flow-select option').map((o) => o.textContent?.trim())).toEqual([
      'Default flow',
      'Hotfix flow',
      'Docs-only flow',
    ]);
  });

  it('marks the agents that run in parallel and nothing else', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    const badges = all(fixture, '.node__multi').map((b) => b.textContent?.trim());
    expect(badges).toEqual(['×3 parallel', '×4 parallel', '×2 parallel']);
    expect(node(fixture, 'explorer').classList).toContain('multi');
    expect(node(fixture, 'manager').classList).not.toContain('multi');
    expect(node(fixture, 'explorer').querySelectorAll('.layer')).toHaveLength(2);
  });

  it('expands a multiplied agent into its instances and collapses it again', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    const badge = node(fixture, 'worker').querySelector<HTMLButtonElement>('.node__multi')!;
    expect(badge.getAttribute('aria-expanded')).toBe('false');
    badge.click();
    await until(fixture, () => expect(node(fixture, 'worker').querySelectorAll('.inst')).toHaveLength(4));
    const labels = all(fixture, '[data-node-id="worker"] .inst .title').map((t) => t.textContent?.trim());
    expect(labels).toEqual(['Worker A', 'Worker B', 'Worker C', 'Worker D']);
    expect(text(fixture)).toContain('instance 2 of 4');
    expect(node(fixture, 'worker').querySelector('.node__multi')?.getAttribute('aria-expanded')).toBe('true');
    node(fixture, 'worker').querySelector<HTMLButtonElement>('.node__multi')!.click();
    await until(fixture, () => expect(node(fixture, 'worker').querySelectorAll('.inst')).toHaveLength(0));
  });

  it('expands every multiplied agent at once', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'Expand all multiplied agents').click();
    await until(fixture, () => expect(all(fixture, '.inst')).toHaveLength(3 + 4 + 2));
  });

  it('opens the configuration of a single agent, and of an instance', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    main(fixture, 'manager').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-solo/settings/agents/manager-triage'));

    node(fixture, 'worker').querySelector<HTMLButtonElement>('.node__multi')!.click();
    await until(fixture, () => expect(node(fixture, 'worker').querySelectorAll('.inst')).toHaveLength(4));
    node(fixture, 'worker').querySelector<HTMLButtonElement>('.inst')!.click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-solo/settings/agents/worker-impl'));
  });

  it('walks the diagram with the arrow keys', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    main(fixture, 'manager').focus();
    main(fixture, 'manager').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    await until(fixture, () => expect(main(fixture, 'orchestrator').getAttribute('aria-pressed')).toBe('true'));
  });

  it('keeps the default flow read-only and offers a copy to edit', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    expect(button(fixture, 'Edit flow').disabled).toBe(true);
    expect(text(fixture)).toContain('The default flow is a template and cannot be edited.');
    expect(button(fixture, 'Duplicate to edit')).toBeTruthy();
    expect(one(fixture, 'saio-flow-palette')).toBeNull();
    expect(one(fixture, '.port')).toBeNull();
  });

  it('shows the same flow as an accessible table', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'List').click();
    await until(fixture, () => expect(one(fixture, 'saio-flow-table table caption')?.textContent).toContain('Steps of Default flow'));
    expect(all(fixture, 'saio-flow-table tbody tr')).toHaveLength(13);
    expect(one(fixture, 'saio-flow-canvas')).toBeNull();
  });

  it('shows steps without a profile when there are no agents', async () => {
    const fixture = setup('solo', (api) => vi.spyOn(api, 'listAgentProfiles').mockResolvedValue([]));
    await ready(fixture);
    expect(all(fixture, '.node.missing').length).toBeGreaterThan(0);
    expect(text(fixture)).toContain('No profile yet');
  });

  it('lists the profiles the flow does not use', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    const outside = all(fixture, '#outside-heading ~ ul .card h3').map((h) => h.textContent?.trim());
    expect(outside).toEqual(expect.arrayContaining(['Worker (GPT)', 'Worker (legacy)', 'Docs writer']));
    expect(outside).not.toContain('Worker');
  });
});

describe('Agents flow editor', () => {
  it('opens a user flow with a palette, an inspector and its validation', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    // The palette comes first; the inspector opens when a step is selected, or on request.
    expect(one(fixture, 'saio-flow-inspector')).toBeNull();
    button(fixture, 'Inspector').click();
    await until(fixture, () => expect(one(fixture, 'saio-flow-inspector')).not.toBeNull());
    expect(one(fixture, 'saio-flow-issues')).not.toBeNull();
    expect(text(fixture)).toContain('0 errors');
    expect(text(fixture)).toContain('1 warnings');
    expect(text(fixture)).toContain('A worker should come after a planner and a plan approval gate.');
    expect(all(fixture, '.port--out').length).toBe(5);
    expect(button(fixture, 'Save as v4').disabled).toBe(true);
  });

  it('adds a step from the palette, tracks it as unsaved and saves a new version', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    main(fixture, 'worker').click();
    await until(fixture, () => expect(main(fixture, 'worker').getAttribute('aria-pressed')).toBe('true'));
    // Selecting a step opens the inspector; the palette is one click away and adds after the selection.
    expect(one(fixture, 'saio-flow-palette')).toBeNull();
    button(fixture, 'Add a step').click();
    await until(fixture, () => expect(text(fixture)).toContain('Click a step to add it after worker'));
    const approval = all<HTMLButtonElement>(fixture, 'saio-flow-palette .item').find((b) => b.textContent?.includes('Human approval'))!;
    approval.click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(6));
    expect(node(fixture, 'human_approval')).not.toBeNull();
    expect(text(fixture)).toContain('Unsaved changes');
    expect(one<HTMLSelectElement>(fixture, '#flow-select').disabled).toBe(true);

    button(fixture, 'Save as v4').click();
    await until(fixture, () => expect(text(fixture)).toContain('Saved Hotfix flow as v4.'));
    expect(text(fixture)).not.toContain('Unsaved changes');
    const saved = await TestBed.inject(SaioApi).getWorkflowDefinition('p-solo', 'wf-hotfix');
    expect(saved.version).toBe(4);
    expect(saved.nodes).toHaveLength(6);
    await until(fixture, () =>
      expect(document.querySelector('.cdk-live-announcer-element')?.textContent).toContain('Simulated. Only local mock data changed'),
    );
  });

  it('explains a rejected flow save in flow words, not the generic validation message', async () => {
    const failure: ApiError = { code: 'VALIDATION_FAILED', correlation_id: 'sim-save', retryable: false };
    const fixture = setup('solo', (api) => vi.spyOn(api, 'saveWorkflowDefinition').mockRejectedValue(failure));
    await editHotfix(fixture);
    all<HTMLButtonElement>(fixture, 'saio-flow-palette .item').find((b) => b.textContent?.includes('Source control'))!.click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(6));
    button(fixture, 'Save as v4').click();
    await until(fixture, () => expect(text(fixture)).toContain('The flow has errors and cannot be saved.'));
    expect(text(fixture)).toContain('Reference: sim-save');
  });

  it('undoes and redoes a change', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    all<HTMLButtonElement>(fixture, 'saio-flow-palette .item').find((b) => b.textContent?.includes('Source control'))!.click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(6));
    button(fixture, 'Undo').click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(5));
    expect(text(fixture)).not.toContain('Unsaved changes');
    button(fixture, 'Redo').click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(6));
  });

  it('blocks saving while the flow has errors, and says what to fix', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    main(fixture, 'worker').click();
    await until(fixture, () => expect(one(fixture, '#insp-max')).not.toBeNull());
    const max = one<HTMLInputElement>(fixture, '#insp-max');
    max.value = '9';
    max.dispatchEvent(new Event('change'));
    await until(fixture, () => expect(text(fixture)).toContain('Fix the errors below to save.'));
    expect(button(fixture, 'Save as v4').disabled).toBe(true);
    expect(all(fixture, 'saio-flow-issues .item--error').length).toBeGreaterThan(0);
  });

  it('refuses a connection that would loop, and offers a bounded rework loop instead', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    // Connections are drawn on the canvas ports; the canvas reports the request.
    fixture.debugElement.query(By.directive(FlowCanvas)).componentInstance.connectNodes.emit({ from: 'integrator', to: 'manager', rework: false });
    await until(fixture, () => expect(text(fixture)).toContain('would make steps wait for each other in a loop'));
    expect(all(fixture, '.node')).toHaveLength(5);
    button(fixture, 'Add as a rework loop').click();
    await until(fixture, () => expect(text(fixture)).toContain('Unsaved changes'));
    expect(text(fixture)).not.toContain('would make steps wait for each other in a loop');
  });

  it('removes a step and keeps the rest of the flow connected', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    main(fixture, 'integrator').click();
    await until(fixture, () => expect(button(fixture, 'Remove step')).toBeTruthy());
    button(fixture, 'Remove step').click();
    await until(fixture, () => expect(all(fixture, '.node')).toHaveLength(4));
    expect(node(fixture, 'integrator')).toBeNull();
  });

  it('starts an unsaved copy of the template and creates it on save', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'Duplicate to edit').click();
    await until(fixture, () => expect(one(fixture, '#new-name')).not.toBeNull());
    button(fixture, 'Start editing').click();
    await until(fixture, () => expect(one(fixture, '#new-name-error')).not.toBeNull());
    type(one(fixture, '#new-name'), 'My release flow');
    button(fixture, 'Start editing').click();
    await until(fixture, () => expect(text(fixture)).toContain('New flow, not saved yet'));
    expect(all(fixture, '.node')).toHaveLength(13);

    button(fixture, 'Save as v1').click();
    await until(fixture, () => expect(text(fixture)).toContain('Saved My release flow as v1.'));
    const flows = await TestBed.inject(SaioApi).listWorkflowDefinitions('p-solo');
    expect(flows.find((f) => f.name === 'My release flow')).toMatchObject({ version: 1, template: false });
  });

  it('starts a blank flow that cannot be saved until it has a step', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'New flow').click();
    await until(fixture, () => expect(one(fixture, '#new-name')).not.toBeNull());
    type(one(fixture, '#new-name'), 'Blank');
    button(fixture, 'Start editing').click();
    await until(fixture, () => expect(text(fixture)).toContain('The flow has no steps yet. Add a step to save it.'));
    expect(all(fixture, '.node')).toHaveLength(0);
    expect(button(fixture, 'Save as v1').disabled).toBe(true);
    all<HTMLButtonElement>(fixture, 'saio-flow-palette .item').find((b) => b.textContent?.includes('Source control'))!.click();
    await until(fixture, () => expect(button(fixture, 'Save as v1').disabled).toBe(false));
  });

  it('shows the flow as YAML', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    button(fixture, 'Show definition').click();
    await until(fixture, () => expect(one(fixture, '.yaml')?.textContent).toContain('name: Hotfix flow'));
    expect(one(fixture, '.yaml')?.textContent).toContain('id: wf-hotfix');
  });
});

describe('Agents simulated run', () => {
  it('resets drafts and simulation state when switching to another project', async () => {
    const fixture = setup('solo');
    await editHotfix(fixture);
    fixture.componentRef.setInput('projectId', 'p-beacon');
    await until(fixture, () => expect(button(fixture, 'Simulate run')).toBeTruthy());
    expect(one(fixture, 'saio-flow-palette')).toBeNull();

    button(fixture, 'Simulate run').click();
    await until(fixture, () => expect(one(fixture, 'saio-run-bar')).not.toBeNull());
    fixture.componentRef.setInput('projectId', 'p-solo');
    await until(fixture, () => expect(one(fixture, 'saio-run-bar')).toBeNull());
  });

  it('starts a simulated run on a task and logs it', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'Simulate run').click();
    await until(fixture, () => expect(one(fixture, 'saio-run-bar')).not.toBeNull());
    button(fixture, 'Start').click();
    await until(fixture, () => expect(text(fixture)).toContain('Run started'));
    expect(button(fixture, 'Pause')).toBeTruthy();
    button(fixture, 'Pause').click();
    await until(fixture, () => expect(button(fixture, 'Resume')).toBeTruthy());
    button(fixture, 'Cancel').click();
    await until(fixture, () => expect(text(fixture)).toContain('Run cancelled'));
  });

  it('waits at the approval gate, then lets the person spawn and kill instances of a multiplied agent', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    try {
      const fixture = setup('solo');
      await ready(fixture);
      button(fixture, 'Simulate run').click();
      await until(fixture, () => expect(one(fixture, 'saio-run-bar')).not.toBeNull());
      button(fixture, 'Start').click();
      await until(fixture, () => expect(button(fixture, '4x')).toBeTruthy());
      button(fixture, '4x').click();

      // The plan approval holds the run until a person approves it.
      const advanceUntil = (done: () => boolean) => {
        for (let i = 0; i < 2000 && !done(); i++) {
          vi.advanceTimersByTime(100);
          fixture.detectChanges();
        }
        expect(done()).toBe(true);
      };
      advanceUntil(() => text(fixture).includes('Waiting for approval'));
      expect(text(fixture)).toContain('plan_approval is waiting for approval');
      expect(node(fixture, 'worker').classList).toContain('st-pending');
      button(fixture, 'Approve plan (simulated)').click();
      fixture.detectChanges();
      expect(text(fixture)).toContain('plan_approval approved (simulated)');

      // The worker spawns its instances one by one, within its limits.
      advanceUntil(() => /worker: instance 1 of \d spawned/.test(text(fixture)));
      main(fixture, 'worker').click();
      fixture.detectChanges();
      const spawn = button(fixture, 'Spawn +1 instance');
      const kill = button(fixture, 'Kill instance');
      expect(kill.disabled).toBe(false);
      kill.click();
      fixture.detectChanges();
      expect(text(fixture)).toContain('worker: instance 1 killed');
      expect(spawn.disabled).toBe(false);

      button(fixture, 'Cancel').click();
      fixture.detectChanges();
      expect(text(fixture)).toContain('Run cancelled');
      expect(button(fixture, 'Start again')).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it('cannot spawn another instance until a multiplied agent is selected', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    button(fixture, 'Simulate run').click();
    await until(fixture, () => expect(one(fixture, 'saio-run-bar')).not.toBeNull());
    button(fixture, 'Start').click();
    await until(fixture, () => expect(button(fixture, 'Spawn +1 instance')).toBeTruthy());
    expect(button(fixture, 'Spawn +1 instance').disabled).toBe(true);
    expect(button(fixture, 'Kill instance').disabled).toBe(true);
    expect(text(fixture)).toContain('Select a multiplied agent on the diagram');
  });
});
