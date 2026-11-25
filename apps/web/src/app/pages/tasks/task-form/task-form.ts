import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ElementRef, ResourceStatus, computed, effect, inject, input, resource, signal, untracked } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { AbstractControl, FormControl, FormGroup, ReactiveFormsModule } from '@angular/forms';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, PRIORITIES, Priority, SAIO_SOURCE, Task, asApiError } from '../../../core/models';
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
  readonly projectId = input.required<string>();

  /** Bound from the `:id` route parameter. Set when editing, absent when creating. */
  readonly id = input<string>();

  private readonly api = inject(SaioApi);
  private readonly destroyRef = inject(DestroyRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly priorities = PRIORITIES;

  /** Idle while creating, because `params` is then `undefined`. */
  private readonly task = resource({
    params: () => {
      const id = this.id();
      return id === undefined ? undefined : { projectId: this.projectId(), id };
    },
    loader: ({ params }) => this.api.getTask(params.projectId, params.id),
  });

  protected readonly editing = computed(() => this.id() !== undefined);
  protected readonly state = computed<ViewState>(() => {
    if (!this.editing() || LOADED.includes(this.task.status())) return 'ready';
    return this.task.status() === 'error' ? 'error' : 'loading';
  });

  protected readonly loadError = computed(() => asApiError(this.task.error()));

  private readonly loaded = computed<Task | undefined>(() => (this.task.hasValue() ? this.task.value() : undefined));

  protected readonly source = computed(() => this.loaded()?.source ?? SAIO_SOURCE);
  protected readonly external = computed(() => this.source() !== SAIO_SOURCE);

  protected readonly form = new FormGroup({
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
      this.projectId();
      this.id();
      this.submitted.set(false);
      this.actionError.set(null);
      untracked(() => this.syncForm(task));
    });
  }

  protected retry(): void {
    this.task.reload();
  }

  protected async save(): Promise<void> {
    if (this.external() || this.saving()) return;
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
    const projectId = this.projectId();
    this.saving.set(true);
    this.actionError.set(null);
    try {
      const saved = id
        ? await this.api.updateTask(projectId, id, content)
        : await this.api.createTask(projectId, content);
      if (this.destroyRef.destroyed || this.projectId() !== projectId || this.id() !== id) return;
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(id ? 'tasks.simulated.update' : 'tasks.simulated.create'));
      }
      await this.router.navigate(['/projects', projectId, 'tasks'], { queryParams: { task: saved.id } });
    } catch (error) {
      if (this.destroyRef.destroyed || this.projectId() !== projectId || this.id() !== id) return;
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.saving.set(false);
    }
  }

  private syncForm(task: Task | undefined): void {
    const form = this.form;
    if (task) {
      form.reset({
        title: task.title,
        description: task.description,
        acceptance: task.acceptance_criteria.join('\n'),
        priority: task.priority,
        labels: task.labels.join(', '),
      });
    } else {
      form.reset();
    }
    if (task && task.source !== SAIO_SOURCE) form.disable();
    else form.enable();
  }
}
