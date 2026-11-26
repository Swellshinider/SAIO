import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, output, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, DIAGNOSTIC_CHECKS, PROVIDER_AUTH_METHODS, PROVIDER_STATUSES, Provider, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';
import { ICONS, billing, formatDateTime, resultTone, statusTone } from '../provider-view';

type ViewState = 'loading' | 'error' | 'notFound' | 'ready';
type Outcome = 'test' | 'enabled' | 'disabled';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];


@Component({
  selector: 'saio-provider-detail',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './provider-detail.html',
  styleUrl: './provider-detail.scss',
})
export class ProviderDetail {
  /** The connection to show. Changing it loads the new one. */
  readonly id = input.required<string>();
  /** The person asked to leave the detail (only offered when the connection cannot be shown). */
  readonly closed = output<void>();
  /** A connection was changed here, so a list showing it should reload. */
  readonly changed = output<void>();

  readonly projectId = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly checks = DIAGNOSTIC_CHECKS;
  protected readonly statusTone = statusTone;
  protected readonly statuses = PROVIDER_STATUSES;
  protected readonly authMethods = PROVIDER_AUTH_METHODS;
  protected readonly resultTone = resultTone;
  protected readonly billing = billing;

  private readonly agents = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listAgentProfiles(params) });
  private readonly source = resource({
    params: () => ({ projectId: this.projectId(), id: this.id() }),
    loader: ({ params }) => this.api.getProvider(params.projectId, params.id),
  });
  private readonly sources = [this.agents, this.source];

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
  protected readonly provider = computed(() => this.source.value());

  protected readonly usedBy = computed(() => {
    const name = this.provider()?.name;
    return (this.agents.hasValue() ? this.agents.value() : []).filter((a) => a.model_policy.provider === name);
  });


  protected readonly busy = signal(false);
  protected readonly outcome = signal<Outcome | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected dateTime(iso: string): string {
    return formatDateTime(this.lang(), iso);
  }

  protected countKey(count: number): string {
    return `providers.counts.usedBy.${count === 1 ? 'one' : 'other'}`;
  }

  protected test(provider: Provider): void {
    void this.perform(() => this.api.testProvider(this.projectId(), provider.id), 'test');
  }

  protected toggle(provider: Provider): void {
    const enabled = !provider.enabled;
    void this.perform(() => this.api.updateProvider(this.projectId(), provider.id, { enabled }), enabled ? 'enabled' : 'disabled');
  }

  /** Runs a change and shows what the backend answers. Resolves to whether it worked. */
  private async perform(action: () => Promise<Provider>, outcome: Outcome): Promise<boolean> {
    // Controls stay enabled while this runs so keyboard focus is not lost; a second request is simply ignored.
    if (this.busy()) return false;
    this.busy.set(true);
    this.actionError.set(null);
    this.outcome.set(null);
    try {
      this.source.set(await action());
      this.outcome.set(outcome);
      this.changed.emit();
      if (this.simulated) this.announcer.announce(this.transloco.translate(`providers.simulated.${outcome}`));
      return true;
    } catch (error) {
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
      // The connection is stale when it changed or access was lost.
      if (this.actionError()?.code === 'NOT_FOUND') this.source.reload();
      return false;
    } finally {
      this.busy.set(false);
    }
  }
}
