import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, resource, signal } from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { Project, asApiError } from '../../core/models';
import { effectiveRole, hasPermission } from '../../core/permissions';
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

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly sources = [this.session, this.projects];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return this.all().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly all = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));

  protected readonly search = signal('');
  protected readonly query = computed(() => this.search().trim());
  protected readonly visible = computed(() => {
    const query = this.query().toLowerCase();
    return this.all().filter((p) => !query || `${p.name} ${p.description}`.toLowerCase().includes(query));
  });

  // UI gating only. The backend decides who may create a project.
  protected readonly canCreate = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'project.manage'),
  );

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected role(project: Project) {
    return this.session.hasValue() ? effectiveRole(this.session.value(), project.id) : null;
  }

  /** The key of the singular or plural form of a counted noun. */
  protected countKey(noun: 'projects' | 'repositories', count: number): string {
    return `projects.counts.${noun}.${count === 1 ? 'one' : 'other'}`;
  }

  protected clearSearch(input: HTMLInputElement): void {
    this.search.set('');
    input.focus();
  }
}
