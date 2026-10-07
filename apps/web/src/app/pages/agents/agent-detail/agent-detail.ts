import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AgentProfile, ApiError, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';
import { canManageAgents } from '../agents-util';

type ViewState = 'loading' | 'error' | 'notFound' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-agent-detail',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './agent-detail.html',
  styleUrl: './agent-detail.scss',
})
export class AgentDetail {
  /** Bound from the `:id` route parameter. Changing it loads the new profile. */
  readonly id = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly fsKeys = ['read', 'write', 'delete'] as const;
  protected readonly gitKeys = ['read', 'commit', 'push'] as const;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly profile = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.getAgentProfile(params),
  });
  private readonly sources = [this.session, this.profile];

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) {
      return this.loadError()?.code === 'NOT_FOUND' ? 'notFound' : 'error';
    }
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  /** Only read when `state()` is `ready`. */
  protected readonly detail = computed<AgentProfile>(() => this.profile.value()!);
  protected readonly versions = computed(() => [...this.detail().versions].reverse());

  protected readonly canManage = computed(() => this.session.hasValue() && canManageAgents(this.session.value()));

  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeZone: 'UTC' }).format(new Date(iso));
  }

  protected formatDuration(seconds: number): string {
    return this.transloco.translate('agents.detail.limits.seconds', { count: seconds });
  }

  protected async toggleEnabled(): Promise<void> {
    if (!this.canManage() || this.busy()) return;
    const enabled = !this.detail().enabled;
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      const updated = await this.api.updateAgentProfile(this.id(), { enabled });
      this.profile.reload();
      const text = this.transloco.translate(`agents.detail.${enabled ? 'enabledDone' : 'disabledDone'}`, {
        name: updated.name,
        version: updated.version,
      });
      this.result.set(text);
      this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('agents.simulated.toggle')}` : text);
    } catch (error) {
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.busy.set(false);
    }
  }

  protected duplicate(): void {
    void this.router.navigate(['/agents/new'], { queryParams: { from: this.id() } });
  }
}
