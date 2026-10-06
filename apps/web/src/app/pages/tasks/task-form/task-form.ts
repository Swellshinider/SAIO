import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ElementRef, ResourceStatus, computed, effect, inject, input, resource, signal, untracked } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { AbstractControl, FormControl, FormGroup, ReactiveFormsModule, Validators } from '@angular/forms';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, PRIORITIES, Priority, SAIO_SOURCE, Task, asApiError } from '../../../core/models';
import { hasPermission } from '../../../core/permissions';
import { SaioApi } from '../../../core/saio-api';

type ViewState = 'loading' | 'error' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** One entry per non-blank item, trimmed. */
function split(text: string, separator: string | RegExp): string[] {
  return text
    .split(separator)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** A title of only spaces is no title. */
const titleRequired = (control: AbstractControl) => (String(control.value).trim() ? null : { required: true });

@Component({
  selector: 'saio-task-form',
  imports: [ReactiveFormsModule, RouterLink, TranslocoPipe],
  templateUrl: './task-form.html',
  styleUrl: './task-form.scss',
})
export class TaskForm {
  /** Bound from the `:id` route parameter. Set when editing, absent when creating. */
  readonly id = input<string>();

  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly priorities = PRIORITIES;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  /** Idle while creating, because `params` is then `undefined`. */
  private readonly task = resource({
    params: () => this.id(),
    loader: ({ params }) => this.api.getTask(params),
  });

  protected readonly editing = computed(() => this.id() !== undefined);
  private readonly sources = computed(() =>
    this.editing() ? [this.session, this.projects, this.task] : [this.session, this.projects],
  );

  protected readonly state = computed<ViewState>(() => {
    if (this.sources().some((s) => s.status() === 'error')) return 'error';
    return this.sources().every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources().find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  private readonly loaded = computed<Task | undefined>(() => (this.task.hasValue() ? this.task.value() : undefined));

  // UI gating only. The backend checks authority again on save.
  private readonly manageable = computed(() => {
    if (!this.session.hasValue() || !this.projects.hasValue()) return [];
    const session = this.session.value();
    return this.projects.value().filter((p) => hasPermission(session, 'task.manage', p.id));
  });

  /** Creating: the projects the actor can manage. Editing: the task's own project, which cannot change. */
  protected readonly projectOptions = computed(() => {
    const task = this.loaded();
    if (!this.editing()) return this.manageable();
    return (this.projects.hasValue() ? this.projects.value() : []).filter((p) => p.id === task?.project_id);
  });

  /** Why the form cannot be saved, if it cannot. Only meaningful once the page is `ready`. */
  protected readonly lockedBy = computed<'external' | 'restricted' | null>(() => {
    if (this.state() !== 'ready') return null;
    const task = this.loaded();
    if (!this.editing()) return this.manageable().length === 0 ? 'restricted' : null;
    if (!task) return null;
    if (task.source !== SAIO_SOURCE) return 'external';
    return this.manageable().some((p) => p.id === task.project_id) ? null : 'restricted';
  });
  protected readonly source = computed(() => this.loaded()?.source ?? SAIO_SOURCE);

  protected readonly form = new FormGroup({
    project_id: new FormControl('', { nonNullable: true, validators: [Validators.required] }),
    title: new FormControl('', { nonNullable: true, validators: [titleRequired] }),
    description: new FormControl('', { nonNullable: true }),
    acceptance: new FormControl('', { nonNullable: true }),
    priority: new FormControl<Priority>('medium', { nonNullable: true }),
    labels: new FormControl('', { nonNullable: true }),
  });

  protected readonly submitted = signal(false);
  protected readonly saving = signal(false);
  protected readonly actionError = signal<ApiError | null>(null);

  // `touched` is not a signal; listening to the control's events keeps the error in step.
  private readonly titleEvents = toSignal(this.form.controls.title.events);
  protected readonly titleInvalid = computed(() => {
    this.titleEvents();
    const title = this.form.controls.title;
    return title.invalid && (title.touched || this.submitted());
  });

  constructor() {
    effect(() => {
      const task = this.loaded();
      const options = this.projectOptions();
      const locked = this.lockedBy() !== null;
      untracked(() => this.syncForm(task, options[0]?.id, locked));
    });
  }

  protected retry(): void {
    this.sources()
      .filter((s) => s.status() === 'error')
      .forEach((s) => s.reload());
  }

  protected async save(): Promise<void> {
    this.submitted.set(true);
    if (this.form.invalid) {
      this.host.nativeElement.querySelector<HTMLElement>('#task-title')?.focus();
      return;
    }
    const value = this.form.getRawValue();
    const content = {
      title: value.title.trim(),
      description: value.description.trim(),
      acceptance_criteria: split(value.acceptance, '\n'),
      priority: value.priority,
      labels: split(value.labels, ','),
    };
    const id = this.id();
    this.saving.set(true);
    this.actionError.set(null);
    try {
      const saved = id
        ? await this.api.updateTask(id, content)
        : await this.api.createTask({ project_id: value.project_id, ...content });
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(id ? 'tasks.simulated.update' : 'tasks.simulated.create'));
      }
      await this.router.navigate(['/tasks'], { queryParams: { task: saved.id } });
    } catch (error) {
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.saving.set(false);
    }
  }

  private syncForm(task: Task | undefined, firstProject: string | undefined, locked: boolean): void {
    const form = this.form;
    if (task) {
      form.reset({
        project_id: task.project_id,
        title: task.title,
        description: task.description,
        acceptance: task.acceptance_criteria.join('\n'),
        priority: task.priority,
        labels: task.labels.join(', '),
      });
    } else if (!form.controls.project_id.value && firstProject) {
      form.controls.project_id.setValue(firstProject);
    }
    if (locked) {
      form.disable();
    } else {
      form.enable();
      // A task cannot move to another project.
      if (task) form.controls.project_id.disable();
    }
  }
}
