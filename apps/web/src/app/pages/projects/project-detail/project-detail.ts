import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ResourceStatus, computed, inject, input, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, ProjectMemberDetail, asApiError } from '../../../core/models';
import { effectiveRole, hasPermission } from '../../../core/permissions';
import { SaioApi } from '../../../core/saio-api';

type ViewState = 'loading' | 'error' | 'notFound' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-project-detail',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './project-detail.html',
  styleUrl: './project-detail.scss',
})
export class ProjectDetail {
  /** Bound from the `:id` route parameter. Changing it loads the new project. */
  readonly id = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly project = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.getProject(params),
  });
  private readonly repositories = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.listRepositories(params),
  });
  private readonly members = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.listProjectMembers(params),
  });
  private readonly sources = [this.session, this.project, this.repositories, this.members];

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
  protected readonly detail = computed(() => this.project.value());
  protected readonly repositoryList = computed(() => this.repositories.value() ?? []);
  protected readonly memberList = computed(() => this.members.value() ?? []);

  protected readonly myRole = computed(() =>
    this.session.hasValue() ? effectiveRole(this.session.value(), this.id()) : null,
  );
  protected readonly myId = computed(() => (this.session.hasValue() ? this.session.value().user.id : null));

  // UI gating only. The backend decides on every operation.
  protected readonly canManage = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'project.manage', this.id()),
  );

  protected readonly canAudit = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'audit.read', this.id()),
  );

  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeZone: 'UTC' }).format(new Date(iso));
  }

  protected countKey(noun: 'repositories' | 'members', count: number): string {
    return `projects.counts.${noun}.${count === 1 ? 'one' : 'other'}`;
  }

  protected async toggle(member: ProjectMemberDetail): Promise<void> {
    if (!this.canManage() || this.busy()) return;
    const enabled = !member.approval_grant_enabled;
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      await this.api.setApprovalGrant(this.id(), member.user_id, enabled);
      this.members.reload();
      const text = this.transloco.translate(`projects.detail.grant.${enabled ? 'on' : 'off'}`, { name: member.display_name });
      this.result.set(text);
      this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('projects.simulated.grant')}` : text);
    } catch (error) {
      const failure = asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };
      this.actionError.set(failure);
      // The page is stale when someone else changed the member or access was lost.
      if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') this.sources.slice(1).forEach((s) => s.reload());
    } finally {
      this.busy.set(false);
    }
  }
}
