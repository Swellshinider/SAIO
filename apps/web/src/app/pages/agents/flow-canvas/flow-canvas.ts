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
  output,
  signal,
  untracked,
  viewChild,
} from '@angular/core';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { FLOW_L, FlowLayoutEdge, FlowLayoutInstance, FlowLayoutNode, layoutFlow } from '../../../core/flow/flow-layout';
import { FlowIssue } from '../../../core/flow/flow-validation';
import { SimNode, SimRun } from '../../../core/flow/flow-simulation';
import { AgentProfile, FlowNode, WorkflowDefinitionInput } from '../../../core/models';
import { FlowLegend } from '../flow-legend/flow-legend';
import { FlowMinimap } from '../flow-minimap/flow-minimap';
import { SummaryText, instanceLetter, isMultiplied, permissionSummary, profileOf } from '../agents-util';
import { CanvasMode, EdgeRef, KIND_ICONS, PaletteItem } from '../flow-types';

interface View {
  /** Zoom factor. */
  s: number;
  /** World origin, in viewport pixels. */
  tx: number;
  ty: number;
}

interface InstanceCard {
  layout: FlowLayoutInstance;
  letter: string;
  /** Simulation status of the instance, `pending` before it spawns, `null` outside a simulation. */
  status: string | null;
}

/** A node plus everything its card shows. */
interface Card {
  layout: FlowLayoutNode;
  node: FlowNode;
  profile: AgentProfile | null;
  /** An agent node whose profile is not set or does not exist. */
  missing: boolean;
  multiplied: boolean;
  expanded: boolean;
  sim: SimNode | null;
  severity: 'error' | 'warning' | null;
  summary: SummaryText | null;
  instances: InstanceCard[];
}

const MIN_ZOOM = 0.25;
const MAX_ZOOM = 2;
/** How much of the world must stay inside the viewport, in pixels. */
const KEEP = 80;
const DRAG_THRESHOLD = 5;
const START_ZOOM = 0.8;
const DND_TYPE = 'application/x-saio-flow-item';

/** Badge tone of a simulated status or a validation severity; anything else is neutral. */
const TONES: Record<string, string> = {
  running: 'badge--info',
  waiting: 'badge--warning',
  succeeded: 'badge--success',
  failed: 'badge--danger',
  warning: 'badge--warning',
  error: 'badge--danger',
};

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/**
 * An interactive diagram of a flow: pan, zoom, minimap, keyboard navigation, multiplied agents that
 * expand into their instances, and, in edit mode, ports to draw connections and a drop target for
 * palette items. It never changes the flow: it reports what the person did.
 */
@Component({
  selector: 'saio-flow-canvas',
  imports: [NgTemplateOutlet, TranslocoPipe, FlowLegend, FlowMinimap],
  templateUrl: './flow-canvas.html',
  styleUrl: './flow-canvas.scss',
})
export class FlowCanvas {
  readonly flowId = input.required<string>();
  readonly flow = input.required<WorkflowDefinitionInput>();
  readonly profiles = input.required<AgentProfile[]>();
  readonly mode = input<CanvasMode>('view');
  readonly run = input<SimRun | null>(null);
  readonly issues = input<FlowIssue[]>([]);

  readonly selectedId = model<string | null>(null);
  readonly selectedEdge = model<EdgeRef | null>(null);
  readonly expanded = model<ReadonlySet<string>>(new Set());

  /** A view-mode click on an agent asks to open its configuration. */
  readonly openProfile = output<string>();
  /** A connection drawn from an output port. `rework` when Shift was held. */
  readonly connectNodes = output<{ from: string; to: string; rework: boolean }>();
  readonly dropItem = output<{ item: PaletteItem; afterId: string | null; edge: EdgeRef | null }>();
  readonly insertOnEdge = output<EdgeRef>();
  readonly removeEdge = output<EdgeRef>();
  readonly removeSelected = output<void>();

  private readonly transloco = inject(TranslocoService);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly viewport = viewChild<ElementRef<HTMLElement>>('viewport');

