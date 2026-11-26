import { LiveAnnouncer } from '@angular/cdk/a11y';
import { NgTemplateOutlet } from '@angular/common';
import {
  Component,
  DestroyRef,
  ElementRef,
  afterNextRender,
  computed,
  effect,
  inject,
  input,
  model,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AgentRun, WorkflowNode, WorkflowNodeStatus } from '../../../core/models';
import { ContextLevel, contextLevel, contextPercent, isCostReported } from '../context-usage';
import { L, PlacedNode, dependentsOf, layoutDiagram } from '../diagram-layout';
import { nodeTone } from '../state-tone';

type ViewMode = 'diagram' | 'list';

interface View {
  /** Zoom factor. */
  s: number;
  /** World origin, in viewport pixels. */
  tx: number;
  ty: number;
}

/** A node plus what the card shows about its agent run. */
interface Card {
  placed: PlacedNode;
  node: WorkflowNode;
  run: AgentRun | null;
  pct: number;
  level: ContextLevel;
}

const MIN_ZOOM = 0.25;
const MAX_ZOOM = 2;
const RESET_ZOOM = 0.85;
/** How much of the world must stay inside the viewport, in pixels. */
const KEEP = 80;
const DRAG_THRESHOLD = 5;
/** Below this width the list is the default view and the minimap is hidden. */
const NARROW = '(max-width: 719px)';

const STATUSES: readonly WorkflowNodeStatus[] = [
  'pending',
  'running',
  'waiting',
  'succeeded',
  'failed',
  'skipped',
];

const TYPE_ICONS: Record<string, string> = {
  agent: 'agent',
  orchestrator_decision: 'decision',
  human_approval: 'person',
  integration: 'merge',
  test_pipeline: 'test',
  review_pipeline: 'review',
  source_control: 'pr',
};

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/** An interactive, read-only view of a run's DAG: pan, zoom, minimap, keyboard navigation and a list alternative. */
@Component({
  selector: 'saio-workflow-diagram',
  imports: [NgTemplateOutlet, TranslocoPipe],
  templateUrl: './workflow-diagram.html',
  styleUrl: './workflow-diagram.scss',
  host: { '(document:keydown.escape)': 'onEscape($event)' },
})
export class WorkflowDiagram {
  readonly runId = input.required<string>();
  readonly nodes = input.required<WorkflowNode[]>();
  readonly agentRuns = input.required<AgentRun[]>();
  /** The parent owns the selection. The diagram writes it on click or keyboard and clears it with Esc. */
  readonly selectedId = model<string | null>(null);

  private readonly transloco = inject(TranslocoService);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly lang = toSignal(this.transloco.langChanges$);
  private readonly viewport = viewChild<ElementRef<HTMLElement>>('viewport');

  protected readonly geometry = L;
  protected readonly statuses = STATUSES;
  protected readonly tone = nodeTone;
  protected readonly legendTypes = Object.keys(TYPE_ICONS);
  protected readonly typeIcon = (type: string) => TYPE_ICONS[type] ?? 'agent';

  protected readonly mode = signal<ViewMode>(
    typeof matchMedia === 'function' && matchMedia(NARROW).matches ? 'list' : 'diagram',
  );
  protected readonly showStages = signal(true);
  protected readonly panning = signal(false);
  protected readonly animate = signal(false);
  protected readonly view = signal<View>({ s: RESET_ZOOM, tx: 0, ty: 0 });
  /** Viewport size in pixels. Zero until the viewport has a layout. */
  private readonly size = signal({ w: 0, h: 0 });

  protected readonly hoverId = signal<string | null>(null);
  protected readonly focusId = signal<string | null>(null);

  protected readonly layout = computed(() => layoutDiagram(this.nodes()));
  private readonly placedById = computed(() => new Map(this.layout().nodes.map((p) => [p.node.id, p])));
  private readonly dependents = computed(() => dependentsOf(this.nodes()));

  protected readonly cards = computed<Card[]>(() => {
    const runs = new Map(this.agentRuns().map((r) => [r.node_id, r]));
    return this.layout().nodes.map((placed) => {
      const run = runs.get(placed.node.id) ?? null;
      const pct = run ? contextPercent(run) : 0;
      return { placed, node: placed.node, run, pct, level: contextLevel(pct) };
    });
  });

