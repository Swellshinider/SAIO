import { Component, computed, input, output, signal } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { FlowIssue } from '../../../core/flow/flow-validation';

/** The live validation of the flow being edited: what blocks saving and what only deserves a look. */
@Component({
  selector: 'saio-flow-issues',
  imports: [TranslocoPipe],
  templateUrl: './flow-issues.html',
  styleUrl: './flow-issues.scss',
})
export class FlowIssues {
  readonly issues = input.required<FlowIssue[]>();
  /** Asks the page to select and show the node an issue is about. */
  readonly goToNode = output<string>();

  protected readonly open = signal(true);
  protected readonly errors = computed(() => this.issues().filter((i) => i.severity === 'error').length);
  protected readonly warnings = computed(() => this.issues().length - this.errors());
}
