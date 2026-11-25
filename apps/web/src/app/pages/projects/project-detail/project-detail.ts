import { Component, inject, input, resource } from '@angular/core';
import { RouterLink, RouterOutlet } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { SaioApi } from '../../../core/saio-api';

@Component({
  selector: 'saio-project-detail',
  imports: [RouterLink, RouterOutlet, TranslocoPipe],
  templateUrl: './project-detail.html',
  styleUrl: './project-detail.scss',
})
export class ProjectDetail {
  readonly projectId = input.required<string>();
  private readonly api = inject(SaioApi);
  protected readonly project = resource({
    params: () => this.projectId(),
    loader: ({ params }) => this.api.getProject(params),
  });
}