  protected readonly geometry = FLOW_L;
  protected readonly icon = (kind: string) => KIND_ICONS[kind as keyof typeof KIND_ICONS] ?? 'agent';

  protected readonly showStages = signal(true);
  protected readonly panning = signal(false);
  protected readonly animate = signal(false);
  protected readonly view = signal<View>({ s: 0.85, tx: 0, ty: 0 });
  private readonly size = signal({ w: 0, h: 0 });

  protected readonly hoverId = signal<string | null>(null);
  protected readonly focusId = signal<string | null>(null);
  /** An edge being drawn from an output port, in world pixels. */
  protected readonly linking = signal<{ from: string; x: number; y: number } | null>(null);
  protected readonly dropTarget = signal<string | null>(null);

  protected readonly layout = computed(() => layoutFlow(this.flow(), this.expanded()));
  private readonly layoutById = computed(() => new Map(this.layout().nodes.map((n) => [n.id, n])));
  private readonly nodeById = computed(() => new Map(this.flow().nodes.map((n) => [n.id, n])));

  protected readonly simulating = computed(() => this.run() !== null);

  protected readonly cards = computed<Card[]>(() => {
    const profiles = this.profiles();
    const sim = new Map((this.run()?.nodes ?? []).map((n) => [n.id, n]));
    const severity = new Map<string, 'error' | 'warning'>();
    for (const issue of this.issues()) {
      if (!issue.node_id) continue;
      if (issue.severity === 'error' || !severity.has(issue.node_id)) severity.set(issue.node_id, issue.severity);
    }
    return this.layout().nodes.flatMap((layout) => {
      const node = this.nodeById().get(layout.id);
      if (!node) return [];
      const profile = profileOf(node, profiles);
      const state = sim.get(node.id) ?? null;
      return [
        {
          layout,
          node,
          profile,
          missing: node.kind === 'agent' && !profile,
          multiplied: isMultiplied(node),
          expanded: layout.instances.length > 0,
          sim: state,
          severity: severity.get(node.id) ?? null,
          summary: profile ? permissionSummary(profile.permissions) : null,
          instances: layout.instances.map((instance) => ({
            layout: instance,
            letter: instanceLetter(instance.index),
            status: this.run() ? (state?.instances.find((i) => i.index === instance.index)?.status ?? 'pending') : null,
          })),
        },
      ];
    });
  });

  protected readonly edges = computed(() =>
    this.layout().edges.map((edge) => {
      const target = this.run()?.nodes.find((n) => n.id === edge.to);
      const selected = this.selectedEdge();
      return {
        edge,
        status: this.run() ? (target?.status ?? 'pending') : 'idle',
        selected: !!selected && selected.from === edge.from && selected.to === edge.to && selected.rework === edge.rework,
        mid: this.edgeMid(edge),
      };
    }),
  );

  protected readonly zoomPercent = computed(() => Math.round(this.view().s * 100));
  protected readonly worldTransform = computed(() => {
    const { s, tx, ty } = this.view();
    return `translate(${tx}px, ${ty}px) scale(${s})`;
  });
  protected readonly viewBox = computed(() => {
    const { s, tx, ty } = this.view();
    const { w, h } = this.size();
    return { x: -tx / s, y: -ty / s, w: w / s, h: h / s };
  });
  protected readonly boxes = computed(() => this.layout().nodes.map((n) => n.box));

  /** Hover wins over focus, focus over selection. The node and its neighbours stay lit. */
  protected readonly activeId = computed(() => this.hoverId() ?? this.focusId() ?? this.selectedId());
  protected readonly related = computed(() => {
    const id = this.activeId();
    const related = new Set<string>(id ? [id] : []);
    for (const node of this.flow().nodes) {
      if (node.id === id) node.depends_on.forEach((d) => related.add(d));
      if (id && node.depends_on.includes(id)) related.add(node.id);
    }
    return related;
  });

