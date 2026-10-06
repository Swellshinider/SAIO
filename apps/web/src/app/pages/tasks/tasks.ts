import { CdkTrapFocus, LiveAnnouncer } from '@angular/cdk/a11y';
import { CdkDrag, CdkDragDrop, CdkDropList, CdkDropListGroup } from '@angular/cdk/drag-drop';
import { Component, ResourceStatus, WritableSignal, computed, inject, input, resource, signal } from '@angular/core';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { PRIORITIES, Task, TASK_STATUSES, TaskStatus, WorkflowRun, asApiError } from '../../core/models';
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { stateTone } from '../workflows/state-tone';
import { TaskDetail } from './task-detail/task-detail';
import { TaskActionError, openBlockers, taskActionError } from './task-errors';
import { priorityTone, statusTone } from './task-tone';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** Labels shown on a card before the rest collapse into "+N". */
const SHOWN_LABELS = 2;

@Component({
  selector: 'saio-tasks',
  imports: [CdkDrag, CdkDropList, CdkDropListGroup, CdkTrapFocus, RouterLink, TaskDetail, TranslocoPipe],
  templateUrl: './tasks.html',
  styleUrl: './tasks.scss',
})
export class Tasks {
  /** Bound from the `task` query parameter: the task open in the drawer. */
  readonly task = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly priorities = PRIORITIES;
  protected readonly statuses = TASK_STATUSES;
  protected readonly runTone = stateTone;
  protected readonly priorityTone = priorityTone;
  protected readonly statusTone = statusTone;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly tasks = resource({ loader: () => this.api.listTasks() });
  private readonly runs = resource({ loader: () => this.api.listWorkflowRuns() });
  private readonly sources = [this.session, this.projects, this.tasks, this.runs];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return this.allTasks().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  private readonly allTasks = computed<Task[]>(() => (this.tasks.hasValue() ? this.tasks.value() : []));
  private readonly allRuns = computed<WorkflowRun[]>(() => (this.runs.hasValue() ? this.runs.value() : []));
  protected readonly projectList = computed(() => (this.projects.hasValue() ? this.projects.value() : []));

  /** Runs per task, latest first. */
  private readonly runsByTask = computed(() => {
    const byTask = new Map<string, WorkflowRun[]>();
    for (const run of this.allRuns()) byTask.set(run.task_id, [...(byTask.get(run.task_id) ?? []), run]);
    for (const list of byTask.values()) list.sort((a, b) => b.started_at.localeCompare(a.started_at));
    return byTask;
  });

  // Filters. An empty string means "all".
  protected readonly search = signal('');
  protected readonly project = signal('');
  protected readonly source = signal('');
  protected readonly priority = signal('');
  protected readonly label = signal('');
  protected readonly filtering = computed(() =>
    [this.search().trim(), this.project(), this.source(), this.priority(), this.label()].some(Boolean),
  );

  protected readonly sourceOptions = computed(() => {
    const present = new Set(this.allTasks().map((t) => t.source));
    return [...present].sort();
  });
  protected readonly labelOptions = computed(() =>
    [...new Set(this.allTasks().flatMap((t) => t.labels))].sort((a, b) => a.localeCompare(b)),
  );

  protected readonly visible = computed(() => {
    const query = this.search().trim().toLowerCase();
    return this.allTasks().filter(
      (t) =>
        (!query || [t.title, t.external_id ?? '', ...t.labels].some((s) => s.toLowerCase().includes(query))) &&
        (!this.project() || t.project_id === this.project()) &&
        (!this.source() || t.source === this.source()) &&
        (!this.priority() || t.priority === this.priority()) &&
        (!this.label() || t.labels.includes(this.label())),
    );
  });

  protected readonly columns = computed(() =>
    TASK_STATUSES.map((status) => ({ status, items: this.visible().filter((t) => t.status === status) })),
  );

  /** The column shown on narrow screens, where the board is one column at a time. */
  protected readonly selectedStatus = signal<TaskStatus>('open');
  /** The column a card is being dragged over. */
  protected readonly overStatus = signal<TaskStatus | null>(null);

