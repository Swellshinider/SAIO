import { Component, inject } from '@angular/core';
import { ActivatedRoute } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';

/** Stands in for every area that has no real page yet. */
@Component({
  selector: 'saio-placeholder',
  imports: [TranslocoPipe],
  templateUrl: './placeholder.html',
  styleUrl: './placeholder.scss',
})
export class Placeholder {
  protected readonly area = inject(ActivatedRoute).snapshot.data['area'] as string;
}
