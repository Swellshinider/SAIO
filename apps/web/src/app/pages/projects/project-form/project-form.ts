import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ElementRef, computed, effect, inject, input, resource, signal } from '@angular/core';
import { AbstractControl, FormControl, FormGroup, ReactiveFormsModule } from '@angular/forms';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, PROJECT_IMPORT_SECTIONS, ProjectImportSection, asApiError } from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';

const required = (control: AbstractControl) => (String(control.value).trim() ? null : { required: true });

@Component({
  selector: 'saio-project-form',
  imports: [ReactiveFormsModule, RouterLink, TranslocoPipe],
  templateUrl: './project-form.html',
  styleUrl: './project-form.scss',
})
export class ProjectForm {
  readonly from = input<string>();
  private readonly destroyRef = inject(DestroyRef);
  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);

  protected readonly sections = PROJECT_IMPORT_SECTIONS;
  protected readonly selected = signal<ProjectImportSection[]>([]);
  protected readonly source = resource({
    params: () => this.from() || undefined,
    loader: ({ params }) => this.api.getProject(params),
  });
  protected readonly form = new FormGroup({
    name: new FormControl('', { nonNullable: true, validators: [required] }),
    repository_path: new FormControl('', { nonNullable: true, validators: [required] }),
    description: new FormControl('', { nonNullable: true }),
  });
  protected readonly saving = signal(false);
  protected readonly actionError = signal<ApiError | null>(null);
  protected readonly canSubmit = computed(() => !this.saving() && (
    !this.from() || (this.source.hasValue() && this.selected().length > 0)
  ));

  constructor() {
    effect(() => {
      this.from();
      this.selected.set([]);
      this.actionError.set(null);
    });
  }

  protected choose(section: ProjectImportSection, checked: boolean): void {
    this.selected.update((current) => {
      const next = new Set(current);
      if (checked) next.add(section);
      else next.delete(section);
      if (next.has('flows')) next.add('agents');
      return [...next];
    });
  }

  protected async save(): Promise<void> {
    if (!this.canSubmit()) return;
    this.form.markAllAsTouched();
    if (this.form.invalid) {
      this.host.nativeElement.querySelector<HTMLElement>('input.ng-invalid')?.focus();
      return;
    }
    const from = this.from();
    const value = this.form.getRawValue();
    this.saving.set(true);
    this.actionError.set(null);
    try {
      const created = await this.api.createProject({
        ...value,
        import_from: from ? { project_id: from, sections: this.selected() } : undefined,
      });
      if (this.destroyRef.destroyed) return;
      this.announcer.announce(this.transloco.translate('projects.simulated.create'));
      await this.router.navigate(['/projects', created.id, 'tasks']);
    } catch (error) {
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.saving.set(false);
    }
  }
}
