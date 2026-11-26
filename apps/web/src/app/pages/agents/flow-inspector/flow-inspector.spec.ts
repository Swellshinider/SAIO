import { ComponentFixture, TestBed } from '@angular/core/testing';
import { AgentProfile, FlowNode, WorkflowDefinitionInput } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { FlowInspector } from './flow-inspector';

interface Harness {
  fixture: ComponentFixture<FlowInspector>;
  flow: WorkflowDefinitionInput;
  nodePatches: { id: string; patch: Partial<FlowNode> }[];
  flowPatches: Partial<WorkflowDefinitionInput>[];
}

async function setup(selectedId: string | null): Promise<Harness> {
  TestBed.configureTestingModule({ imports: [FlowInspector], providers: [provideTestTransloco(), provideMockApi('solo')] });
  const api = TestBed.inject(SaioApi);
  const [definition, profiles]: [WorkflowDefinitionInput, AgentProfile[]] = await Promise.all([
    api.getWorkflowDefinition('p-solo', 'wf-software-change'),
    api.listAgentProfiles('p-solo'),
  ]);
  const fixture = TestBed.createComponent(FlowInspector);
  fixture.componentRef.setInput('flow', definition);
  fixture.componentRef.setInput('profiles', profiles);
  fixture.componentRef.setInput('selectedId', selectedId);
  const harness: Harness = { fixture, flow: definition, nodePatches: [], flowPatches: [] };
  fixture.componentInstance.patchNode.subscribe((p) => harness.nodePatches.push(p));
  fixture.componentInstance.patchFlow.subscribe((p) => harness.flowPatches.push(p));
  fixture.detectChanges();
  return harness;
}

const input = (f: ComponentFixture<unknown>, id: string) => root(f).querySelector(`#${id}`) as HTMLInputElement;

function change(el: HTMLInputElement | HTMLSelectElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('change'));
}

afterEach(() => sessionStorage.clear());

describe('Flow inspector', () => {
  it('asks for a selection when nothing is selected', async () => {
    const { fixture } = await setup(null);
    expect(text(fixture)).toContain('Select a step on the diagram to edit it.');
  });

  it('shows the spawn settings and limits of a multiplied agent', async () => {
    const { fixture } = await setup('worker');
    expect(input(fixture, 'insp-max').value).toBe('4');
    expect(text(fixture)).toContain('4 per profile, 6 per flow and 8 per project');
  });

  it('keeps the concurrency cap with the maximum when it was equal to it', async () => {
    const { fixture, nodePatches } = await setup('worker');
    change(input(fixture, 'insp-max'), '3');
    expect(nodePatches).toEqual([
      { id: 'worker', patch: { spawn: { policy: 'per_plan_item', min_instances: 1, max_instances: 3, concurrency_cap: 3 } } },
    ]);
  });

  it('raises the maximum when the minimum goes above it', async () => {
    const { fixture, nodePatches } = await setup('explorer');
    change(input(fixture, 'insp-min'), '5');
    expect(nodePatches[0].patch.spawn).toMatchObject({ min_instances: 5, max_instances: 5 });
  });

  it('changes the spawn policy', async () => {
    const { fixture, nodePatches } = await setup('explorer');
    const radios = [...root(fixture).querySelectorAll<HTMLInputElement>('input[name="spawn-policy"]')];
    expect(radios.map((r) => r.value)).toEqual(['fixed', 'orchestrator', 'per_plan_item', 'conditional']);
    expect(radios.find((r) => r.checked)?.value).toBe('orchestrator');
    radios[0].click();
    expect(nodePatches[0].patch.spawn).toMatchObject({ policy: 'fixed' });
  });

  it('locks writing for a read-only role until the override word is typed', async () => {
    const { fixture, nodePatches } = await setup('planner');
    expect(text(fixture)).toContain('The planner role is read-only by default.');
    const unlock = button(fixture, 'Unlock');
    expect(unlock.disabled).toBe(true);
    const typed = input(fixture, 'insp-override');
    typed.value = 'override me';
    typed.dispatchEvent(new Event('input'));
    await until(fixture, () => expect(button(fixture, 'Unlock').disabled).toBe(true));
    typed.value = 'OVERRIDE';
    typed.dispatchEvent(new Event('input'));
    await until(fixture, () => expect(button(fixture, 'Unlock').disabled).toBe(false));
    button(fixture, 'Unlock').click();
    expect(nodePatches).toEqual([{ id: 'planner', patch: { write_override: true } }]);
  });

  it('says a worker runs in its own isolated worktree', async () => {
    const { fixture } = await setup('worker');
    expect(text(fixture)).toContain('Concurrent workers never share a checkout.');
    expect(text(fixture)).not.toContain('read-only by default');
  });

  it('edits the expiry of an approval gate', async () => {
    const { fixture, nodePatches } = await setup('plan_approval');
    change(input(fixture, 'insp-expiry'), '48');
    expect(nodePatches[0].patch.config).toEqual({ expiry_hours: 48 });
  });

  it('connects the selected step to another one without the pointer', async () => {
    const { fixture, flow } = await setup('integrator');
    const requests: { from: string; to: string; rework: boolean }[] = [];
    fixture.componentInstance.connectNodes.subscribe((r) => requests.push(r));
    const target = flow.nodes.find((n) => n.id !== 'integrator')!.id;
    const select = root(fixture).querySelector('#insp-connect') as HTMLSelectElement;
    expect(select.options.length).toBe(flow.nodes.length);
    expect((button(fixture, 'Connect') as HTMLButtonElement).disabled).toBe(true);
    change(select, target);
    fixture.detectChanges();
    button(fixture, 'Connect').click();
    button(fixture, 'Add as rework loop').click();
    expect(requests).toEqual([
      { from: 'integrator', to: target, rework: false },
      { from: 'integrator', to: target, rework: true },
    ]);
  });

  it('edits the flow settings, with the rework limit marked as required', async () => {
    const { fixture, flow, flowPatches } = await setup('worker');
    button(fixture, 'Flow').click();
    await until(fixture, () => expect(input(fixture, 'flow-loops')).not.toBeNull());
    expect(text(fixture)).toContain('Rework loops are bounded.');
    change(input(fixture, 'flow-loops'), '5');
    expect(flowPatches).toEqual([{ settings: { ...flow.settings, max_rework_loops: 5 } }]);
    expect(text(fixture)).toContain('Project ceiling: 8 agents.');
  });
});
