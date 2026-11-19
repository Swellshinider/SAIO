import { CdkTrapFocus } from '@angular/cdk/a11y';
import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, input, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AgentProfile, Model, PROVIDER_AUTH_METHODS, PROVIDER_STATUSES, Provider, asApiError } from '../../core/models';
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { ProviderDetail } from './provider-detail/provider-detail';
import {
  ICONS,
  MODEL_AVAILABILITY,
  billing,
  formatDate,
  formatDateTime,
  resultIcon,
  resultTone,
  statusIcon,
  statusTone,
} from './provider-view';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';
type Tab = 'connections' | 'models';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** Agent profiles listed on a card before the rest collapse into "+N more". */
const SHOWN_AGENTS = 3;

const TABS: readonly Tab[] = ['connections', 'models'];
const CAPABILITIES = [
  { key: 'tools', icon: ICONS.tools },
  { key: 'structured_output', icon: ICONS.structured },
  { key: 'images', icon: ICONS.images },
  { key: 'reasoning', icon: ICONS.reasoning },
] as const;

@Component({
  selector: 'saio-providers',
  imports: [CdkTrapFocus, NgTemplateOutlet, ProviderDetail, RouterLink, TranslocoPipe],
  templateUrl: './providers.html',
  styleUrl: './providers.scss',
})
export class Providers {
  /** Bound from the `provider` query parameter: the connection open in the drawer. */
  readonly provider = input<string | undefined>();
  /** Bound from the `tab` query parameter. */
  readonly tab = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly tabs = TABS;
  protected readonly capabilities = CAPABILITIES;
  protected readonly statusTone = statusTone;
  protected readonly statusIcon = statusIcon;
  protected readonly resultTone = resultTone;
  protected readonly resultIcon = resultIcon;
  protected readonly modelAvailability = MODEL_AVAILABILITY;
  protected readonly billing = billing;
  protected readonly statuses = PROVIDER_STATUSES;
  protected readonly authMethods = PROVIDER_AUTH_METHODS;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly providers = resource({ loader: () => this.api.listProviders() });
  private readonly models = resource({ loader: () => this.api.listModels() });
  private readonly agents = resource({ loader: () => this.api.listAgentProfiles() });
  private readonly sources = [this.session, this.providers, this.models, this.agents];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return this.connections().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly connections = computed<Provider[]>(() => (this.providers.hasValue() ? this.providers.value() : []));
  private readonly allModels = computed<Model[]>(() => (this.models.hasValue() ? this.models.value() : []));
  private readonly profiles = computed<AgentProfile[]>(() => (this.agents.hasValue() ? this.agents.value() : []));

  protected readonly selectedTab = computed<Tab>(() => (this.tab() === 'models' ? 'models' : 'connections'));

  /** Models are filtered by connection id; `all` shows every one. */
  protected readonly filter = signal('all');
  protected readonly modelRows = computed(() =>
    this.allModels()
      .filter((m) => this.filter() === 'all' || m.provider_id === this.filter())
      .map((model) => ({ model, provider: this.connections().find((p) => p.id === model.provider_id) }))
      .filter((row): row is { model: Model; provider: Provider } => row.provider !== undefined),
  );

  // UI gating only. The backend decides who may manage providers.
  protected readonly canManage = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'provider.manage'),
  );

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  /** Agent profiles that run on this connection: they name it in their model policy. */
  protected usedBy(provider: Provider): AgentProfile[] {
    return this.profiles().filter((a) => a.model_policy.provider === provider.name);
  }

  protected shown(provider: Provider): AgentProfile[] {
    return this.usedBy(provider).slice(0, SHOWN_AGENTS);
  }

  protected hidden(provider: Provider): AgentProfile[] {
    return this.usedBy(provider).slice(SHOWN_AGENTS);
  }

  /** The key of the singular or plural form of a counted noun. */
  protected countKey(noun: 'usedBy' | 'models', count: number): string {
    return `providers.counts.${noun}.${count === 1 ? 'one' : 'other'}`;
  }

  protected dateTime(iso: string): string {
    return formatDateTime(this.lang(), iso);
  }

  protected date(iso: string): string {
    return formatDate(this.lang(), iso);
  }

  protected tokens(value: number): string {
    return new Intl.NumberFormat(this.lang()).format(value);
  }

  protected selectTab(tab: Tab): void {
    void this.router.navigate(['/providers'], {
      queryParams: { tab: tab === 'models' ? 'models' : null, provider: null },
      queryParamsHandling: 'merge',
    });
  }

  /** Arrow keys move between tabs, as the tabs pattern expects. */
  protected moveTab(event: KeyboardEvent): void {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
    event.preventDefault();
    const next = TABS[(TABS.indexOf(this.selectedTab()) + 1) % TABS.length];
    this.selectTab(next);
    queueMicrotask(() => document.getElementById(`providers-tab-${next}`)?.focus());
  }

  protected closeDetail(): void {
    void this.router.navigate(['/providers'], { queryParams: { provider: null }, queryParamsHandling: 'merge' });
  }

  /** The drawer changed a connection: show what the backend now says. */
  protected refresh(): void {
    this.providers.reload();
  }
}
