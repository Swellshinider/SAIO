import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ElementRef, ResourceStatus, computed, effect, inject, input, resource, signal, untracked, viewChild } from '@angular/core';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { FlowDraft, addNode, connect, insertOnEdge, newNode, removeEdge, removeNode, updateNode } from '../../core/flow/flow-ops';
import { FlowHistory, canRedo, canUndo, commit, createHistory, redo, undo } from '../../core/flow/flow-history';
import {
  SimRun,
  approve,
  cancel,
  killInstance,
  pause,
  resume,
  spawnInstance,
  startRun,
  tick,
} from '../../core/flow/flow-simulation';
import { FlowIssue, hasErrors, validateFlow } from '../../core/flow/flow-validation';
import { flowToYaml } from '../../core/flow/flow-yaml';
import { ApiError, FlowNode, WorkflowDefinition, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { FlowCanvas } from './flow-canvas/flow-canvas';
import { FlowInspector } from './flow-inspector/flow-inspector';
import { FlowIssues } from './flow-issues/flow-issues';
import { FlowPalette } from './flow-palette/flow-palette';
import { FlowTable } from './flow-table/flow-table';
import { CanvasMode, EdgeRef, PaletteItem } from './flow-types';
import { RunBar, Speed } from './run-bar/run-bar';

type ViewState = 'loading' | 'error' | 'ready';
type View = 'diagram' | 'list';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** Below this width the table is the default view and flows can only be read. */
const NARROW = '(max-width: 47.99rem)';
const TICK_MS = 100;
const BLANK = 'blank';
const TEMPLATE = 'template';

const toDraft = (flow: WorkflowDefinition): FlowDraft =>
  structuredClone({
    name: flow.name,
    description: flow.description,
    nodes: flow.nodes,
    rework_edges: flow.rework_edges,
    settings: flow.settings,
  });

const blankDraft = (name: string): FlowDraft => ({
  name,
  description: '',
  nodes: [],
  rework_edges: [],
  settings: { max_concurrency: 4, budget_usd: 25, max_rework_loops: 3, mode: 'manual', default_on_failure: 'block' },
});

/** The agents area: agent profiles drawn as flows, with an editor and a simulated run. Everything here is a simulation. */
@Component({
  selector: 'saio-agents',
  imports: [RouterLink, TranslocoPipe, FlowCanvas, FlowInspector, FlowIssues, FlowPalette, FlowTable, RunBar],
  templateUrl: './agents.html',
  styleUrl: './agents.scss',
  host: { '(keydown.escape)': 'closeMore()', '(document:click)': 'closeMoreOutside($event)' },
})
export class Agents {
  readonly projectId = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly destroyRef = inject(DestroyRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);

  protected readonly simulated = this.api.simulation !== null;

  private readonly profiles = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listAgentProfiles(params) });
  private readonly definitions = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listWorkflowDefinitions(params) });
  private readonly taskList = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listTasks(params) });
  private readonly sources = [this.profiles, this.definitions];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });
  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly agents = computed(() => (this.profiles.hasValue() ? this.profiles.value() : []));
  protected readonly flows = computed(() => (this.definitions.hasValue() ? this.definitions.value() : []));
  protected readonly taskTitles = computed(() => (this.taskList.hasValue() ? this.taskList.value().map((t) => t.title) : []));

  protected readonly narrow = typeof matchMedia === 'function' && matchMedia(NARROW).matches;
  protected readonly view = signal<View>(this.narrow ? 'list' : 'diagram');

  // ---- which flow ----

  private readonly pickedId = signal<string | null>(null);
  /** An unsaved flow: blank, copied from a template or from another flow. Saving creates it. */
  protected readonly isNew = signal(false);
  protected readonly saved = computed<WorkflowDefinition | null>(() => {
    const flows = this.flows();
    return flows.find((f) => f.id === this.pickedId()) ?? flows[0] ?? null;
  });

  // ---- mode and draft ----

  protected readonly mode = signal<CanvasMode>('view');
  private readonly history = signal<FlowHistory<FlowDraft> | null>(null);
  /** What the canvas draws: the draft while editing, else the saved flow. */
  protected readonly draft = computed<FlowDraft>(() => {
    const history = this.history();
    if (history) return history.present;
    const flow = this.saved();
    return flow ? toDraft(flow) : blankDraft('');
  });
  protected readonly dirty = computed(() => {
    const history = this.history();
    if (!history) return false;
    const flow = this.saved();
    return this.isNew() || !flow || JSON.stringify(history.present) !== JSON.stringify(toDraft(flow));
  });
  protected readonly flowId = computed(() => (this.isNew() ? 'new' : (this.saved()?.id ?? 'none')));
  protected readonly editable = computed(() => !this.narrow && (this.isNew() || this.saved()?.template === false));

  protected readonly issues = computed<FlowIssue[]>(() => validateFlow(this.draft(), this.agents()));
  protected readonly blocked = computed(() => hasErrors(this.issues()));
  protected readonly yaml = computed(() => {
    const flow = this.saved();
    return flowToYaml(this.draft(), flow && !this.isNew() ? { id: flow.id, version: flow.version } : undefined);
  });
  protected readonly nextVersion = computed(() => (this.isNew() ? 1 : (this.saved()?.version ?? 0) + 1));
  protected readonly canUndo = computed(() => !!this.history() && canUndo(this.history()!));
  protected readonly canRedo = computed(() => !!this.history() && canRedo(this.history()!));
  protected readonly versions = computed(() => [...(this.saved()?.versions ?? [])].reverse());

  /** Profiles the shown flow does not use. */
  protected readonly outside = computed(() => {
    const used = new Set(this.draft().nodes.map((n) => n.profile_id));
    return this.agents().filter((a) => !used.has(a.id));
  });

  // ---- selection ----

  protected readonly selectedId = signal<string | null>(null);
  protected readonly selectedEdge = signal<EdgeRef | null>(null);
  protected readonly expanded = signal<ReadonlySet<string>>(new Set());
  protected readonly insertTarget = signal<EdgeRef | null>(null);
  protected readonly showYaml = signal(false);
  /** What the side column shows: the palette, or the inspector for the selected step. */
  protected readonly sideTab = signal<'add' | 'edit'>('add');

  // ---- feedback ----

  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);
  protected readonly connectProblem = signal<{ code: string; from: string; to: string } | null>(null);
  protected readonly busy = signal(false);

  // ---- new flow form ----

  protected readonly creating = signal(false);
  protected readonly newName = signal('');
  protected readonly newFrom = signal(BLANK);
  protected readonly newNameInvalid = signal(false);
  protected readonly blankOption = BLANK;
  protected readonly templateOption = TEMPLATE;

  // ---- simulated run ----

  protected readonly run = signal<SimRun | null>(null);
  protected readonly speed = signal<Speed>(1);
  private timer: ReturnType<typeof setInterval> | null = null;

  constructor() {
    this.destroyRef.onDestroy(() => this.stopTimer());
    effect(() => {
      this.projectId();
      untracked(() => {
        this.stopTimer();
        this.run.set(null);
        this.pickedId.set(null);
        this.history.set(null);
        this.isNew.set(false);
        this.creating.set(false);
        this.mode.set('view');
        this.sideTab.set('add');
        this.showYaml.set(false);
        this.result.set(null);
        this.actionError.set(null);
        this.resetSelection();
      });
    });
  }

  private readonly more = viewChild<ElementRef<HTMLDetailsElement>>('more');

  protected closeMore(): void {
    const menu = this.more()?.nativeElement;
    if (menu) menu.open = false;
  }

  /** A click anywhere outside the open menu closes it. */
  protected closeMoreOutside(event: Event): void {
    const menu = this.more()?.nativeElement;
    if (menu?.open && !menu.contains(event.target as Node)) menu.open = false;
  }

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected text(key: string, params?: object): string {
    return this.transloco.translate(key, params as Record<string, unknown>);
  }

  private report(text: string, simulatedKey: string | null = 'agents.simulated.flow'): void {
    this.result.set(text);
    this.actionError.set(null);
    this.announcer.announce(this.simulated && simulatedKey ? `${text} ${this.text(simulatedKey)}` : text);
  }

  private fail(error: unknown): void {
    this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
  }

  // ---- choosing a flow and a mode ----

  protected pickFlow(id: string): void {
    this.pickedId.set(id);
    this.resetSelection();
    this.run.set(null);
    this.stopTimer();
  }

  private resetSelection(): void {
    this.selectedId.set(null);
    this.selectedEdge.set(null);
    this.insertTarget.set(null);
    this.connectProblem.set(null);
    this.expanded.set(new Set());
  }

  protected startEdit(): void {
    if (!this.editable() || this.isNew()) return;
    this.stopTimer();
    this.run.set(null);
    this.history.set(createHistory(toDraft(this.saved()!)));
    this.mode.set('edit');
    this.announcer.announce(this.text('agents.flow.editing'));
  }

  protected discard(): void {
    this.history.set(null);
    this.isNew.set(false);
    this.mode.set('view');
    this.resetSelection();
    this.announcer.announce(this.text('agents.flow.discarded'));
  }

  protected startSimulate(): void {
    if (this.narrow || (!this.saved() && !this.isNew())) return;
    this.mode.set('simulate');
    this.insertTarget.set(null);
    this.announcer.announce(this.text('agents.sim.entered'));
  }

  protected leaveSimulate(): void {
    this.stopTimer();
    this.run.set(null);
    this.mode.set(this.history() ? 'edit' : 'view');
  }

  // ---- new flow ----

  protected openNew(from: string = BLANK): void {
    this.newFrom.set(from);
    this.newName.set('');
    this.newNameInvalid.set(false);
    this.creating.set(true);
  }

  protected cancelNew(): void {
    this.creating.set(false);
  }

  protected createDraft(): void {
    const name = this.newName().trim();
    if (!name) {
      this.newNameInvalid.set(true);
      return;
    }
    const from = this.newFrom();
    const source =
      from === BLANK ? null : from === TEMPLATE ? this.flows().find((f) => f.template) : this.flows().find((f) => f.id === from);
    const base = source ? toDraft(source) : blankDraft(name);
    this.stopTimer();
    this.run.set(null);
    this.resetSelection();
    this.isNew.set(true);
    this.history.set(createHistory({ ...base, name }));
    this.mode.set('edit');
    this.creating.set(false);
    this.announcer.announce(this.text('agents.flow.newDraft', { name }));
  }

  // ---- editing ----

  private apply(next: FlowDraft): void {
    const history = this.history();
    if (history) this.history.set(commit(history, next));
    this.connectProblem.set(null);
  }

  protected onUndo(): void {
    const history = this.history();
    if (history) this.history.set(undo(history));
  }

  protected onRedo(): void {
    const history = this.history();
    if (history) this.history.set(redo(history));
  }

  protected patchNode(event: { id: string; patch: Partial<Omit<FlowNode, 'id'>> }): void {
    this.apply(updateNode(this.draft(), event.id, event.patch));
  }

  protected patchFlow(patch: Partial<FlowDraft>): void {
    this.apply({ ...this.draft(), ...patch });
  }

  protected onConnect(event: { from: string; to: string; rework: boolean }): void {
    const result = connect(this.draft(), event.from, event.to, { rework: event.rework });
    if (result.error) {
      this.connectProblem.set({ code: result.error, from: event.from, to: event.to });
      this.announcer.announce(this.text(`agents.flow.connectErrors.${result.error}`, { from: event.from, to: event.to }));
      return;
    }
    this.apply(result.flow);
    this.announcer.announce(this.text(event.rework ? 'agents.flow.reworkAdded' : 'agents.flow.connected', event));
  }

  /** The inline alert's second chance: a connection that would loop becomes a bounded rework edge. */
  protected connectAsRework(): void {
    const problem = this.connectProblem();
    if (problem) this.onConnect({ from: problem.from, to: problem.to, rework: true });
  }

  protected onDisconnect(edge: EdgeRef): void {
    this.apply(removeEdge(this.draft(), edge.from, edge.to, edge.rework));
    this.selectedEdge.set(null);
    this.announcer.announce(this.text('agents.flow.disconnected', edge));
  }

  protected onRemoveNode(id: string): void {
    this.apply(removeNode(this.draft(), id));
    this.selectedId.set(null);
    this.announcer.announce(this.text('agents.flow.removed', { id }));
  }

  protected removeSelection(): void {
    const id = this.selectedId();
    const edge = this.selectedEdge();
    if (id) this.onRemoveNode(id);
    else if (edge) this.onDisconnect(edge);
  }

  /** "+" on an edge or "Insert" in the inspector: the next palette choice goes on that edge. */
  protected askInsert(edge: EdgeRef): void {
    this.insertTarget.set(edge);
    this.announcer.announce(this.text('agents.palette.insertBanner', edge));
  }

  protected addFromPalette(item: PaletteItem, afterId: string | null = this.selectedId(), edge: EdgeRef | null = this.insertTarget()): void {
    const draft = this.draft();
    const profile = this.agents().find((a) => a.id === item.profileId) ?? null;
    const node = newNode(item.kind, profile, draft.nodes.map((n) => n.id));
    // `insertOnEdge` adds the node itself; `addNode` is only for a step that hangs off another one.
    this.apply(edge ? insertOnEdge(draft, edge.from, edge.to, node) : addNode(draft, node, afterId));
    this.insertTarget.set(null);
    this.selectedEdge.set(null);
    this.selectedId.set(node.id);
    this.announcer.announce(this.text('agents.flow.added', { id: node.id }));
  }

  protected onDrop(event: { item: PaletteItem; afterId: string | null; edge: EdgeRef | null }): void {
    this.addFromPalette(event.item, event.afterId, event.edge);
  }

  /** A step picked on the canvas, in the table or from the validation panel opens the inspector. */
  protected onSelect(id: string | null): void {
    this.selectedId.set(id);
    if (id) this.sideTab.set('edit');
  }

  protected goToNode(id: string): void {
    this.selectedEdge.set(null);
    this.onSelect(id);
  }

  // ---- saving ----

  protected async save(): Promise<void> {
    const history = this.history();
    if (!history || this.blocked() || this.busy()) return;
    const projectId = this.projectId();
    this.busy.set(true);
    try {
      const flow = this.isNew()
        ? await this.api.createWorkflowDefinition(projectId, history.present)
        : await this.api.saveWorkflowDefinition(projectId, this.saved()!.id, history.present);
      if (this.destroyRef.destroyed || projectId !== this.projectId()) return;
      this.definitions.reload();
      this.pickedId.set(flow.id);
      this.isNew.set(false);
      this.history.set(createHistory(toDraft(flow)));
      this.report(this.text('agents.flow.saved', { name: flow.name, version: flow.version }));
    } catch (error) {
      if (!this.destroyRef.destroyed && projectId === this.projectId()) this.fail(error);
    } finally {
      this.busy.set(false);
    }
  }

  protected async copyYaml(): Promise<void> {
    try {
      await navigator.clipboard.writeText(this.yaml());
      this.announcer.announce(this.text('agents.flow.copied'));
    } catch {
      // Clipboard access can be blocked; the text stays selectable on screen.
    }
  }

  protected openProfile(id: string): void {
    void this.router.navigate(['/projects', this.projectId(), 'settings', 'agents', id]);
  }

  // ---- simulated run ----

  protected onStart(taskIndex: number): void {
    this.stopTimer();
    this.run.set(startRun(this.draft(), taskIndex));
    this.selectedId.set(null);
    this.startTimer();
    this.announcer.announce(this.text('agents.sim.started'));
  }

  private startTimer(): void {
    if (this.timer !== null) return;
    this.timer = setInterval(() => {
      const run = this.run();
      if (!run || (run.state !== 'running' && run.state !== 'waiting_approval')) {
        this.stopTimer();
        return;
      }
      const next = tick(run, this.draft(), TICK_MS * this.speed());
      this.run.set(next);
      if (next.state !== run.state) this.announcer.announce(this.text(`agents.sim.states.${next.state}`));
      if (next.state === 'completed' || next.state === 'cancelled') this.stopTimer();
    }, TICK_MS);
  }

  private stopTimer(): void {
    if (this.timer !== null) clearInterval(this.timer);
    this.timer = null;
  }

  private step(change: (run: SimRun) => SimRun, key: string, params?: Record<string, unknown>): void {
    const run = this.run();
    if (!run) return;
    this.run.set(change(run));
    this.announcer.announce(this.text(key, params));
  }

  protected onPause(): void {
    this.step(pause, 'agents.sim.states.paused');
    this.stopTimer();
  }

  protected onResume(): void {
    this.step(resume, 'agents.sim.states.running');
    this.startTimer();
  }

  protected onCancel(): void {
    this.step(cancel, 'agents.sim.states.cancelled');
    this.stopTimer();
  }

  protected onApprove(): void {
    this.step(approve, 'agents.sim.approved');
    this.startTimer();
  }

  protected onSpawn(id: string): void {
    this.step((run) => spawnInstance(run, this.draft(), id), 'agents.sim.spawned', { id });
  }

  protected onKill(id: string): void {
    this.step((run) => killInstance(run, this.draft(), id), 'agents.sim.killed', { id });
  }
}
