import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, computed, inject, input, linkedSignal, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  ApiError,
  TERMINAL_STATES,
  WorkflowNodeStatus,
  WorkflowRunCommand,
  asApiError,
} from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { RunApprovals } from '../approvals/approvals';
import { AgentDetails } from './agent-details/agent-details';
import { contextLevel, contextPercent } from './context-usage';
import { stateTone } from './state-tone';
import { WorkflowDiagram } from './workflow-diagram/workflow-diagram';

type ViewState = 'loading' | 'error' | 'ready';

/** States in which the run stopped and the reason is worth surfacing next to the title. */
const STOPPED: readonly string[] = ['BLOCKED', 'AWAITING_USER_DECISION', 'FAILED'];

@Component({
  selector: 'saio-workflow-run',
  imports: [AgentDetails, RouterLink, RunApprovals, TranslocoPipe, WorkflowDiagram],
  templateUrl: './workflow-run.html',
  styleUrl: './workflow-run.scss',
})
export class WorkflowRunPage {
  readonly projectId = input.required<string>();
  /** Bound from the `:id` route parameter. */
  readonly id = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly tone = stateTone;

  private readonly scope = computed(() => ({ projectId: this.projectId(), id: this.id() }));
  protected readonly runPath = computed(() => ['/projects', this.projectId(), 'workflows', this.id()]);
  private readonly run = resource({
    params: this.scope,
    loader: ({ params }) => this.api.getWorkflowRun(params.projectId, params.id),
  });
  protected readonly artifacts = resource({
    params: this.scope,
    loader: ({ params }) => this.api.listArtifacts(params.projectId, params.id),
  });

  protected readonly state = computed<ViewState>(() => {
    if (this.run.status() === 'error') return 'error';
    return this.run.hasValue() ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => asApiError(this.run.error()));
  protected readonly artifactError = computed(() => asApiError(this.artifacts.error()));

  /** Only read when `state()` is `ready`. */
  protected readonly detail = computed(() => this.run.value());

  /** `undefined` until the user picks a node (or clears the selection with `null`). */
  protected readonly picked = linkedSignal({ source: this.scope, computation: (): string | null | undefined => undefined });

  /** The node whose details show: the user's pick, else the one that is working right now. */
  protected readonly selectedId = computed(() => {
    const picked = this.picked();
    if (picked !== undefined) return picked;
    const nodes = this.detail()?.nodes ?? [];
    const first = (status: WorkflowNodeStatus) => nodes.find((n) => n.status === status);
    return (first('running') ?? first('waiting') ?? first('failed') ?? nodes[0])?.id ?? null;
  });

  protected readonly selectedNode = computed(
    () => this.detail()?.nodes.find((n) => n.id === this.selectedId()) ?? null,
  );

  /** Agents currently working, and the one closest to filling its context window. */
  protected readonly runningAgents = computed(() =>
    (this.detail()?.agent_runs ?? []).filter((a) => a.status === 'running'),
  );
  protected readonly mostPressured = computed(() => {
    const used = (this.detail()?.agent_runs ?? []).filter((a) => a.context_used > 0);
    const top = used.sort((a, b) => contextPercent(b) - contextPercent(a))[0];
    return top ? { nodeId: top.node_id, percent: contextPercent(top) } : null;
  });

  protected readonly contextLevel = contextLevel;

  protected readonly transitions = computed(() => [...(this.detail()?.transitions ?? [])].reverse());
  protected readonly events = computed(() => [...(this.detail()?.events ?? [])].reverse());

  protected readonly usage = computed(() => {
    const run = this.detail();
    const agentRuns = run?.agent_runs ?? [];
    const tokens = agentRuns.reduce((sum, a) => sum + a.input_tokens + a.output_tokens, 0);
    const cost = agentRuns.reduce((sum, a) => sum + (a.cost_usd ?? 0), 0);
    return {
      tokens,
      cost,
      tokenShare: run ? Math.min(100, (tokens / run.budget.max_total_tokens) * 100) : 0,
      costShare: run ? Math.min(100, (cost / run.budget.max_cost_usd) * 100) : 0,
      // Subscription clients report no cost, so the total covers only the agents that do.
      withoutCost: agentRuns.filter((a) => a.cost_usd === null && a.input_tokens + a.output_tokens > 0).length,
    };
  });

  /** Why the run is stopped: the reason of the transition that stopped it. */
  protected readonly stoppedReason = computed(() => {
    const run = this.detail();
    if (!run || !STOPPED.includes(run.state)) return null;
    return run.transitions[run.transitions.length - 1]?.reason ?? null;
  });

  protected readonly finished = computed(() => {
    const run = this.detail();
    return run !== undefined && TERMINAL_STATES.includes(run.state);
  });

  protected readonly busy = linkedSignal({ source: this.scope, computation: () => false });
  protected readonly confirmingCancel = linkedSignal({ source: this.scope, computation: () => false });
  protected readonly outcome = linkedSignal({ source: this.scope, computation: (): WorkflowRunCommand | null => null });
  protected readonly actionError = linkedSignal({ source: this.scope, computation: (): ApiError | null => null });

  protected reload(): void {
    this.run.reload();
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(
      new Date(iso),
    );
  }

  protected formatNumber(value: number): string {
    return new Intl.NumberFormat(this.lang()).format(value);
  }

  protected formatMoney(value: number): string {
    return new Intl.NumberFormat(this.lang(), { style: 'currency', currency: 'USD' }).format(value);
  }

  protected async control(command: WorkflowRunCommand): Promise<void> {
    if (this.busy()) return;
    const scope = this.scope();
    this.busy.set(true);
    this.actionError.set(null);
    try {
      const updated = await this.api.controlWorkflowRun(scope.projectId, scope.id, command);
      if (this.scope() !== scope) return;
      this.run.set(updated);
      this.confirmingCancel.set(false);
      this.outcome.set(command);
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(`workflows.simulated.${command}`));
      }
    } catch (error) {
      if (this.scope() !== scope) return;
      const apiError: ApiError = asApiError(error) ?? {
        code: 'INTERNAL_ERROR',
        correlation_id: '-',
        retryable: false,
      };
      this.actionError.set(apiError);
      if (apiError.code === 'CONFLICT' || apiError.code === 'NOT_FOUND') this.run.reload();
    } finally {
      if (this.scope() === scope) this.busy.set(false);
    }
  }
}
