import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, resource, signal } from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { Project, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-projects',
  imports: [NgTemplateOutlet, RouterLink, TranslocoPipe],
  templateUrl: './projects.html',
  styleUrl: './projects.scss',
})
export class Projects {
  private readonly api = inject(SaioApi);

  protected readonly simulated = this.api.simulation !== null;

  private readonly projects = resource({ loader: () => this.api.listProjects() });

  protected readonly state = computed<ViewState>(() => {
    if (this.projects.status() === 'error') return 'error';
    if (!LOADED.includes(this.projects.status())) return 'loading';
    return this.all().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    return asApiError(this.projects.error());
  });

  protected readonly all = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));

  protected readonly search = signal('');
  protected readonly query = computed(() => this.search().trim());
  protected readonly visible = computed(() => {
    const query = this.query().toLowerCase();
    return this.all().filter((p) => !query || `${p.name} ${p.description} ${p.repository_path}`.toLowerCase().includes(query));
  });

  protected retry(): void {
    this.projects.reload();
  }

  /** The key of the singular or plural form of a counted noun. */
  protected countKey(count: number): string {
    return `projects.counts.projects.${count === 1 ? 'one' : 'other'}`;
  }

  protected clearSearch(input: HTMLInputElement): void {
    this.search.set('');
    input.focus();
  }
}
