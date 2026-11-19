import { CdkTrapFocus } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, linkedSignal, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  AUDIT_ACTOR_KINDS,
  AUDIT_RESULTS,
  ApiError,
  AuditEvent,
  AuditQuery,
  ORGANIZATION,
  Page,
  Project,
  asApiError,
} from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { formatDateTime } from '../providers/provider-view';
import { ACTOR_ICON, ICONS, RESULT_ICON, RESULT_TONE } from './audit-view';

type ViewState = 'loading' | 'error' | 'denied' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

const PAGE_SIZE = 50;

interface Loaded {
  items: AuditEvent[];
  /** Where the next older page starts; `null` on the last page. */
  cursor: string | null;
}

type FilterKey = 'q' | 'project' | 'actor' | 'result' | 'run';

@Component({
  selector: 'saio-audit',
  imports: [CdkTrapFocus, RouterLink, TranslocoPipe],
  templateUrl: './audit.html',
  styleUrl: './audit.scss',
})
export class Audit {
  /** Bound from the query parameters, so a filtered log and an open event can be linked. */
  readonly q = input<string | undefined>();
  readonly project = input<string | undefined>();
  readonly actor = input<string | undefined>();
  readonly result = input<string | undefined>();
  readonly run = input<string | undefined>();
  readonly event = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly actorIcon = ACTOR_ICON;
  protected readonly resultIcon = RESULT_ICON;
  protected readonly resultTone = RESULT_TONE;
  protected readonly organization = ORGANIZATION;
  protected readonly actorKinds = AUDIT_ACTOR_KINDS;
  protected readonly results = AUDIT_RESULTS;

  /** The filters, as the server takes them: it filters, orders and pages, the browser only shows. */
  private readonly query = computed<AuditQuery>(() => ({
    q: this.q()?.trim() || undefined,
    project_id: this.project() || undefined,
    actor_kind: AUDIT_ACTOR_KINDS.find((k) => k === this.actor()),
    result: AUDIT_RESULTS.find((r) => r === this.result()),
    workflow_run_id: this.run() || undefined,
  }));

  private readonly events = resource({
    params: () => this.query(),
    loader: ({ params }) => this.api.listAuditEvents({ ...params, limit: PAGE_SIZE }),
  });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly runs = resource({ loader: () => this.api.listWorkflowRuns() });
  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly sources = [this.events, this.projects, this.runs, this.session];

  /**
   * What is on screen: the newest page for the current filters, plus the older pages asked for. A filter change keeps
   * the old list until the new first page arrives, then starts over.
   */
  private readonly list = linkedSignal<Page<AuditEvent> | undefined, Loaded | undefined>({
    source: () => (this.events.hasValue() ? this.events.value() : undefined),
    computation: (page, previous) => (page ? { items: page.items, cursor: page.next_cursor } : previous?.value),
  });
  protected readonly loadingMore = signal(false);
  protected readonly moreError = signal<ApiError | null>(null);
  protected readonly hasMore = computed(() => !!this.list()?.cursor);

  protected readonly rows = computed<AuditEvent[]>(() => this.list()?.items ?? []);

  protected readonly state = computed<ViewState>(() => {
    if (this.events.status() === 'error' && asApiError(this.events.error())?.code === 'PERMISSION_DENIED') {
      return 'denied';
    }
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.list() || !this.sources.every((s) => s === this.events || LOADED.includes(s.status()))) return 'loading';
    return this.rows().length === 0 && !this.filtered() ? 'empty' : 'ready';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  private readonly projectList = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));

  /** Owners and Admins read organization-level events too; for everyone else the log is scoped to their projects. */
  protected readonly scoped = computed(() => {
    const role = this.session.hasValue() ? this.session.value().user.role : null;
    return role !== null && role !== 'owner' && role !== 'admin';
  });

  protected readonly projectOptions = this.projectList;
  protected readonly runOptions = computed(() => {
    const ids = this.runs.hasValue() ? this.runs.value().map((r) => r.id) : [];
    const current = this.run();
    return [...new Set(current ? [...ids, current] : ids)].sort();
  });

  protected readonly filtered = computed(() => !!(this.q() || this.project() || this.actor() || this.result() || this.run()));

  /** An event that the loaded pages do not hold (a deep link) is looked up by id, the way a person would search for it. */
  private readonly linked = resource({
    params: () => {
      const id = this.event();
      return id && this.list() && !this.rows().some((e) => e.id === id) ? id : undefined;
    },
    loader: async ({ params }) =>
      (await this.api.listAuditEvents({ q: params, limit: 200 })).items.find((e) => e.id === params) ?? null,
  });

  /** The event open in the drawer. An id that is not in the log (or not visible) opens nothing. */
  protected readonly selected = computed(
    () => this.rows().find((e) => e.id === this.event()) ?? (this.linked.hasValue() ? this.linked.value() : null),
  );

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected async loadMore(): Promise<void> {
    const cursor = this.list()?.cursor;
    const first = this.events.hasValue() ? this.events.value() : undefined;
    if (!cursor || this.loadingMore()) return;
    this.loadingMore.set(true);
    this.moreError.set(null);
    try {
      const next = await this.api.listAuditEvents({ ...this.query(), limit: PAGE_SIZE, cursor });
      // The filters changed while this was in flight: its page belongs to a list that is gone.
      if ((this.events.hasValue() ? this.events.value() : undefined) !== first) return;
      this.list.update((l) => l && { items: [...l.items, ...next.items], cursor: next.next_cursor });
    } catch (error) {
      this.moreError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.loadingMore.set(false);
    }
  }

  protected projectName(id: string | null): string | null {
    return id === null ? null : (this.projectList().find((p) => p.id === id)?.name ?? id);
  }

  protected isSelf(userId: string): boolean {
    return this.session.hasValue() && this.session.value().user.id === userId;
  }

  protected dateTime(iso: string): string {
    return formatDateTime(this.lang(), iso);
  }

  protected setFilter(key: FilterKey, value: string): void {
    void this.router.navigate(['/audit'], {
      queryParams: { [key]: value || null },
      queryParamsHandling: 'merge',
      replaceUrl: key === 'q',
    });
  }

  protected clearFilters(): void {
    void this.router.navigate(['/audit'], {
      queryParams: { q: null, project: null, actor: null, result: null, run: null },
      queryParamsHandling: 'merge',
    });
  }

  /** A click anywhere on the row opens it; links and buttons inside keep their own action. */
  protected open(event: Event, id: string): void {
    if ((event.target as Element).closest('a, button')) return;
    this.openEvent(id);
  }

  protected openEvent(id: string): void {
    void this.router.navigate(['/audit'], { queryParams: { event: id }, queryParamsHandling: 'merge' });
  }

  protected closeDetail(): void {
    void this.router.navigate(['/audit'], { queryParams: { event: null }, queryParamsHandling: 'merge' });
  }
}
