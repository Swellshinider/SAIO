import { CdkTrapFocus } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AUDIT_ACTOR_KINDS, AUDIT_RESULTS, AuditEvent, Project, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { formatDateTime } from '../providers/provider-view';
import { ACTOR_ICON, ICONS, ORGANIZATION, RESULT_ICON, RESULT_TONE } from './audit-view';

type ViewState = 'loading' | 'error' | 'denied' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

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

  private readonly events = resource({ loader: () => this.api.listAuditEvents() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly sources = [this.events, this.projects, this.session];

  protected readonly state = computed<ViewState>(() => {
    if (this.events.status() === 'error' && asApiError(this.events.error())?.code === 'PERMISSION_DENIED') {
      return 'denied';
    }
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return this.all().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  private readonly all = computed<AuditEvent[]>(() => (this.events.hasValue() ? this.events.value() : []));
  private readonly projectList = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));

  /** Owners and Admins read organization-level events too; for everyone else the log is scoped to their projects. */
  protected readonly scoped = computed(() => {
    const role = this.session.hasValue() ? this.session.value().user.role : null;
    return role !== null && role !== 'owner' && role !== 'admin';
  });

  protected readonly projectOptions = computed(() =>
    this.projectList().filter((p) => this.all().some((e) => e.project_id === p.id)),
  );
  protected readonly hasOrganizationEvents = computed(() => this.all().some((e) => e.project_id === null));
  protected readonly runOptions = computed(() =>
    [...new Set(this.all().flatMap((e) => (e.workflow_run_id ? [e.workflow_run_id] : [])))].sort(),
  );

  protected readonly rows = computed(() => {
    const q = this.q()?.trim().toLowerCase();
    return this.all().filter(
      (e) =>
        (!q || [e.action, e.actor.label, e.target?.label ?? '', e.id].some((v) => v.toLowerCase().includes(q))) &&
        (!this.project() || (this.project() === ORGANIZATION ? e.project_id === null : e.project_id === this.project())) &&
        (!this.actor() || e.actor.kind === this.actor()) &&
        (!this.result() || e.result === this.result()) &&
        (!this.run() || e.workflow_run_id === this.run()),
    );
  });

  protected readonly filtered = computed(() => !!(this.q() || this.project() || this.actor() || this.result() || this.run()));

  /** The event open in the drawer. An id that is not in the log (or not visible) opens nothing. */
  protected readonly selected = computed(() => this.all().find((e) => e.id === this.event()) ?? null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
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
