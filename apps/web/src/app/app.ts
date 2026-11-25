import { Component, inject } from '@angular/core';
import { NavigationEnd, Router, RouterOutlet } from '@angular/router';
import { toSignal } from '@angular/core/rxjs-interop';
import { filter, map } from 'rxjs';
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
  private readonly router = inject(Router);
  protected readonly projectId = toSignal(this.router.events.pipe(
    filter((event) => event instanceof NavigationEnd),
    map(() => this.router.routerState.snapshot.root.firstChild?.paramMap.get('projectId') ?? null),
  ), { initialValue: null });

  protected selectScenario(event: Event): void {
    this.simulation?.selectScenario((event.target as HTMLSelectElement).value as ScenarioId);
  }
}
