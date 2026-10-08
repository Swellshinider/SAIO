import { Component, ResourceStatus, computed, inject, input, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { Artifact, Project, Task, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { formatDateTime } from '../providers/provider-view';
import { shortHash } from './artifact-view';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

type FilterKey = 'project' | 'schema' | 'run';

@Component({
  selector: 'saio-artifacts',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './artifacts.html',
  styleUrl: './artifacts.scss',
})
export class Artifacts {
  /** Bound from the `project`, `schema` and `run` query parameters, so a filtered list can be linked. */
  readonly project = input<string | undefined>();
  readonly schema = input<string | undefined>();
  readonly run = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly shortHash = shortHash;

  private readonly artifacts = resource({ loader: () => this.api.listArtifacts() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly tasks = resource({ loader: () => this.api.listTasks() });
  private readonly sources = [this.artifacts, this.projects, this.tasks];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return this.all().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  private readonly all = computed<Artifact[]>(() => (this.artifacts.hasValue() ? this.artifacts.value() : []));
  private readonly projectList = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));
  private readonly taskList = computed<Task[]>(() => (this.tasks.hasValue() ? this.tasks.value() : []));

  protected readonly projectOptions = computed(() =>
    this.projectList().filter((p) => this.all().some((a) => a.project_id === p.id)),
  );
  protected readonly schemaOptions = computed(() => [...new Set(this.all().map((a) => a.schema))].sort());
  protected readonly runOptions = computed(() => [...new Set(this.all().map((a) => a.workflow_run_id))].sort());

  protected readonly rows = computed(() =>
    this.all().filter(
      (a) =>
        (!this.project() || a.project_id === this.project()) &&
        (!this.schema() || a.schema === this.schema()) &&
        (!this.run() || a.workflow_run_id === this.run()),
    ),
  );

  protected readonly filtered = computed(() => !!(this.project() || this.schema() || this.run()));

  /** How many versions each artifact has, to hint that a row has history. */
  protected readonly versionCount = computed(() => {
    const counts = new Map<string, number>();
    for (const a of this.all()) counts.set(a.lineage_id, (counts.get(a.lineage_id) ?? 0) + 1);
    return counts;
  });

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected projectName(id: string): string {
    return this.projectList().find((p) => p.id === id)?.name ?? id;
  }

  protected taskTitle(id: string): string | null {
    return this.taskList().find((t) => t.id === id)?.title ?? null;
  }

  protected dateTime(iso: string): string {
    return formatDateTime(this.lang(), iso);
  }

  protected setFilter(key: FilterKey, value: string): void {
    void this.router.navigate(['/artifacts'], { queryParams: { [key]: value || null }, queryParamsHandling: 'merge' });
  }

  protected clearFilters(): void {
    void this.router.navigate(['/artifacts'], { queryParams: { project: null, schema: null, run: null } });
  }

  /** A click anywhere on the row opens it; links and buttons inside keep their own action. */
  protected open(event: Event, id: string): void {
    if ((event.target as Element).closest('a, button')) return;
    void this.router.navigate(['/artifacts', id]);
  }
}
