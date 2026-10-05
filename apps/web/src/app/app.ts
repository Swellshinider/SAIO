import { Component, inject, resource } from '@angular/core';
import { RouterOutlet } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { Sidebar } from './layout/sidebar/sidebar';
import { SaioApi, ScenarioId } from './core/saio-api';

@Component({
  selector: 'saio-root',
  imports: [RouterOutlet, TranslocoPipe, Sidebar],
  templateUrl: './app.html',
  styleUrl: './app.scss',
})
export class App {
  private readonly api = inject(SaioApi);

  protected readonly simulation = this.api.simulation;
  protected readonly session = resource({ loader: () => this.api.getSession() });

  protected selectScenario(event: Event): void {
    this.simulation?.selectScenario((event.target as HTMLSelectElement).value as ScenarioId);
  }
}
