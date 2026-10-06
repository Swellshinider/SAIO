import { Component, ResourceStatus, computed, inject, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  Approval,
  RiskLevel,
  TASK_STATUSES,
  TERMINAL_STATES,
  WorkflowRun,
  WorkflowState,
  asApiError,
} from '../../core/models';
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { statusTone } from '../tasks/task-tone';
import { stateTone } from '../workflows/state-tone';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** Run states that wait on a person or stopped without finishing. */
const ATTENTION_STATES: readonly WorkflowState[] = [
  'BLOCKED',
  'FAILED',
  'AWAITING_USER_DECISION',
  'PAUSED',
  'REWORK_REQUIRED',
];

/** Approvals listed under "Needs attention"; the rest are one click away in Approvals. */
const SHOWN_APPROVALS = 5;

const RISK_ORDER: Record<RiskLevel, number> = { low: 0, medium: 1, high: 2, critical: 3 };
const RISK_TONES: Record<RiskLevel, string> = {
  low: 'neutral',
  medium: 'info',
  high: 'warning',
  critical: 'danger',
};

@Component({
  selector: 'saio-dashboard',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './dashboard.html',
  styleUrl: './dashboard.scss',
})
export class Dashboard {
  private readonly api = inject(SaioApi);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly runTone = stateTone;
  protected readonly statusTone = statusTone;
  protected readonly riskTone = (risk: RiskLevel) => RISK_TONES[risk];

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly tasks = resource({ loader: () => this.api.listTasks() });
  private readonly runs = resource({ loader: () => this.api.listWorkflowRuns() });
  private readonly approvals = resource({ loader: () => this.api.listApprovals() });
  private readonly sources = [this.session, this.projects, this.tasks, this.runs, this.approvals];

  private readonly allTasks = computed(() => (this.tasks.hasValue() ? this.tasks.value() : []));
  private readonly allRuns = computed(() => (this.runs.hasValue() ? this.runs.value() : []));
  private readonly allApprovals = computed(() => (this.approvals.hasValue() ? this.approvals.value() : []));

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    const empty = !this.allTasks().length && !this.allRuns().length && !this.allApprovals().length;
    return empty ? 'empty' : 'ready';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  /** Highest risk first, then the longest waiting. */
  protected readonly pending = computed(() =>
    this.allApprovals()
      .filter((a) => a.status === 'pending')
      .sort((a, b) => RISK_ORDER[b.risk_level] - RISK_ORDER[a.risk_level] || a.requested_at.localeCompare(b.requested_at)),
  );
  protected readonly shownPending = computed(() => this.pending().slice(0, SHOWN_APPROVALS));

  protected readonly activeRuns = computed(() =>
    this.allRuns()
      .filter((r) => !TERMINAL_STATES.includes(r.state))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at)),
  );
  protected readonly attentionRuns = computed(() =>
    this.allRuns()
      .filter((r) => ATTENTION_STATES.includes(r.state))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at)),
  );

  protected readonly openTasks = computed(() => this.allTasks().filter((t) => t.status !== 'done').length);
  protected readonly statusBars = computed(() => {
    const counts = TASK_STATUSES.map((status) => ({
      status,
      count: this.allTasks().filter((t) => t.status === status).length,
    }));
    const max = Math.max(1, ...counts.map((c) => c.count));
    return counts.map((c) => ({ ...c, percent: Math.round((c.count / max) * 100) }));
  });

  // UI gating only. The backend decides on every operation.
  protected readonly canCreate = computed(() => {
    if (!this.session.hasValue() || !this.projects.hasValue()) return false;
    const session = this.session.value();
    return this.projects.value().some((p) => hasPermission(session, 'task.manage', p.id));
  });
  protected readonly approvalsRestricted = computed(() => this.pending().some((a) => !this.canDecide(a)));

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected canDecide(approval: Approval): boolean {
    return this.session.hasValue() && hasPermission(this.session.value(), 'approval.grant', approval.project_id);
  }

  protected projectName(id: string): string {
    return this.projects.value()?.find((p) => p.id === id)?.name ?? id;
  }

  protected taskTitle(taskId: string): string {
    return this.allTasks().find((t) => t.id === taskId)?.title ?? taskId;
  }

  /** The task a pending approval is for, through the run that asked. */
  protected approvalTask(approval: Approval): string {
    const run = this.allRuns().find((r) => r.id === approval.workflow_run_id);
    return run ? this.taskTitle(run.task_id) : approval.workflow_run_id;
  }

  protected runTask(run: WorkflowRun): string {
    return this.taskTitle(run.task_id);
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(iso));
  }
}
