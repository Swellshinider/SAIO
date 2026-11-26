import { Component, ElementRef, viewChild } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';

/** What the shapes of the flow diagram mean. */
@Component({
  selector: 'saio-flow-legend',
  imports: [TranslocoPipe],
  templateUrl: './flow-legend.html',
  styleUrl: './flow-legend.scss',
  host: { '(keydown.escape)': 'close()' },
})
export class FlowLegend {
  private readonly legend = viewChild.required<ElementRef<HTMLDetailsElement>>('legend');

  protected close(): void {
    this.legend().nativeElement.open = false;
  }
}
