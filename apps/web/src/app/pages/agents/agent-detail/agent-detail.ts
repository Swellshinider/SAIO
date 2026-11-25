import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ResourceStatus, computed, effect, inject, input, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AgentProfile, ApiError, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';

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
  readonly projectId = input.required<string>();

  /** Bound from the `:id` route parameter. Changing it loads the new profile. */
  readonly id = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly destroyRef = inject(DestroyRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly fsKeys = ['read', 'write', 'delete'] as const;
  protected readonly gitKeys = ['read', 'commit', 'push'] as const;

  private readonly profile = resource({
    params: () => ({ projectId: this.projectId(), id: this.id() }),
    loader: ({ params }) => this.api.getAgentProfile(params.projectId, params.id),
  });
  protected readonly loadError = computed(() => asApiError(this.profile.error()));

  protected readonly state = computed<ViewState>(() => {
    if (this.profile.status() === 'error') {
      return this.loadError()?.code === 'NOT_FOUND' ? 'notFound' : 'error';
    }
    return LOADED.includes(this.profile.status()) ? 'ready' : 'loading';
  });

  /** Only read when `state()` is `ready`. */
  protected readonly detail = computed<AgentProfile>(() => this.profile.value()!);
  protected readonly versions = computed(() => [...this.detail().versions].reverse());

  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);

  constructor() {
    effect(() => {
      this.projectId();
      this.id();
      this.result.set(null);
      this.actionError.set(null);
    });
  }

  protected retry(): void {
    this.profile.reload();
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeZone: 'UTC' }).format(new Date(iso));
  }

  protected formatDuration(seconds: number): string {
    return this.transloco.translate('agents.detail.limits.seconds', { count: seconds });
  }

  protected async toggleEnabled(): Promise<void> {
    if (this.busy()) return;
    const enabled = !this.detail().enabled;
    const projectId = this.projectId();
    const id = this.id();
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      const updated = await this.api.updateAgentProfile(projectId, id, { enabled });
      if (this.destroyRef.destroyed || projectId !== this.projectId() || id !== this.id()) return;
      this.profile.reload();
      const text = this.transloco.translate(`agents.detail.${enabled ? 'enabledDone' : 'disabledDone'}`, {
        name: updated.name,
        version: updated.version,
      });
      this.result.set(text);
      this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('agents.simulated.toggle')}` : text);
    } catch (error) {
      if (this.destroyRef.destroyed || projectId !== this.projectId() || id !== this.id()) return;
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.busy.set(false);
    }
  }

  protected duplicate(): void {
    void this.router.navigate(['/projects', this.projectId(), 'settings', 'agents', 'new'], { queryParams: { from: this.id() } });
  }
}