  /** The one node in the tab order (roving tabindex). */
  protected readonly tabId = computed(() => {
    const nodes = this.flow().nodes;
    const selected = this.selectedId();
    if (selected && this.layoutById().has(selected)) return selected;
    return nodes[0]?.id ?? null;
  });

  protected readonly linkLine = computed(() => {
    const link = this.linking();
    const from = link ? this.layoutById().get(link.from) : null;
    if (!link || !from) return null;
    const x1 = from.box.x + from.box.w;
    const y1 = from.box.y + from.box.h / 2;
    const dx = Math.max(40, Math.abs(link.x - x1) / 2);
    return `M${x1} ${y1}C${x1 + dx} ${y1} ${link.x - dx} ${link.y} ${link.x} ${link.y}`;
  });

  private drag: { id: number; x: number; y: number; tx: number; ty: number; moved: boolean } | null = null;
  private dragged = false;
  private initialized = false;

  constructor() {
    const destroyRef = inject(DestroyRef);
    afterNextRender(() => {
      // jsdom has no ResizeObserver and no layout. The first fit then waits for a real size.
      if (typeof ResizeObserver !== 'undefined') {
        const observer = new ResizeObserver(() => this.onResize());
        observer.observe(this.viewport()!.nativeElement);
        destroyRef.onDestroy(() => observer.disconnect());
      }
      this.onResize();
    });

    // Bring a node selected elsewhere (the inspector, the validation panel) into view.
    effect(() => {
      const id = this.selectedId();
      const target = id ? this.layoutById().get(id) : undefined;
      if (target) untracked(() => this.reveal(target));
    });

    // A different flow starts from a fitted view.
    effect(() => {
      this.flowId();
      untracked(() => {
        if (this.initialized) this.start();
      });
    });
  }

  // ---- text ----

  private t(key: string, params?: Record<string, unknown>): string {
    return this.transloco.translate(key, params);
  }

  protected title(card: Card): string {
    return card.profile?.name ?? this.t(`agents.kinds.${card.node.kind}`);
  }

  protected subtitle(card: Card): string {
    if (card.profile) return `${card.profile.role} · ${card.profile.model_policy.provider} / ${card.profile.model_policy.model}`;
    return card.missing ? this.t('agents.canvas.noProfile') : this.t(`agents.kindsHint.${card.node.kind}`);
  }

  protected tone(status: string): string {
    return TONES[status] ?? 'badge--neutral';
  }

  protected statusText(status: string): string {
    return this.t(`agents.sim.status.${status}`);
  }

  protected multiplierText(card: Card): string {
    const max = card.node.spawn.max_instances;
    const sim = card.sim;
    return sim && sim.instances.length > 0
      ? this.t('agents.canvas.parallelRunning', { running: sim.instances.filter((i) => i.status === 'running').length, count: max })
      : this.t('agents.canvas.parallel', { count: max });
  }

  protected nodeLabel(card: Card): string {
    const { node } = card;
    return [
      this.t('agents.canvas.nodeName', { title: this.title(card), id: node.id }),
      this.t(`agents.kinds.${node.kind}`),
      card.multiplied ? this.t('agents.canvas.nodeParallel', { count: node.spawn.max_instances }) : null,
      card.profile
        ? this.t(card.profile.enabled ? 'agents.status.enabled' : 'agents.status.disabled')
        : card.missing
          ? this.t('agents.canvas.noProfile')
          : null,
      card.sim ? this.t('agents.canvas.nodeStatus', { status: this.statusText(card.sim.status) }) : null,
      card.severity ? this.t(`agents.canvas.severity.${card.severity}`) : null,
      node.depends_on.length > 0
        ? this.t('agents.canvas.nodeDepends', { deps: node.depends_on.join(', ') })
        : this.t('agents.canvas.dependsNothing'),
      this.hint(card),
    ]
      .filter(Boolean)
      .join('. ');
  }

  private hint(card: Card): string {
    if (this.mode() !== 'view') return this.t('agents.canvas.hintSelect');
    if (card.multiplied) return this.t(card.expanded ? 'agents.canvas.hintCollapse' : 'agents.canvas.hintExpand');
    return card.profile ? this.t('agents.canvas.hintOpen') : this.t('agents.canvas.hintSelect');
  }

