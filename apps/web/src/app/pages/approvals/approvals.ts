import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, computed, inject, input, linkedSignal, output, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, Approval, ApprovalStatus, RiskLevel, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';

type Tone = 'success' | 'warning' | 'danger';

const RISK_TONES: Record<RiskLevel, Tone> = { low: 'success', medium: 'warning', high: 'danger', critical: 'danger' };
const STATUS_TONES: Record<ApprovalStatus, Tone> = { pending: 'warning', approved: 'success', rejected: 'danger' };

@Component({
  selector: 'saio-run-approvals',
  imports: [TranslocoPipe],
  templateUrl: './approvals.html',
  styleUrl: './approvals.scss',
})
export class RunApprovals {
  readonly projectId = input.required<string>();
  readonly runId = input.required<string>();
  readonly finished = input(false);
  readonly decided = output<void>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);
  private readonly scope = computed(() => ({ projectId: this.projectId(), runId: this.runId() }));

  protected readonly simulated = this.api.simulation !== null;
  protected readonly riskTone = RISK_TONES;
  protected readonly statusTone = STATUS_TONES;
  protected readonly approvals = resource({
    params: this.scope,
    loader: ({ params }) => this.api.listApprovals(params.projectId, params.runId),
  });
  protected readonly loadError = computed(() => asApiError(this.approvals.error()));
  protected readonly ordered = computed(() => {
    const list = this.approvals.hasValue() ? this.approvals.value() : [];
    return [
      ...list.filter((a) => a.status === 'pending').sort((a, b) => a.requested_at.localeCompare(b.requested_at)),
      ...list.filter((a) => a.status !== 'pending').sort((a, b) => (b.decided_at ?? '').localeCompare(a.decided_at ?? '')),
    ];
  });
  protected readonly busy = linkedSignal({ source: this.scope, computation: () => false });
  protected readonly denyingId = linkedSignal({ source: this.scope, computation: (): string | null => null });
  protected readonly outcome = linkedSignal({ source: this.scope, computation: (): ApprovalStatus | null => null });
  protected readonly actionError = linkedSignal({ source: this.scope, computation: (): ApiError | null => null });

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(iso));
  }

  protected async decide(approval: Approval, decision: 'approve' | 'deny', reason = ''): Promise<void> {
    if (this.busy() || this.finished() || approval.status !== 'pending') return;
    const scope = this.scope();
    this.busy.set(true);
    this.actionError.set(null);
    this.outcome.set(null);
    try {
      const updated = decision === 'approve'
        ? await this.api.approve(scope.projectId, scope.runId, approval.id)
        : await this.api.reject(scope.projectId, scope.runId, approval.id, reason.trim() || null);
      if (this.scope() !== scope) return;
      this.approvals.update((list) => list?.map((item) => item.id === updated.id ? updated : item));
      this.denyingId.set(null);
      this.outcome.set(updated.status);
      if (this.simulated) this.announcer.announce(this.transloco.translate(`approvals.simulated.${updated.status}`));
      this.decided.emit();
    } catch (error) {
      if (this.scope() !== scope) return;
      const failure = asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };
      this.actionError.set(failure);
      if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') this.approvals.reload();
    } finally {
      if (this.scope() === scope) this.busy.set(false);
    }
  }
}