  protected readonly zoomPercent = computed(() => Math.round(this.view().s * 100));
  protected readonly worldTransform = computed(() => {
    const { s, tx, ty } = this.view();
    return `translate(${tx}px, ${ty}px) scale(${s})`;
  });
  protected readonly viewBox = computed(() => {
    const { s, tx, ty } = this.view();
    const { w, h } = this.size();
    return { x: -tx / s, y: -ty / s, width: w / s, height: h / s };
  });

  /** Hover wins over focus, focus over selection. The node and its neighbours stay lit. */
  protected readonly activeId = computed(() => this.hoverId() ?? this.focusId() ?? this.selectedId());
  protected readonly related = computed(() => {
    const node = this.nodes().find((n) => n.id === this.activeId());
    return new Set(node ? [node.id, ...node.depends_on, ...(this.dependents().get(node.id) ?? [])] : []);
  });

  /** The one node in the tab order (roving tabindex). */
  protected readonly tabId = computed(() => {
    const nodes = this.nodes();
    const selected = this.selectedId();
    if (selected && this.placedById().has(selected)) return selected;
    return (nodes.find((n) => n.status === 'running') ?? nodes[0])?.id ?? null;
  });

  private drag: { id: number; x: number; y: number; tx: number; ty: number; moved: boolean } | null = null;
  private dragged = false;
  private initialized = false;

  constructor() {
    const destroyRef = inject(DestroyRef);
    afterNextRender(() => {
      // jsdom has no ResizeObserver and no layout. The first reset then waits for a real size.
      if (typeof ResizeObserver !== 'undefined') {
        const observer = new ResizeObserver(() => this.onResize());
        observer.observe(this.viewport()!.nativeElement);
        destroyRef.onDestroy(() => observer.disconnect());
      }
      this.onResize();
    });

    // Bring a node selected elsewhere (for example from the details panel) into view.
    effect(() => {
      const id = this.selectedId();
      const placed = id ? this.placedById().get(id) : undefined;
      if (placed) untracked(() => this.reveal(placed));
    });
  }

  // ---- text ----

  private t(key: string, params?: Record<string, unknown>): string {
    return this.transloco.translate(key, params);
  }

  protected money(value: number): string {
    return new Intl.NumberFormat(this.lang(), { style: 'currency', currency: 'USD' }).format(value);
  }

  /** "$1.27", "Not reported" for a subscription client, or a dash while no cost is known. */
  protected costText(card: Card): string {
    if (!card.run) return '';
    if (!isCostReported(card.run)) return this.t('workflows.diagram.notReported');
    return card.run.cost_usd === null ? '—' : this.money(card.run.cost_usd);
  }

  /** "74% near limit" for a warning, "93% critical" for a critical level, a plain percent otherwise. */
  protected contextText(card: Card): string {
    return card.level === 'ok' ? `${card.pct}%` : this.levelLabel(card);
  }

  protected levelLabel(card: Card): string {
    return this.t(`workflows.diagram.contextLevels.${card.level}`, { percent: card.pct });
  }

  protected tableContext(card: Card): string {
    if (!card.run) return '—';
    return card.run.context_used > 0 ? this.levelLabel(card) : this.t('workflows.diagram.notStarted');
  }

  protected note(card: Card): string {
    return this.t(card.node.role === null ? 'workflows.diagram.noAgent' : 'workflows.diagram.notStarted');
  }

  protected nodeLabel(card: Card): string {
    const { node, run } = card;
    const type = this.t(`workflows.nodeTypes.${node.node_type}`);
    const cost = this.costText(card);
    const deps = node.depends_on.join(', ') || this.t('workflows.diagram.dependsNothing');
    return [
      this.t('workflows.diagram.nodeName', { title: node.role ?? type, id: node.id }),
      type,
      this.t('workflows.diagram.nodeState', { status: this.t(`workflows.nodeStatus.${node.status}`) }),
      run ? this.t('workflows.diagram.nodeContext', { level: this.levelLabel(card) }) : this.note(card),
      run
        ? this.t('workflows.diagram.nodeCost', {
            cost: cost === '—' ? this.t('workflows.diagram.costNone') : cost,
          })
        : null,
      this.t('workflows.diagram.nodeDepends', { deps }),
    ]
      .filter(Boolean)
      .join('. ');
  }

  protected edgesDescription(): string {
    const edges = this.layout().edges.map((e) => this.t('workflows.diagram.edgeItem', { from: e.from, to: e.to }));
    return this.t('workflows.diagram.graphDescription', {
      nodes: this.nodes().length,
      stages: this.layout().stages.length,
      edges: edges.join('; ') || this.t('workflows.diagram.edgesNone'),
    });
  }