  protected instanceLabel(card: Card, instance: InstanceCard): string {
    return this.t('agents.canvas.instanceLabel', {
      title: this.title(card),
      letter: instance.letter,
      index: instance.layout.index + 1,
      count: instance.layout.count,
    });
  }

  protected edgesDescription(): string {
    const edges = this.layout().edges.map((e) =>
      this.t(e.rework ? 'agents.canvas.reworkItem' : 'agents.canvas.edgeItem', { from: e.from, to: e.to, loops: e.max_loops ?? 0 }),
    );
    return this.t('agents.canvas.graphDescription', {
      nodes: this.flow().nodes.length,
      stages: this.layout().stages.length,
      edges: edges.join('; ') || this.t('agents.canvas.edgesNone'),
    });
  }

  protected reworkLabel(edge: FlowLayoutEdge): string {
    return this.t('agents.canvas.reworkLabel', { count: edge.max_loops ?? 0 });
  }

  protected edgeLabel(edge: FlowLayoutEdge): string {
    return this.t(edge.rework ? 'agents.canvas.reworkItem' : 'agents.canvas.edgeItem', {
      from: edge.from,
      to: edge.to,
      loops: edge.max_loops ?? 0,
    });
  }

  // ---- geometry helpers ----

  private edgeMid(edge: FlowLayoutEdge): { x: number; y: number } {
    if (edge.label) return edge.label;
    const from = this.layoutById().get(edge.from);
    const to = this.layoutById().get(edge.to);
    if (!from || !to) return { x: 0, y: 0 };
    return {
      x: (from.box.x + from.box.w + to.box.x) / 2,
      y: (from.box.y + from.box.h / 2 + to.box.y + to.box.h / 2) / 2,
    };
  }

  // ---- selection and keyboard ----

  protected select(id: string, focus = false): void {
    this.selectedId.set(id);
    this.selectedEdge.set(null);
    const node = this.nodeById().get(id);
    if (node) this.announcer.announce(this.t('agents.canvas.selected', { id }));
    if (focus) this.nodeElement(id)?.focus({ preventScroll: true });
  }

  protected toggleExpanded(id: string): void {
    const next = new Set(this.expanded());
    const open = !next.delete(id);
    if (open) next.add(id);
    this.expanded.set(next);
    this.announcer.announce(this.t(open ? 'agents.canvas.expanded' : 'agents.canvas.collapsed', { id }));
  }

  protected readonly allExpanded = computed(() => {
    const multiplied = this.flow().nodes.filter(isMultiplied);
    return multiplied.length > 0 && multiplied.every((n) => this.expanded().has(n.id));
  });

  protected toggleAll(): void {
    const open = !this.allExpanded();
    this.expanded.set(new Set(open ? this.flow().nodes.filter(isMultiplied).map((n) => n.id) : []));
    this.announcer.announce(this.t(open ? 'agents.canvas.allExpanded' : 'agents.canvas.allCollapsed'));
  }

  /** Click or Enter on a card body. */
  protected activate(card: Card): void {
    if (this.dragged) return;
    if (this.mode() === 'view') {
      if (card.multiplied) this.toggleExpanded(card.node.id);
      else if (card.profile) this.openProfile.emit(card.profile.id);
      this.select(card.node.id);
      return;
    }
    this.select(card.node.id);
  }

  protected activateInstance(card: Card): void {
    if (this.mode() === 'view' && card.profile) this.openProfile.emit(card.profile.id);
    else this.select(card.node.id);
  }

  protected selectEdge(edge: FlowLayoutEdge): void {
    if (this.mode() !== 'edit' || this.dragged) return;
    this.selectedEdge.set({ from: edge.from, to: edge.to, rework: edge.rework });
    this.selectedId.set(null);
    this.announcer.announce(this.t('agents.canvas.edgeSelected', { from: edge.from, to: edge.to }));
  }

