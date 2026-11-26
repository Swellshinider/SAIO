import { NgTemplateOutlet } from '@angular/common';
import { Component, ElementRef, computed, effect, inject, input, output, viewChild } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  AgentRun,
  Artifact,
  ContextBreakdown,
  WorkflowFailure,
  WorkflowNode,
  WorkflowNodeStatus,
} from '../../../core/models';
import { contextLevel, contextPercent } from '../context-usage';
import { levelTone, nodeTone } from '../state-tone';

/** Node types whose "no agent" note has its own text; any other agent-less node gets a generic one. */
const NO_AGENT_NOTES: readonly string[] = ['human_approval', 'test_pipeline', 'review_pipeline', 'source_control'];

/** Segment order and the opacity that tells them apart in the context bar (not by colour alone). */
const SEGMENTS: readonly { key: keyof ContextBreakdown; opacity: number }[] = [
  { key: 'system_instructions', opacity: 1 },
  { key: 'repository_context', opacity: 0.72 },
  { key: 'tool_results', opacity: 0.5 },
  { key: 'conversation', opacity: 0.3 },
];

const TYPE_ICONS: Record<string, string> = {
  agent: 'M3 5h10v7H3zM8 5V3M6 8.5h.01M10 8.5h.01',
  orchestrator_decision: 'M4 3v10M4 8h5a3 3 0 0 0 3-3V3',
  dynamic_fanout: 'M8 13V8M8 8L3 3M8 8l5-5',
  human_approval: 'M8 8a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM3 14c0-3 2.2-4.5 5-4.5s5 1.5 5 4.5',
  dynamic_dag: 'M3 3h3v3H3zM10 3h3v3h-3zM6.5 12h3v-3h-3zM4.5 6v2h7V6M8 8v1',
  integration: 'M4 3v6a3 3 0 0 0 3 3h5M10 10l2 2-2 2',
  test_pipeline: 'M6 2h4M7 2v4L3 13h10L9 6V2',
  review_pipeline:
    'M1 8s2.5-5 7-5 7 5 7 5-2.5 5-7 5-7-5-7-5zM8 6a2 2 0 1 0 0 4 2 2 0 0 0 0-4z',
  source_control: 'M2 8h4M10 8h4M8 6a2 2 0 1 0 0 4 2 2 0 0 0 0-4z',
};

interface ActivityBox {
  key: 'filesRead' | 'filesWritten' | 'commands';
  count: number;
  recent: string[];
}

@Component({
  selector: 'saio-agent-details',
  imports: [NgTemplateOutlet, RouterLink, TranslocoPipe],
  templateUrl: './agent-details.html',
  styleUrl: './agent-details.scss',
})
export class AgentDetails {
  readonly node = input.required<WorkflowNode | null>();
  readonly nodes = input.required<WorkflowNode[]>();
  readonly agentRuns = input.required<AgentRun[]>();
  readonly failures = input.required<WorkflowFailure[]>();
  readonly artifacts = input<Artifact[]>([]);
  readonly artifactPath = input<string[]>([]);

  /** A dependency chip was clicked. */
  readonly selectNode = output<string>();
  /** The "Clear selection" button was clicked. */
  readonly cleared = output<void>();

  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);
  private readonly panel = viewChild<ElementRef<HTMLElement>>('panel');

  protected readonly tone = nodeTone;
  protected readonly levelTone = levelTone;

  constructor() {
    // A new selection starts at the top of the panel.
    effect(() => {
      this.node();
      const el = this.panel()?.nativeElement;
      if (el) el.scrollTop = 0;
    });
  }

  protected typeIcon(type: string): string {
    return TYPE_ICONS[type] ?? TYPE_ICONS['agent'];
  }

  /** The agent run that executes the selected node, when one exists. */
  protected readonly run = computed(() => {
    const node = this.node();
    return node ? (this.agentRuns().find((r) => r.node_id === node.id) ?? null) : null;
  });

  protected artifactId(hash: string): string | undefined {
    const runId = this.run()?.id;
    return this.artifacts().find((artifact) => artifact.agent_run_id === runId && artifact.content_hash === hash)?.id;
  }

  protected readonly failure = computed(() => {
    const node = this.node();
    return node ? (this.failures().find((f) => f.node_id === node.id) ?? null) : null;
  });

  /** For a skipped node: the failed ancestor (nearest first) that caused the skip. */
  protected readonly blockedBy = computed(() => {
    const node = this.node();
    if (node?.status !== 'skipped') return null;
    const byId = new Map(this.nodes().map((n) => [n.id, n]));
    const seen = new Set<string>();
    const queue = [...node.depends_on];
    while (queue.length > 0) {
      const ancestor = byId.get(queue.shift() as string);
      if (!ancestor || seen.has(ancestor.id)) continue;
      seen.add(ancestor.id);
      if (ancestor.status === 'failed') return ancestor.id;
      queue.push(...ancestor.depends_on);
    }
    return null;
  });

  protected readonly noAgentNote = computed(() => {
    const type = this.node()?.node_type ?? '';
    return NO_AGENT_NOTES.includes(type) ? type : 'other';
  });

  protected readonly dependsOn = computed(() => this.chips(this.node()?.depends_on ?? []));

  protected readonly unblocks = computed(() => {
    const id = this.node()?.id;
    return this.chips(this.nodes().filter((n) => id !== undefined && n.depends_on.includes(id)).map((n) => n.id));
  });

  protected readonly context = computed(() => {
    const run = this.run();
    if (!run) return null;
    const percent = contextPercent(run);
    const level = contextLevel(percent);
    const window = run.context_window;
    return {
      percent,
      level,
      segments: SEGMENTS.map(({ key, opacity }) => ({
        key,
        opacity,
        tokens: run.context_breakdown[key],
        width: window > 0 ? Math.min(100, (run.context_breakdown[key] / window) * 100) : 0,
      })),
    };
  });

  protected readonly boxes = computed<ActivityBox[]>(() => {
    const activity = this.run()?.activity;
    if (!activity) return [];
    return [
      { key: 'filesRead', ...activity.files_read },
      { key: 'filesWritten', ...activity.files_written },
      { key: 'commands', ...activity.commands },
    ];
  });

  protected readonly duration = computed(() => {
    const run = this.run();
    if (!run?.finished_at) return null;
    return this.formatDuration((Date.parse(run.finished_at) - Date.parse(run.started_at)) / 1000);
  });

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'medium' }).format(
      new Date(iso),
    );
  }

  protected formatNumber(value: number): string {
    return new Intl.NumberFormat(this.lang()).format(value);
  }

  private chips(ids: string[]): { id: string; status: WorkflowNodeStatus }[] {
    const byId = new Map(this.nodes().map((n) => [n.id, n]));
    return ids.flatMap((id) => {
      const node = byId.get(id);
      return node ? [{ id, status: node.status }] : [];
    });
  }

  /** "1 h 2 min 3 s" in the active language, from Intl unit formatting. */
  private formatDuration(totalSeconds: number): string {
    const seconds = Math.max(0, Math.round(totalSeconds));
    const parts: [number, string][] = [
      [Math.floor(seconds / 3600), 'hour'],
      [Math.floor((seconds % 3600) / 60), 'minute'],
      [seconds % 60, 'second'],
    ];
    const shown = parts.filter(([value]) => value > 0);
    return (shown.length > 0 ? shown : [[0, 'second'] as [number, string]])
      .map(([value, unit]) =>
        new Intl.NumberFormat(this.lang(), { style: 'unit', unit, unitDisplay: 'short' }).format(value),
      )
      .join(' ');
  }
}
