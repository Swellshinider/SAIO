import { Component, computed, input, output } from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { layoutFlow } from '../../../core/flow/flow-layout';
import { SimRun } from '../../../core/flow/flow-simulation';
import { AgentProfile, FlowNode, WorkflowDefinitionInput } from '../../../core/models';
import { profileOf } from '../agents-util';

/** The accessible alternative to the diagram: the same steps as a table, one row per step. */
@Component({
  selector: 'saio-flow-table',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './flow-table.html',
  styleUrl: './flow-table.scss',
})
export class FlowTable {
  readonly projectId = input.required<string>();

  readonly flow = input.required<WorkflowDefinitionInput>();
  readonly profiles = input.required<AgentProfile[]>();
  readonly run = input<SimRun | null>(null);
  readonly selectedId = input<string | null>(null);
  readonly selectNode = output<string>();

  protected readonly rows = computed(() => {
    const stages = new Map(layoutFlow(this.flow()).nodes.map((n) => [n.id, n.stage]));
    const sim = new Map((this.run()?.nodes ?? []).map((n) => [n.id, n]));
    return this.flow().nodes.map((node: FlowNode) => ({
      node,
      stage: (stages.get(node.id) ?? 0) + 1,
      profile: profileOf(node, this.profiles()),
      status: sim.get(node.id)?.status ?? null,
    }));
  });
}
