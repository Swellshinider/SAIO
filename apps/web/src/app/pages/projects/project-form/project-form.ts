import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, ElementRef, ResourceStatus, computed, effect, inject, resource, signal, untracked } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { AbstractControl, FormControl, FormGroup, ReactiveFormsModule } from '@angular/forms';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, asApiError } from '../../../core/models';
import { hasPermission } from '../../../core/permissions';
import { SaioApi } from '../../../core/saio-api';

type ViewState = 'loading' | 'error' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** A name of only spaces is no name. */
const nameRequired = (control: AbstractControl) => (String(control.value).trim() ? null : { required: true });

@Component({
  selector: 'saio-project-form',
  imports: [ReactiveFormsModule, RouterLink, TranslocoPipe],
  templateUrl: './project-form.html',
  styleUrl: './project-form.scss',
})
export class ProjectForm {
  private readonly api = inject(SaioApi);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);

  protected readonly simulated = this.api.simulation !== null;

  private readonly session = resource({ loader: () => this.api.getSession() });

  protected readonly state = computed<ViewState>(() => {
    const status = this.session.status();
    if (status === 'error') return 'error';
    return LOADED.includes(status) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => (this.session.status() === 'error' ? asApiError(this.session.error()) : null));

  // UI gating only. The backend checks authority again on save.
  protected readonly restricted = computed(
    () => this.session.hasValue() && !hasPermission(this.session.value(), 'project.manage'),
  );

  protected readonly form = new FormGroup({
    name: new FormControl('', { nonNullable: true, validators: [nameRequired] }),
    description: new FormControl('', { nonNullable: true }),
  });

  protected readonly submitted = signal(false);
  protected readonly saving = signal(false);
  protected readonly actionError = signal<ApiError | null>(null);

  // `touched` is not a signal; listening to the control's events keeps the error in step.
  private readonly nameEvents = toSignal(this.form.controls.name.events);
  protected readonly nameInvalid = computed(() => {
    this.nameEvents();
    const name = this.form.controls.name;
    return name.invalid && (name.touched || this.submitted());
  });

  constructor() {
    effect(() => {
      const locked = this.restricted();
      untracked(() => (locked ? this.form.disable() : this.form.enable()));
    });
  }

  protected retry(): void {
    this.session.reload();
  }

  protected async save(): Promise<void> {
    this.submitted.set(true);
    if (this.form.invalid) {
      this.host.nativeElement.querySelector<HTMLElement>('#project-name')?.focus();
      return;
    }
    const value = this.form.getRawValue();
    this.saving.set(true);
    this.actionError.set(null);
    try {
      const created = await this.api.createProject({ name: value.name.trim(), description: value.description.trim() });
      if (this.simulated) this.announcer.announce(this.transloco.translate('projects.simulated.create'));
      await this.router.navigate(['/projects', created.id]);
    } catch (error) {
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.saving.set(false);
    }
  }
}
