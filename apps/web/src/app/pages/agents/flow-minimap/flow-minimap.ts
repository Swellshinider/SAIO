import { Component, input, output } from '@angular/core';
import { FlowBox } from '../../../core/flow/flow-layout';

/** A small overview of the whole diagram. Press or drag on it to move the view; it reports world coordinates. */
@Component({
  selector: 'saio-flow-minimap',
  templateUrl: './flow-minimap.html',
  styleUrl: './flow-minimap.scss',
  host: { 'aria-hidden': 'true', '(pointerdown)': 'down($event)', '(pointermove)': 'move($event)' },
})
export class FlowMinimap {
  readonly width = input.required<number>();
  readonly height = input.required<number>();
  readonly boxes = input.required<FlowBox[]>();
  /** The part of the world the viewport shows. */
  readonly view = input.required<FlowBox>();
  readonly pan = output<{ x: number; y: number }>();

  protected down(event: PointerEvent): void {
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
    this.report(event);
  }

  protected move(event: PointerEvent): void {
    if ((event.currentTarget as Element).hasPointerCapture(event.pointerId)) this.report(event);
  }

  private report(event: PointerEvent): void {
    const box = (event.currentTarget as Element).getBoundingClientRect();
    this.pan.emit({
      x: ((event.clientX - box.left) / box.width) * this.width(),
      y: ((event.clientY - box.top) / box.height) * this.height(),
    });
  }
}