  // ---- selection and keyboard ----

  protected select(id: string, focus = false): void {
    this.selectedId.set(id);
    const node = this.placedById().get(id)?.node;
    if (node) {
      this.announcer.announce(
        this.t('workflows.diagram.selected', { id, status: this.t(`workflows.nodeStatus.${node.status}`) }),
      );
    }
    if (focus && this.mode() === 'diagram') this.nodeElement(id)?.focus({ preventScroll: true });
  }

  protected onNodeClick(id: string): void {
    if (!this.dragged) this.select(id);
  }

  protected onNodeFocus(id: string): void {
    this.focusId.set(id);
    // Tabbing to an off-screen node must not leave it hidden, nor scroll the clipped viewport.
    const placed = this.placedById().get(id);
    if (placed) this.reveal(placed);
  }

  /** Esc closes the open legend and returns focus to its button, without clearing the selection. */
  protected closeLegend(legend: HTMLDetailsElement, event: Event): void {
    if (!legend.open) return;
    event.stopPropagation();
    legend.open = false;
    legend.querySelector('summary')?.focus();
  }

  protected onEscape(event: Event): void {
    const target = event.target as Element | null;
    if (this.selectedId() !== null && !target?.closest?.('select, input, textarea')) this.selectedId.set(null);
  }

  /** Right and left follow dependents and dependencies, up and down move inside the stage. */
  protected onNodeKey(event: KeyboardEvent, from: PlacedNode): void {
    const column = this.layout().stages[from.stage];
    const nearest = (ids: readonly string[]) =>
      ids
        .flatMap((id) => this.placedById().get(id) ?? [])
        .sort((a, b) => Math.abs(a.y - from.y) - Math.abs(b.y - from.y))[0];
    const nodes = this.layout().nodes;
    const moves: Record<string, () => PlacedNode | undefined> = {
      ArrowRight: () => nearest(this.dependents().get(from.node.id) ?? []),
      ArrowLeft: () => nearest(from.node.depends_on),
      ArrowDown: () => column[column.indexOf(from) + 1],
      ArrowUp: () => column[column.indexOf(from) - 1],
      Home: () => nodes[0],
      End: () => nodes[nodes.length - 1],
    };
    const target = moves[event.key]?.();
    if (target) {
      event.preventDefault();
      this.select(target.node.id, true);
    }
  }

  /** Zoom keys work anywhere inside the diagram. Arrows pan only when the viewport itself has focus. */
  protected onDiagramKey(event: KeyboardEvent): void {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const key = event.key;
    if (key === '+' || key === '=') this.zoomBy(1.25);
    else if (key === '-' || key === '_') this.zoomBy(0.8);
    else if (key === '0') this.reset();
    else if (event.target === this.viewport()?.nativeElement && key.startsWith('Arrow')) {
      event.preventDefault();
      const { s, tx, ty } = this.view();
      const step: Record<string, [number, number]> = {
        ArrowLeft: [48, 0],
        ArrowRight: [-48, 0],
        ArrowUp: [0, 48],
        ArrowDown: [0, -48],
      };
      const [dx, dy] = step[key] ?? [0, 0];
      this.commit({ s, tx: tx + dx, ty: ty + dy });
    }
  }

  // ---- view transform ----

  protected zoomBy(factor: number): void {
    const { w, h } = this.measure();
    this.zoomAt(w / 2, h / 2, this.view().s * factor);
  }

  protected reset(): void {
    const nodes = this.nodes();
    const target =
      nodes.find((n) => n.id === this.selectedId()) ??
      nodes.find((n) => n.status === 'running') ??
      nodes.find((n) => n.status === 'waiting' || n.status === 'failed') ??
      nodes[0];
    const placed = target ? this.placedById().get(target.id) : undefined;
    this.view.update((v) => ({ ...v, s: RESET_ZOOM }));
    if (placed) this.centerAt(placed.x + L.W / 2, placed.y + L.H / 2);
    else this.commit({ s: RESET_ZOOM, tx: 0, ty: 0 });
  }

  protected fit(): void {
    const { w, h } = this.measure();
    const { width, height } = this.layout();
    const s = clamp(Math.min((w - 24) / width, (h - 24) / height), MIN_ZOOM, 1.2);
    this.commit({ s, tx: (w - width * s) / 2, ty: (h - height * s) / 2 }, true);
  }

