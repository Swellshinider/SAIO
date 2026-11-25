import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ResourceStatus, computed, effect, inject, input, output, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { SAIO_SOURCE, Task, TASK_STATUSES, TaskStatus, WorkflowRun, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';
import { stateTone } from '../../workflows/state-tone';
import { TaskActionError, taskActionError } from '../task-errors';
import { priorityTone, statusTone } from '../task-tone';

type ViewState = 'loading' | 'error' | 'ready';
type Outcome = 'move' | 'sync';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-task-detail',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './task-detail.html',
  styleUrl: './task-detail.scss',
})
export class TaskDetail {
  readonly projectId = input.required<string>();

  /** The task to show. Changing it loads the new one. */
  readonly id = input.required<string>();
  /** The person asked to leave the detail (only offered when the task cannot be shown). */
  readonly closed = output<void>();
  /** A task was changed here, so a list showing it should reload. */
  readonly changed = output<void>();

  private readonly api = inject(SaioApi);
  private readonly destroyRef = inject(DestroyRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly statuses = TASK_STATUSES;
  protected readonly runTone = stateTone;
  protected readonly statusTone = statusTone;
  protected readonly priorityTone = priorityTone;

  private readonly task = resource({
    params: () => ({ projectId: this.projectId(), id: this.id() }),
    loader: ({ params }) => this.api.getTask(params.projectId, params.id),
  });
  // Titles and status of related tasks, and the runs of this one.
  private readonly tasks = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listTasks(params) });
  private readonly runs = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listWorkflowRuns(params) });
  private readonly sources = [this.task, this.tasks, this.runs];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  /** Only read when `state()` is `ready`. */
  protected readonly detail = computed(() => this.task.value());

  protected readonly relations = computed(() => {
    const task = this.detail();
    return task
      ? [
          { label: 'tasks.detail.dependsOn', ids: task.dependencies },
          { label: 'tasks.detail.blockedBy', ids: task.blocked_by },
          { label: 'tasks.detail.related', ids: task.related_tasks },
        ]
      : [];
  });

  protected readonly isSaio = computed(() => this.detail()?.source === SAIO_SOURCE);

  protected readonly taskRuns = computed<WorkflowRun[]>(() =>
    (this.runs.hasValue() ? this.runs.value() : [])
      .filter((r) => r.task_id === this.id())
      .sort((a, b) => b.started_at.localeCompare(a.started_at)),
  );

  /** `metadata` comes from the source system, so only a web address is ever linked. */
  protected readonly externalUrl = computed(() => {
    const url = this.detail()?.metadata['url'];
    if (typeof url !== 'string') return null;
    try {
      return ['https:', 'http:'].includes(new URL(url).protocol) ? url : null;
    } catch {
      return null;
    }
  });
  protected readonly syncedAt = computed(() => {
    const at = this.detail()?.metadata['synced_at'];
    return typeof at === 'string' ? at : null;
  });

  protected readonly busy = signal(false);
  protected readonly outcome = signal<Outcome | null>(null);
  protected readonly actionError = signal<TaskActionError | null>(null);

  constructor() {
    effect(() => {
      this.projectId();
      this.id();
      this.outcome.set(null);
      this.actionError.set(null);
    });
  }

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(
      new Date(iso),
    );
  }

  /** A related task as the actor can see it, or `undefined` when it is hidden or gone. */
  protected related(id: string): Task | undefined {
    return this.tasks.hasValue() ? this.tasks.value().find((t) => t.id === id) : undefined;
  }

  protected moveFromSelect(event: Event, task: Task): void {
    const select = event.target as HTMLSelectElement;
    const status = select.value as TaskStatus;
    select.value = '';
    if (status && status !== task.status) {
      void this.perform(task, status, async () => {
        const updated = await this.api.updateTask(task.project_id, task.id, { status });
        if (!this.destroyRef.destroyed && this.projectId() === task.project_id && this.id() === task.id) this.task.set(updated);
        return 'move';
      });
    }
  }

  protected sync(task: Task): void {
    void this.perform(task, 'sync', async () => {
      const updated = await this.api.syncTask(task.project_id, task.id);
      if (!this.destroyRef.destroyed && this.projectId() === task.project_id && this.id() === task.id) this.task.set(updated);
      return 'sync';
    });
  }

  protected async start(task: Task): Promise<void> {
    this.busy.set(true);
    this.actionError.set(null);
    this.outcome.set(null);
    try {
      const run = await this.api.startWorkflowRun(task.project_id, task.id);
      if (this.destroyRef.destroyed || this.projectId() !== task.project_id || this.id() !== task.id) return;
      this.changed.emit();
      if (this.simulated) this.announcer.announce(this.transloco.translate('tasks.simulated.start'));
      await this.router.navigate(['/projects', task.project_id, 'workflows', run.id]);
    } catch (error) {
      this.fail(error, task, 'start');
    } finally {
      this.busy.set(false);
    }
  }

  private async perform(task: Task, intent: TaskStatus | 'sync', action: () => Promise<Outcome>): Promise<void> {
    this.busy.set(true);
    this.actionError.set(null);
    this.outcome.set(null);
    try {
      const outcome = await action();
      if (this.destroyRef.destroyed || this.projectId() !== task.project_id || this.id() !== task.id) return;
      this.outcome.set(outcome);
      this.tasks.reload();
      this.runs.reload();
      this.changed.emit();
      if (this.simulated) this.announcer.announce(this.transloco.translate(`tasks.simulated.${this.outcome()}`));
    } catch (error) {
      this.fail(error, task, intent);
    } finally {
      this.busy.set(false);
    }
  }

  private fail(error: unknown, task: Task, intent: TaskStatus | 'start' | 'sync'): void {
    if (this.destroyRef.destroyed || this.projectId() !== task.project_id || this.id() !== task.id) return;
    const failure = taskActionError(
      error,
      task,
      intent,
      this.tasks.hasValue() ? this.tasks.value() : [],
      this.runs.hasValue() ? this.runs.value() : [],
    );
    this.actionError.set(failure);
    // The task is stale when someone else changed it or access was lost.
    if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') {
      this.task.reload();
      this.tasks.reload();
      this.runs.reload();
    }
  }
}
