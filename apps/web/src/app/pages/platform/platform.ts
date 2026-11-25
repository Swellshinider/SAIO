import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, Injector, ResourceStatus, afterNextRender, computed, effect, inject, input, resource, signal } from '@angular/core';
import { Router } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  ApiError,
  BUDGET_ACTIONS,
  BudgetAction,
  ESCALATIONS,
  Escalation,
  POLICY_NETWORK_MODES,
  PolicyNetworkMode,
  ToolPolicy,
  asApiError,
} from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import {
  ActionName,
  BUDGET_FIELDS,
  BudgetDraft,
  BudgetField,
  BudgetProblem,
  HARD_RULES,
  ICONS,
  POLICY_LISTS,
  PolicyList,
  TABS,
  Tab,
  budgetDraft,
  checkEntry,
  describedBy,
  errorKey,
  samePolicy,
  validateBudget,
} from './platform-view';

type ViewState = 'loading' | 'error' | 'ready';

/** Why an action failed: the code to show, the catalog key that explains it and, from the API, the correlation id. */
interface Failure {
  code: string;
  key: string;
  params?: Record<string, unknown>;
  reference?: string;
}

/** A problem with what was typed into one field. Never carries the typed text. */
interface FieldError {
  code: string;
  key: string;
}

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

const INTERNAL_ERROR: ApiError = { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };

@Component({
  selector: 'saio-platform',
  imports: [TranslocoPipe],
  templateUrl: './platform.html',
  styleUrl: './platform.scss',
})
export class Platform {
  /** Bound from the query parameters, so the open tab can be linked. */
  readonly projectId = input.required<string>();
  readonly tab = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly injector = inject(Injector);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private alive = true;

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly tabs = TABS;
  protected readonly budgetFields = BUDGET_FIELDS;
  protected readonly budgetActions = BUDGET_ACTIONS;
  protected readonly networkModes = POLICY_NETWORK_MODES;
  protected readonly escalations = ESCALATIONS;
  protected readonly policyLists = POLICY_LISTS;
  protected readonly hardRules = HARD_RULES;
  protected readonly describedBy = describedBy;

