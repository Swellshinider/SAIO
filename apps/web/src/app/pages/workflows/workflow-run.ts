import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, resource, signal } from '@angular/core';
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
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { AgentDetails } from './agent-details/agent-details';
import { contextLevel, contextPercent } from './context-usage';
import { stateTone } from './state-tone';
import { WorkflowDiagram } from './workflow-diagram/workflow-diagram';

type ViewState = 'loading' | 'error' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** States in which the run stopped and the reason is worth surfacing next to the title. */
const STOPPED: readonly string[] = ['BLOCKED', 'AWAITING_USER_DECISION', 'FAILED'];

@Component({
  selector: 'saio-workflow-run',
  imports: [AgentDetails, RouterLink, TranslocoPipe, WorkflowDiagram],
  templateUrl: './workflow-run.html',
  styleUrl: './workflow-run.scss',
})
export class WorkflowRunPage {
  /** Bound from the `:id` route parameter. */
  readonly id = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly tone = stateTone;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly run = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.getWorkflowRun(params),
  });
  private readonly sources = [this.session, this.projects, this.run];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  /** Only read when `state()` is `ready`. */
  protected readonly detail = computed(() => this.run.value());

  protected readonly projectName = computed(() => {
    const projectId = this.detail()?.project_id;
    return this.projects.value()?.find((p) => p.id === projectId)?.name ?? projectId ?? '';
  });

  /** `undefined` until the user picks a node (or clears the selection with `null`). */
  protected readonly picked = signal<string | null | undefined>(undefined);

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

  // UI gating only. The backend checks authority again on every command.
  protected readonly canExecute = computed(() => this.allowed('workflow.execute'));
  protected readonly canCancel = computed(() => this.allowed('workflow.cancel'));

  protected readonly busy = signal(false);
  protected readonly confirmingCancel = signal(false);
  protected readonly outcome = signal<WorkflowRunCommand | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected isSelf(userId: string): boolean {
    return this.session.hasValue() && this.session.value().user.id === userId;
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
    this.busy.set(true);
    this.actionError.set(null);
    try {
      this.run.set(await this.api.controlWorkflowRun(this.id(), command));
      this.confirmingCancel.set(false);
      this.outcome.set(command);
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(`workflows.simulated.${command}`));
      }
    } catch (error) {
      const apiError: ApiError = asApiError(error) ?? {
        code: 'INTERNAL_ERROR',
        correlation_id: '-',
        retryable: false,
      };
      this.actionError.set(apiError);
      // The run is stale when someone else changed it or access was lost.
      if (apiError.code === 'CONFLICT' || apiError.code === 'NOT_FOUND') this.run.reload();
    } finally {
      this.busy.set(false);
    }
  }

  protected readonly canAudit = computed(() => {
    const run = this.detail();
    return this.session.hasValue() && run !== undefined && hasPermission(this.session.value(), 'audit.read', run.project_id);
  });

  private allowed(permission: 'workflow.execute' | 'workflow.cancel'): boolean {
    const run = this.detail();
    return this.session.hasValue() && run !== undefined && hasPermission(this.session.value(), permission, run.project_id);
  }
}
