import { NgTemplateOutlet } from '@angular/common';
import { Component, ResourceStatus, computed, inject, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { TERMINAL_STATES, WorkflowRun, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { stateTone } from './state-tone';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

@Component({
  selector: 'saio-workflows',
  imports: [NgTemplateOutlet, RouterLink, TranslocoPipe],
  templateUrl: './workflows.html',
  styleUrl: './workflows.scss',
})
export class Workflows {
  private readonly api = inject(SaioApi);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly runs = resource({ loader: () => this.api.listWorkflowRuns() });
  private readonly sources = [this.projects, this.runs];

  protected readonly tone = stateTone;

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    if (!this.sources.every((s) => LOADED.includes(s.status()))) return 'loading';
    return (this.runs.value()?.length ?? 0) > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly active = computed(() => this.list(false));
  protected readonly finished = computed(() => this.list(true));

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected projectName(id: string): string {
    return this.projects.value()?.find((p) => p.id === id)?.name ?? id;
  }

  protected formatDate(iso: string): string {
    return new Intl.DateTimeFormat(this.lang(), { dateStyle: 'medium', timeStyle: 'short' }).format(
      new Date(iso),
    );
  }

  /** Most recently updated first. */
  private list(finished: boolean): WorkflowRun[] {
    if (!this.runs.hasValue()) return [];
    return this.runs
      .value()
      .filter((r) => TERMINAL_STATES.includes(r.state) === finished)
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  }
}
