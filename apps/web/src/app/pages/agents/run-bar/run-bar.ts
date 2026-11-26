import { Component, computed, input, model, output, signal } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { SimBlock, SimRun, canKill, canSpawn } from '../../../core/flow/flow-simulation';
import { WorkflowDefinitionInput } from '../../../core/models';

export const SPEEDS = [1, 2, 4] as const;
export type Speed = (typeof SPEEDS)[number];

const TONES: Record<string, string> = { running: 'badge--info', paused: 'badge--warning', waiting_approval: 'badge--warning', completed: 'badge--success' };

/** Controls and log of a simulated run. Nothing here executes anything. */
@Component({
  selector: 'saio-run-bar',
  imports: [TranslocoPipe],
  templateUrl: './run-bar.html',
  styleUrl: './run-bar.scss',
})
export class RunBar {
  readonly run = input<SimRun | null>(null);
  readonly flow = input.required<WorkflowDefinitionInput>();
  /** Titles of the sample tasks a run can be started on. */
  readonly tasks = input.required<string[]>();
  readonly selectedId = input<string | null>(null);
  readonly speed = model<Speed>(1);

  readonly start = output<number>();
  readonly pauseRun = output<void>();
  readonly resumeRun = output<void>();
  readonly cancelRun = output<void>();
  readonly approve = output<void>();
  readonly spawn = output<string>();
  readonly kill = output<string>();

  protected readonly speeds = SPEEDS;
  protected readonly taskIndex = signal(0);

  protected readonly live = computed(() => {
    const state = this.run()?.state;
    return state === 'running' || state === 'paused' || state === 'waiting_approval';
  });

  protected readonly selectedMulti = computed(() => {
    const node = this.flow().nodes.find((n) => n.id === this.selectedId());
    return node && node.spawn.max_instances > 1 ? node : null;
  });

  protected readonly spawnBlock = computed<SimBlock | null>(() => {
    const run = this.run();
    const id = this.selectedId();
    return run && id ? canSpawn(run, this.flow(), id) : 'NOT_RUNNING';
  });
  protected readonly killBlock = computed<SimBlock | null>(() => {
    const run = this.run();
    const id = this.selectedId();
    return run && id ? canKill(run, this.flow(), id) : 'NOT_RUNNING';
  });

  /** Newest first. */
  protected readonly events = computed(() => [...(this.run()?.events ?? [])].reverse());

  protected tone(state: string): string {
    return TONES[state] ?? 'badge--neutral';
  }

  protected elapsed(ms: number): string {
    const total = Math.floor(ms / 1000);
    return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`;
  }
}