  private readonly settings = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.getPlatformSettings(params) });
  private readonly sources = [this.settings];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly selectedTab = computed<Tab>(() => TABS.find((t) => t === this.tab()) ?? 'budgets');

  // Feedback
  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<Failure | null>(null);

  // Budgets: `budgetEdits` holds the unsaved edits over the saved values.
  private readonly savedBudget = computed(() => (this.settings.hasValue() ? budgetDraft(this.settings.value().budget) : null));
  private readonly budgetEdits = signal<Partial<BudgetDraft>>({});
  protected readonly budgetProblems = signal<Partial<Record<BudgetField, BudgetProblem>>>({});

  // Tool policy: `policyEdit` is the draft, or `null` while it matches the saved policy.
  private readonly savedPolicy = computed<ToolPolicy | null>(() => (this.settings.hasValue() ? this.settings.value().tool_policy : null));
  private readonly policyEdit = signal<ToolPolicy | null>(null);
  protected readonly policy = computed(() => this.policyEdit() ?? this.savedPolicy());
  protected readonly policyDirty = computed(() => {
    const draft = this.policyEdit();
    const saved = this.savedPolicy();
    return draft !== null && saved !== null && !samePolicy(draft, saved);
  });
  protected readonly entryError = signal<(FieldError & { list: PolicyList }) | null>(null);

  constructor() {
    inject(DestroyRef).onDestroy(() => (this.alive = false));
    // A message belongs to the tab it was made on.
    effect(() => {
      this.selectedTab();
      this.result.set(null);
      this.actionError.set(null);
    });
  }

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  // Tabs
  protected selectTab(tab: Tab): void {
    void this.router.navigate(['/projects', this.projectId(), 'settings', 'policies'], { queryParams: { tab: tab === 'budgets' ? null : tab }, queryParamsHandling: 'merge' });
  }

  /** Arrow keys, Home and End move between tabs and activate them, as the tabs pattern expects. */
  protected moveTab(event: KeyboardEvent): void {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const at = TABS.indexOf(this.selectedTab());
    const to =
      event.key === 'Home' ? 0 : event.key === 'End' ? TABS.length - 1 : (at + (event.key === 'ArrowRight' ? 1 : TABS.length - 1)) % TABS.length;
    this.selectTab(TABS[to]);
    queueMicrotask(() => this.focus(`platform-tab-${TABS[to]}`));
  }

  // Budgets
  protected budgetValue(field: BudgetField): string {
    return this.budgetEdits()[field] ?? this.savedBudget()?.[field] ?? '';
  }

  protected budgetAction(): BudgetAction {
    return this.budgetEdits().on_threshold ?? this.savedBudget()?.on_threshold ?? 'warn';
  }

  protected editBudget(field: BudgetField, value: string): void {
    this.budgetEdits.update((e) => ({ ...e, [field]: value }));
    this.budgetProblems.update((problems) => {
      const next = { ...problems };
      delete next[field];
      return next;
    });
  }

  protected setBudgetAction(value: string): void {
    const action = BUDGET_ACTIONS.find((a) => a === value);
    if (action) this.budgetEdits.update((e) => ({ ...e, on_threshold: action }));
  }

  protected async saveBudgets(event: Event): Promise<void> {
    event.preventDefault();
    const saved = this.savedBudget();
    if (!saved) return;
    const { budget, problems } = validateBudget({ ...saved, ...this.budgetEdits() });
    this.budgetProblems.set(problems);
    if (!budget) {
      const count = Object.keys(problems).length;
      this.actionError.set({ code: 'VALIDATION_FAILED', key: `platform.budgets.errors.summary.${count === 1 ? 'one' : 'other'}`, params: { count } });
      this.announcer.announce(this.transloco.translate(`platform.budgets.errors.summary.${count === 1 ? 'one' : 'other'}`, { count }));
      const first = BUDGET_FIELDS.find((f) => problems[f.key]);
      if (first) afterNextRender(() => this.focus(`platform-budget-${first.key}`), { injector: this.injector });
      return;
    }
    const updated = await this.commit('budget', () => this.api.updatePlatformSettings(this.projectId(), { budget }));
    if (!updated) return;
    this.settings.set(updated);
    this.budgetEdits.set({});
    this.say(this.transloco.translate('platform.result.budgetSaved'));
    afterNextRender(() => this.focus('platform-budget-save'), { injector: this.injector });
  }

  protected resetBudgets(): void {
    this.budgetEdits.set({});
    this.budgetProblems.set({});
    this.actionError.set(null);
    this.say(this.transloco.translate('platform.result.budgetReset'));
  }

  // Tool policy
  protected setNetworkMode(value: string): void {
    const mode = POLICY_NETWORK_MODES.find((m) => m === value);
    if (mode) this.editPolicy((p) => ({ ...p, network_mode: mode as PolicyNetworkMode }));
  }

  protected setEscalation(value: string): void {
    const escalation = ESCALATIONS.find((e) => e === value);
    if (escalation) this.editPolicy((p) => ({ ...p, escalation_default: escalation as Escalation }));
  }

  protected addEntry(event: Event, list: PolicyList, input: HTMLInputElement): void {
    event.preventDefault();
    const policy = this.policy();
    if (!policy) return;
    const checked = checkEntry(list, input.value, policy[list]);
    if ('problem' in checked) {
      this.entryError.set({ list, code: checked.code, key: `platform.policy.errors.${checked.problem}` });
      this.focus(`platform-add-${list}`);
      return;
    }
    this.entryError.set(null);
    this.editPolicy((p) => ({ ...p, [list]: [...p[list], checked.value] }));
    input.value = '';
    this.say(this.transloco.translate('platform.result.entryAdded', { value: checked.value, list: this.noun(list) }));
    this.focus(`platform-add-${list}`);
  }

  protected removeEntry(list: PolicyList, value: string): void {
    this.entryError.set(null);
    this.editPolicy((p) => ({ ...p, [list]: p[list].filter((v) => v !== value) }));
    this.say(this.transloco.translate('platform.result.entryRemoved', { value, list: this.noun(list) }));
    afterNextRender(() => this.focus(`platform-add-${list}`), { injector: this.injector });
  }

  protected resetPolicy(): void {
    this.policyEdit.set(null);
    this.entryError.set(null);
    this.actionError.set(null);
    this.say(this.transloco.translate('platform.result.policyReset'));
  }

  protected async savePolicy(): Promise<void> {
    const draft = this.policyEdit();
    if (!draft || !this.policyDirty()) return;
    const updated = await this.commit('policy', () => this.api.updatePlatformSettings(this.projectId(), { tool_policy: draft }));
    if (!updated) return;
    this.settings.set(updated);
    this.policyEdit.set(null);
    this.say(this.transloco.translate('platform.result.policySaved'));
    afterNextRender(() => this.focus('platform-policy-save'), { injector: this.injector });
  }

  // Secrets
  private editPolicy(change: (policy: ToolPolicy) => ToolPolicy): void {
    const current = this.policy();
    if (current) this.policyEdit.set(change(current));
  }

  private noun(list: PolicyList): string {
    return this.transloco.translate(`platform.policy.lists.${list}.noun`);
  }

  /** Runs a change and returns its result, or `null` after recording why it failed. */
  private async commit<T>(action: ActionName, call: () => Promise<T>): Promise<T | null> {
    if (this.busy()) return null;
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      return await call();
    } catch (error) {
      const failure = asApiError(error) ?? INTERNAL_ERROR;
      this.actionError.set({ code: failure.code, key: errorKey(action, failure.code), reference: failure.correlation_id });
      // The page is stale when the item is gone or someone changed it.
      if (this.alive && (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND')) this.sources.forEach((s) => s.reload());
      return null;
    } finally {
      this.busy.set(false);
    }
  }

  private say(text: string): void {
    this.result.set(text);
    this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('platform.simulated')}` : text);
  }

  private focus(id: string): void {
    document.getElementById(id)?.focus();
  }
}