  protected onNodeFocus(id: string): void {
    this.focusId.set(id);
    const target = this.layoutById().get(id);
    if (target) this.reveal(target);
  }

  protected onEscape(event: Event): void {
    const target = event.target as Element | null;
    if (target?.closest?.('select, input, textarea')) return;
    if (this.linking()) this.linking.set(null);
    else if (this.selectedId() !== null || this.selectedEdge() !== null) {
      this.selectedId.set(null);
      this.selectedEdge.set(null);
    }
  }

  /** Right and left follow dependents and dependencies, up and down move inside the stage. */
  protected onNodeKey(event: KeyboardEvent, from: FlowLayoutNode): void {
    if ((event.key === 'Delete' || event.key === 'Backspace') && this.mode() === 'edit') {
      event.preventDefault();
      this.select(from.id);
      this.removeSelected.emit();
      return;
    }
    const nodes = this.layout().nodes;
    const column = nodes.filter((n) => n.stage === from.stage);
    const node = this.nodeById().get(from.id);
    const nearest = (ids: readonly string[]) =>
      ids
        .flatMap((id) => this.layoutById().get(id) ?? [])
        .sort((a, b) => Math.abs(a.box.y - from.box.y) - Math.abs(b.box.y - from.box.y))[0];
    const dependents = this.flow().nodes.filter((n) => n.depends_on.includes(from.id)).map((n) => n.id);
    const moves: Record<string, () => FlowLayoutNode | undefined> = {
      ArrowRight: () => nearest(dependents),
      ArrowLeft: () => nearest(node?.depends_on ?? []),
      ArrowDown: () => column[column.indexOf(from) + 1],
      ArrowUp: () => column[column.indexOf(from) - 1],
      Home: () => nodes[0],
      End: () => nodes[nodes.length - 1],
    };
    const target = moves[event.key]?.();
    if (target) {
      event.preventDefault();
      this.select(target.id, true);
    }
  }