  // UI gating only. The backend decides on every operation.
  protected readonly canCreate = computed(() => this.session.hasValue() && this.projectList().some((p) => this.allowed('task.manage', p.id)));
  protected readonly restricted = computed(
    () =>
      this.state() === 'ready' &&
      (!this.canCreate() || this.allTasks().some((t) => !this.canManage(t) || !this.canStart(t))),
  );

  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<TaskActionError | null>(null);

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected pick(target: WritableSignal<string>, event: Event): void {
    target.set((event.target as HTMLInputElement | HTMLSelectElement).value);
  }

  protected clearFilters(): void {
    for (const filter of [this.search, this.project, this.source, this.priority, this.label]) filter.set('');
  }

  protected projectName(id: string): string {
    return this.projectList().find((p) => p.id === id)?.name ?? id;
  }

  protected canManage(task: Task): boolean {
    return this.allowed('task.manage', task.project_id);
  }

  protected canStart(task: Task): boolean {
    return this.allowed('workflow.execute', task.project_id);
  }

  protected latestRun(task: Task): WorkflowRun | undefined {
    return this.runsByTask().get(task.id)?.[0];
  }

  protected runCount(task: Task): number {
    return this.runsByTask().get(task.id)?.length ?? 0;
  }

  protected blockers(task: Task): number {
    return task.status === 'done' ? 0 : openBlockers(task, this.allTasks());
  }

  protected shownLabels(task: Task): string[] {
    return task.labels.slice(0, SHOWN_LABELS);
  }

  protected hiddenLabels(task: Task): string[] {
    return task.labels.slice(SHOWN_LABELS);
  }

  protected newTask(): void {
    void this.router.navigate(['/tasks/new']);
  }

  protected closeDetail(): void {
    void this.router.navigate(['/tasks'], { queryParams: { task: null }, queryParamsHandling: 'merge' });
  }

  /** The drawer changed a task: show what the backend now says. */
  protected refresh(): void {
    this.tasks.reload();
    this.runs.reload();
  }

  protected drop(event: CdkDragDrop<TaskStatus, TaskStatus, Task>): void {
    this.overStatus.set(null);
    if (event.previousContainer !== event.container) void this.move(event.item.data, event.container.data);
  }

  protected moveFromSelect(event: Event, task: Task): void {
    const select = event.target as HTMLSelectElement;
    const status = select.value as TaskStatus;
    select.value = '';
    if (status) void this.move(task, status);
  }

  /**
   * The lists are never edited here: the board re-renders from the reloaded resource, so a
   * move the backend refuses leaves the card where it was.
   */
  protected async move(task: Task, status: TaskStatus): Promise<void> {
    if (task.status === status || !this.canManage(task) || this.busy()) return;
    await this.perform(task, status, async () => {
      await this.api.updateTask(task.id, { status });
      this.tasks.reload();
      const text = this.transloco.translate('tasks.moved', {
        title: task.title,
        status: this.transloco.translate(`tasks.status.${status}`),
      });
      this.result.set(text);
      this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('tasks.simulated.move')}` : text);
    });
  }

  protected async start(task: Task): Promise<void> {
    if (!this.canStart(task) || this.busy()) return;
    await this.perform(task, 'start', async () => {
      const run = await this.api.startWorkflowRun(task.id);
      if (this.simulated) this.announcer.announce(this.transloco.translate('tasks.simulated.start'));
      await this.router.navigate(['/workflows', run.id]);
    });
  }

  private async perform(task: Task, intent: TaskStatus | 'start', action: () => Promise<void>): Promise<void> {
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      await action();
    } catch (error) {
      const failure = taskActionError(error, task, intent, this.allTasks(), this.allRuns());
      this.actionError.set(failure);
      // The board is stale when someone else changed the task or access was lost.
      if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') this.refresh();
    } finally {
      this.busy.set(false);
    }
  }

  private allowed(permission: 'task.manage' | 'workflow.execute', projectId: string): boolean {
    return this.session.hasValue() && hasPermission(this.session.value(), permission, projectId);
  }
}