  private zoomAt(cx: number, cy: number, scale: number): void {
    const { s, tx, ty } = this.view();
    const next = clamp(scale, MIN_ZOOM, MAX_ZOOM);
    this.commit({ s: next, tx: cx - ((cx - tx) * next) / s, ty: cy - ((cy - ty) * next) / s });
  }

  private centerAt(x: number, y: number, animate = true): void {
    const { w, h } = this.measure();
    const { s } = this.view();
    this.commit({ s, tx: w / 2 - x * s, ty: h / 2 - y * s }, animate);
  }

  private reveal(placed: PlacedNode): void {
    const el = this.viewport()?.nativeElement;
    if (!el || this.mode() !== 'diagram' || !el.clientWidth) return;
    const { s, tx, ty } = untracked(this.view);
    const margin = 24;
    const left = tx + placed.x * s;
    const top = ty + placed.y * s;
    if (
      left < margin ||
      top < margin ||
      left + L.W * s > el.clientWidth - margin ||
      top + L.H * s > el.clientHeight - margin
    ) {
      this.centerAt(placed.x + L.W / 2, placed.y + L.H / 2);
    }
  }

  private measure(): { w: number; h: number } {
    const el = this.viewport()?.nativeElement;
    const size = { w: el?.clientWidth ?? 0, h: el?.clientHeight ?? 0 };
    this.size.set(size);
    return size;
  }

  /** Applies a view, keeping at least `KEEP` pixels of the world inside the viewport. */
  private commit(next: View, animate = false): void {
    const { w, h } = this.measure();
    const { width, height } = this.layout();
    this.animate.set(animate);
    this.view.set({
      s: next.s,
      tx: clamp(next.tx, KEEP - width * next.s, w - KEEP),
      ty: clamp(next.ty, KEEP - height * next.s, h - KEEP),
    });
  }

  private onResize(): void {
    const el = this.viewport()?.nativeElement;
    if (this.mode() !== 'diagram' || !el?.clientWidth) return;
    if (this.initialized) this.commit(this.view());
    else {
      this.initialized = true;
      this.reset();
    }
  }

  // ---- pointer ----

  protected onWheel(event: WheelEvent): void {
    event.preventDefault();
    const box = this.viewport()!.nativeElement.getBoundingClientRect();
    this.zoomAt(
      event.clientX - box.left,
      event.clientY - box.top,
      this.view().s * Math.exp(-event.deltaY * 0.0015),
    );
  }

  protected onPointerDown(event: PointerEvent): void {
    if (event.button !== 0 || (event.target as Element).closest('.minimap')) return;
    const { tx, ty } = this.view();
    this.drag = { id: event.pointerId, x: event.clientX, y: event.clientY, tx, ty, moved: false };
  }

  protected onPointerMove(event: PointerEvent): void {
    const drag = this.drag;
    if (!drag || event.pointerId !== drag.id) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!drag.moved) {
      if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      drag.moved = true;
      this.viewport()!.nativeElement.setPointerCapture(event.pointerId);
      this.panning.set(true);
    }
    this.commit({ s: this.view().s, tx: drag.tx + dx, ty: drag.ty + dy });
  }

  protected endDrag(): void {
    if (this.drag?.moved) {
      // The click that ends a drag must not select the node under the pointer.
      this.dragged = true;
      setTimeout(() => (this.dragged = false));
    }
    this.drag = null;
    this.panning.set(false);
  }

  /** Focus can scroll the clipped viewport natively. The transform is the only source of position. */
  protected onViewportScroll(event: Event): void {
    const el = event.target as HTMLElement;
    el.scrollLeft = 0;
    el.scrollTop = 0;
  }

  protected onMinimapDown(event: PointerEvent): void {
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
    this.moveFromMinimap(event);
  }

  protected onMinimapMove(event: PointerEvent): void {
    if ((event.currentTarget as Element).hasPointerCapture(event.pointerId)) this.moveFromMinimap(event);
  }

  private moveFromMinimap(event: PointerEvent): void {
    const box = (event.currentTarget as Element).getBoundingClientRect();
    const { width, height } = this.layout();
    this.centerAt(
      ((event.clientX - box.left) / box.width) * width,
      ((event.clientY - box.top) / box.height) * height,
      false,
    );
  }

  private nodeElement(id: string): HTMLElement | undefined {
    const nodes = this.viewport()?.nativeElement.querySelectorAll<HTMLElement>('.node');
    return [...(nodes ?? [])].find((el) => el.dataset['id'] === id);
  }
}
