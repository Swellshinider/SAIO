import { Component, computed, input, output, signal } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { AgentProfile } from '../../../core/models';
import { CONTROL_KINDS, EdgeRef, KIND_ICONS, PaletteItem } from '../flow-types';

const DND_TYPE = 'application/x-saio-flow-item';

/** Steps the person can add: every enabled agent profile and the control steps. Click, press Enter or drag onto the canvas. */
@Component({
  selector: 'saio-flow-palette',
  imports: [TranslocoPipe],
  templateUrl: './flow-palette.html',
  styleUrl: './flow-palette.scss',
})
export class FlowPalette {
  readonly profiles = input.required<AgentProfile[]>();
  /** The edge a step will be inserted on, when the person pressed "+" on an edge. */
  readonly insertTarget = input<EdgeRef | null>(null);
  /** The node a click adds a step after, or `null` for an unconnected step. */
  readonly afterId = input<string | null>(null);

  readonly add = output<PaletteItem>();
  readonly cancelInsert = output<void>();

  protected readonly query = signal('');
  protected readonly icons = KIND_ICONS;

  protected readonly agents = computed(() => {
    const query = this.query().trim().toLowerCase();
    return this.profiles()
      .filter((p) => p.enabled && (!query || `${p.name} ${p.role}`.toLowerCase().includes(query)))
      .map((p) => ({ profile: p, item: { kind: 'agent', profileId: p.id } as PaletteItem }));
  });

  protected readonly controls = computed(() => {
    const query = this.query().trim().toLowerCase();
    return CONTROL_KINDS.filter((k) => !query || k.replace(/_/g, ' ').includes(query)).map((kind) => ({
      kind,
      item: { kind, profileId: null } as PaletteItem,
    }));
  });

  protected dragStart(event: DragEvent, item: PaletteItem): void {
    event.dataTransfer?.setData(DND_TYPE, JSON.stringify(item));
    if (event.dataTransfer) event.dataTransfer.effectAllowed = 'copy';
  }
}
