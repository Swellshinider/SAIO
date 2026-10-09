import { Injectable, computed, inject, resource } from '@angular/core';
import { SaioApi } from './saio-api';

/** The actor's unread notification count, for the badge in the shell. The Notifications page reloads it after a change. */
@Injectable({ providedIn: 'root' })
export class UnreadNotifications {
  private readonly api = inject(SaioApi);
  private readonly notifications = resource({ loader: () => this.api.listNotifications() });

  /** `0` while loading or after a failure: the badge only shows what is known. */
  readonly count = computed(() =>
    this.notifications.hasValue() ? this.notifications.value().filter((n) => !n.read_at).length : 0,
  );

  reload(): void {
    this.notifications.reload();
  }
}
