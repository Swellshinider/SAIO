import { Component } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';

/** What the shapes of the flow diagram mean. */
@Component({
  selector: 'saio-flow-legend',
  imports: [TranslocoPipe],
  templateUrl: './flow-legend.html',
  styleUrl: './flow-legend.scss',
})
export class FlowLegend {}