  /** Zoom keys work anywhere inside the diagram. Arrows pan only when the viewport itself has focus. */
  protected onDiagramKey(event: KeyboardEvent): void {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const key = event.key;
    if (key === '+' || key === '=') this.zoomBy(1.25);
    else if (key === '-' || key === '_') this.zoomBy(0.8);
    else if (key === '0') this.fit();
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

  protected fit(): void {
    const { w, h } = this.measure();
    const { width, height } = this.layout();
    if (!w || !h) return;
    const s = clamp(Math.min((w - 24) / width, (h - 24) / height), MIN_ZOOM, 1);
    this.commit({ s, tx: (w - width * s) / 2, ty: (h - height * s) / 2 }, true);
  }

  /** The first view of a flow: readable, at its start. `fit` shows the whole flow instead. */
  private start(): void {
    const { h } = this.measure();
    const s = START_ZOOM;
    this.commit({ s, tx: 24, ty: Math.max(8, (h - this.layout().height * s) / 2) }, true);
  }

  private zoomAt(cx: number, cy: number, scale: number): void {
    const { s, tx, ty } = this.view();
    const next = clamp(scale, MIN_ZOOM, MAX_ZOOM);
    this.commit({ s: next, tx: cx - ((cx - tx) * next) / s, ty: cy - ((cy - ty) * next) / s });
  }

  protected centerAt(x: number, y: number, animate = true): void {
    const { w, h } = this.measure();
    const { s } = this.view();
    this.commit({ s, tx: w / 2 - x * s, ty: h / 2 - y * s }, animate);
  }

  private reveal(target: FlowLayoutNode): void {
    const el = this.viewport()?.nativeElement;
    if (!el || !el.clientWidth) return;
    const { s, tx, ty } = untracked(this.view);
    const margin = 24;
    const { x, y, w, h } = target.box;
    const left = tx + x * s;
    const top = ty + y * s;
    if (left < margin || top < margin || left + w * s > el.clientWidth - margin || top + h * s > el.clientHeight - margin) {
      this.centerAt(x + w / 2, y + h / 2);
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
    if (!el?.clientWidth) return;
    if (this.initialized) this.commit(this.view());
    else {
      this.initialized = true;
      this.start();
    }
  }

  // ---- pointer ----

  protected onWheel(event: WheelEvent): void {
    event.preventDefault();
    const box = this.viewport()!.nativeElement.getBoundingClientRect();
    this.zoomAt(event.clientX - box.left, event.clientY - box.top, this.view().s * Math.exp(-event.deltaY * 0.0015));
  }

  private toWorld(event: PointerEvent | DragEvent): { x: number; y: number } {
    const box = this.viewport()!.nativeElement.getBoundingClientRect();
    const { s, tx, ty } = this.view();
    return { x: (event.clientX - box.left - tx) / s, y: (event.clientY - box.top - ty) / s };
  }

  protected onPointerDown(event: PointerEvent): void {
    const target = event.target as Element;
    if (event.button !== 0 || target.closest('saio-flow-minimap, .port, .edge-tools')) return;
    const { tx, ty } = this.view();
    this.drag = { id: event.pointerId, x: event.clientX, y: event.clientY, tx, ty, moved: false };
  }

  protected onPointerMove(event: PointerEvent): void {
    if (this.linking()) {
      this.linking.update((l) => (l ? { ...l, ...this.toWorld(event) } : l));
      return;
    }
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

  protected onPointerUp(event: PointerEvent): void {
    const link = this.linking();
    if (link) {
      const id = this.nodeUnder(event);
      this.linking.set(null);
      if (id && id !== link.from) this.connectNodes.emit({ from: link.from, to: id, rework: event.shiftKey });
      else this.announcer.announce(this.t('agents.canvas.linkCancelled'));
      return;
    }
    this.endDrag();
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

  /** The id of the node under the pointer, if any. */
  private nodeUnder(event: { clientX: number; clientY: number }): string | null {
    const element = document.elementFromPoint(event.clientX, event.clientY);
    return element?.closest<HTMLElement>('[data-node-id]')?.dataset['nodeId'] ?? null;
  }

  protected startLink(event: PointerEvent, from: string): void {
    if (this.mode() !== 'edit' || event.button !== 0) return;
    event.preventDefault();
    event.stopPropagation();
    this.viewport()!.nativeElement.setPointerCapture(event.pointerId);
    this.linking.set({ from, ...this.toWorld(event) });
    this.announcer.announce(this.t('agents.canvas.linkStarted', { id: from }));
  }

  /** Focus can scroll the clipped viewport natively. The transform is the only source of position. */
  protected onViewportScroll(event: Event): void {
    const el = event.target as HTMLElement;
    el.scrollLeft = 0;
    el.scrollTop = 0;
  }

  // ---- drag and drop from the palette ----

  protected onDragOver(event: DragEvent): void {
    if (this.mode() !== 'edit' || !event.dataTransfer?.types.includes(DND_TYPE)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
    this.dropTarget.set(this.nodeUnder(event));
  }

  protected onDrop(event: DragEvent): void {
    const raw = event.dataTransfer?.getData(DND_TYPE);
    this.dropTarget.set(null);
    if (this.mode() !== 'edit' || !raw) return;
    event.preventDefault();
    const item = JSON.parse(raw) as PaletteItem;
    const afterId = this.nodeUnder(event);
    const edgeEl = document.elementFromPoint(event.clientX, event.clientY)?.closest<SVGElement>('[data-edge-from]');
    const edge = !afterId && edgeEl ? { from: edgeEl.dataset['edgeFrom']!, to: edgeEl.dataset['edgeTo']!, rework: false } : null;
    this.dropItem.emit({ item, afterId, edge });
  }

  private nodeElement(id: string): HTMLElement | undefined {
    const nodes = this.viewport()?.nativeElement.querySelectorAll<HTMLElement>('.node__main');
    return [...(nodes ?? [])].find((el) => el.closest<HTMLElement>('[data-node-id]')?.dataset['nodeId'] === id);
  }

}
