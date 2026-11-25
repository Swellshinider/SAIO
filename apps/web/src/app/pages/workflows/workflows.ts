import { NgTemplateOutlet } from '@angular/common';
import { Component, computed, inject, input, resource } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { TERMINAL_STATES, WorkflowRun, asApiError } from '../../core/models';
import { SaioApi } from '../../core/saio-api';
import { stateTone } from './state-tone';

type ViewState = 'loading' | 'error' | 'empty' | 'ready';

@Component({
  selector: 'saio-workflows',
  imports: [NgTemplateOutlet, RouterLink, TranslocoPipe],
  templateUrl: './workflows.html',
  styleUrl: './workflows.scss',
})
export class Workflows {
  readonly projectId = input.required<string>();

  private readonly api = inject(SaioApi);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  private readonly runs = resource({
    params: () => this.projectId(),
    loader: ({ params }) => this.api.listWorkflowRuns(params),
  });

  protected readonly tone = stateTone;

  protected readonly state = computed<ViewState>(() => {
    if (this.runs.status() === 'error') return 'error';
    if (!this.runs.hasValue()) return 'loading';
    return this.runs.value().length > 0 ? 'ready' : 'empty';
  });

  protected readonly loadError = computed(() => asApiError(this.runs.error()));

  protected readonly active = computed(() => this.list(false));
  protected readonly finished = computed(() => this.list(true));

  protected retry(): void {
    this.runs.reload();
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
