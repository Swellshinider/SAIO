import { LiveAnnouncer } from '@angular/cdk/a11y';
import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, Approval, ApprovalStatus, asApiError } from '../../core/models';
import { hasPermission, isSelfApproval } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-approvals',
  imports: [NgTemplateOutlet, TranslocoPipe],
  templateUrl: './approvals.html',
  styleUrl: './approvals.scss',
})
export class Approvals {
  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly approvals = resource({ loader: () => this.api.listApprovals() });
  private readonly runs = resource({ loader: () => this.api.listWorkflowRuns() });
  private readonly sources = [this.session, this.projects, this.approvals, this.runs];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return (this.approvals.value()?.length ?? 0) > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly pending = computed(() =>
    this.list('pending').sort((a, b) => a.requested_at.localeCompare(b.requested_at)),
  );
  protected readonly decided = computed(() =>
    this.list('decided').sort((a, b) => (b.decided_at ?? '').localeCompare(a.decided_at ?? '')),
  );
  protected readonly runsWaiting = computed(() =>
    this.runs.hasValue() ? this.runs.value().filter((r) => r.state === 'AWAITING_APPROVAL').length : 0,
  );

  /** Approval being sent, the one with its deny form open, and per-approval feedback. */
  protected readonly busyId = signal<string | null>(null);
  protected readonly denyingId = signal<string | null>(null);
  protected readonly reason = signal('');
  protected readonly outcomes = signal<Record<string, ApprovalStatus>>({});
  protected readonly actionErrors = signal<Record<string, ApiError>>({});

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  /** UI gating only. The backend checks authority again on every decision. */
  protected canDecide(approval: Approval): boolean {
    return this.session.hasValue() && hasPermission(this.session.value(), 'approval.grant', approval.project_id);
  }

  /** UI gating only: a policy scope also needs `project.manage`, which only Owners and Admins hold. */
  protected canGrantScope(approval: Approval): boolean {
    return this.canApprove(approval) && hasPermission(this.session.value()!, 'project.manage', approval.project_id);
  }

  /** A Developer cannot approve a gate in a run they started. They may still reject it. UI gating only. */
  protected isOwnRun(approval: Approval): boolean {
    const run = this.runs.hasValue() ? this.runs.value().find((r) => r.id === approval.workflow_run_id) : undefined;
    return this.session.hasValue() && !!run && isSelfApproval(this.session.value(), run);
  }

  protected canApprove(approval: Approval): boolean {
    return this.canDecide(approval) && !this.isOwnRun(approval);
  }

  protected projectName(id: string): string {
    return this.projects.value()?.find((p) => p.id === id)?.name ?? id;
  }

  protected isSelf(userId: string | null): boolean {
    return this.session.hasValue() && this.session.value().user.id === userId;
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(
      new Date(iso),
    );
  }

  protected startDeny(id: string): void {
    this.denyingId.set(id);
    this.reason.set('');
  }

  protected cancelDeny(): void {
    this.denyingId.set(null);
  }

  protected setReason(event: Event): void {
    this.reason.set((event.target as HTMLTextAreaElement).value);
  }

  protected async decide(approval: Approval, decision: 'approve' | 'approve_scope' | 'deny'): Promise<void> {
    this.busyId.set(approval.id);
    this.actionErrors.update((errors) => {
      const rest = { ...errors };
      delete rest[approval.id];
      return rest;
    });
    try {
      const updated =
        decision === 'deny'
          ? await this.api.reject(approval.id, this.reason())
          : await this.api.approve(approval.id, decision === 'approve_scope' ? 'persistent' : 'one_time');
      this.approvals.update((list) => list?.map((a) => (a.id === updated.id ? updated : a)));
      this.outcomes.update((o) => ({ ...o, [updated.id]: updated.status }));
      this.denyingId.set(null);
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(`approvals.simulated.${updated.status}`));
      }
    } catch (error) {
      const apiError = asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };
      this.actionErrors.update((e) => ({ ...e, [approval.id]: apiError as ApiError }));
      // The list is stale when someone else decided it or access changed.
      if (apiError.code === 'CONFLICT' || apiError.code === 'NOT_FOUND') this.approvals.reload();
    } finally {
      this.busyId.set(null);
    }
  }

  private list(kind: 'pending' | 'decided'): Approval[] {
    if (!this.approvals.hasValue()) return [];
    return this.approvals.value().filter((a) => (a.status === 'pending') === (kind === 'pending'));
  }
}
