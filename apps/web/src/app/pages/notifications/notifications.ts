import { LiveAnnouncer } from '@angular/cdk/a11y';
import {
  Component,
  DestroyRef,
  Injector,
  ResourceStatus,
  afterNextRender,
  computed,
  inject,
  input,
  linkedSignal,
  resource,
  signal,
} from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  ApiError,
  NOTIFICATION_CHANNELS,
  NOTIFICATION_KINDS,
  Notification,
  NotificationKind,
  NotificationPage,
  NotificationPreference,
  NotificationQuery,
  ORGANIZATION,
  Project,
  asApiError,
} from '../../core/models';
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { UnreadNotifications } from '../../core/unread-notifications';
import { formatDate, formatDateTime } from '../providers/provider-view';
import { ICONS, KIND_ICON, KIND_TONE, groupByDay, relativeTime, targetLink } from './notifications-view';

type ViewState = 'loading' | 'error' | 'ready';
type Tab = 'inbox' | 'preferences';
type FilterKey = 'kind' | 'project' | 'unread';

const TABS: readonly Tab[] = ['inbox', 'preferences'];

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

const INTERNAL_ERROR: ApiError = { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };

const PAGE_SIZE = 50;

interface Loaded {
  items: Notification[];
  /** Where the next older page starts; `null` on the last page. */
  cursor: string | null;
}

@Component({
  selector: 'saio-notifications',
  imports: [RouterLink, TranslocoPipe],
  templateUrl: './notifications.html',
  styleUrl: './notifications.scss',
})
export class Notifications {
  /** Bound from the query parameters, so a filtered inbox and the open tab can be linked. */
  readonly tab = input<string | undefined>();
  readonly kind = input<string | undefined>();
  readonly project = input<string | undefined>();
  readonly unread = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly injector = inject(Injector);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly unreadCount = inject(UnreadNotifications);
  private readonly lang = toSignal(this.transloco.langChanges$);
  private alive = true;

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly kindIcon = KIND_ICON;
  protected readonly kindTone = KIND_TONE;
  protected readonly kinds = NOTIFICATION_KINDS;
  protected readonly channels = NOTIFICATION_CHANNELS;
  protected readonly tabs = TABS;
  protected readonly organization = ORGANIZATION;
  protected readonly targetLink = targetLink;

  private readonly session = resource({ loader: () => this.api.getSession() });
  /** The filters, as the server takes them: it filters, orders and pages, the browser only shows. */
  private readonly query = computed<NotificationQuery>(() => ({
    kind: this.kindFilter() || undefined,
    project_id: this.project() || undefined,
    unread: this.unreadOnly() || undefined,
  }));
  private readonly notifications = resource({
    params: () => this.query(),
    loader: async ({ params }): Promise<NotificationPage> => {
      const page = await this.api.listNotifications({ ...params, limit: PAGE_SIZE });
      this.loadedAt = new Date().toISOString();
      return page;
    },
  });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  private readonly preferences = resource({ loader: () => this.api.getNotificationPreferences() });
  private readonly sources = [this.session, this.notifications, this.projects, this.preferences];

  /**
   * What is on screen: the newest page for the current filters, plus the older pages asked for. A filter change keeps
   * the old list until the new first page arrives, then starts over.
   */
  private readonly list = linkedSignal<NotificationPage | undefined, Loaded | undefined>({
    source: () => (this.notifications.hasValue() ? this.notifications.value() : undefined),
    computation: (page, previous) => (page ? { items: page.items, cursor: page.next_cursor } : previous?.value),
  });

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    const settled = this.sources.every((s) => s === this.notifications || LOADED.includes(s.status()));
    return settled && this.list() ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly me = computed(() => (this.session.hasValue() ? this.session.value().user : null));
  // UI gating only. The backend decides which notifications a person receives.
  protected readonly canSeeOrganization = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'organization.manage'),
  );
  protected readonly projectList = computed<Project[]>(() => (this.projects.hasValue() ? this.projects.value() : []));

  /** Who can be read: project names, plus organization-level alerts for Owners and Admins. */
  protected readonly readable = computed(() => {
    const names = this.projectList().map((p) => p.name);
    if (this.canSeeOrganization()) names.push(this.transloco.translate('notifications.roleNote.organizationAlerts'));
    return new Intl.ListFormat(this.lang(), { type: 'conjunction' }).format(names);
  });

  // Inbox
  protected readonly rows = computed<Notification[]>(() => this.list()?.items ?? []);
  protected readonly hasMore = computed(() => !!this.list()?.cursor);
  /** Every unread notification the actor can read, whatever the filters: the server counts it. */
  protected readonly unreadTotal = this.unreadCount.count;

  protected readonly selectedTab = computed<Tab>(() => TABS.find((t) => t === this.tab()) ?? 'inbox');
  protected readonly kindFilter = computed(() => NOTIFICATION_KINDS.find((k) => k === this.kind()) ?? '');
  protected readonly unreadOnly = computed(() => this.unread() === 'true');
  protected readonly filtered = computed(() => !!(this.kindFilter() || this.project() || this.unreadOnly()));

  protected readonly days = computed(() => groupByDay(this.rows()));

  // Feedback
  protected readonly busy = signal(false);
  protected readonly loadingMore = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);
  /** When the inbox was loaded: "mark all as read" covers what the person saw, not what arrived since. */
  private loadedAt = new Date().toISOString();

  // Preferences: only in-app has an adapter, so only it is editable. `overrides` holds the unsaved edits.
  private readonly overrides = signal<Partial<Record<NotificationKind, boolean>>>({});
  private readonly preferenceList = computed<NotificationPreference[]>(() =>
    this.preferences.hasValue() ? this.preferences.value() : [],
  );
  protected readonly dirty = computed(() => NOTIFICATION_KINDS.some((k) => this.checked(k) !== this.saved(k)));

  constructor() {
    inject(DestroyRef).onDestroy(() => (this.alive = false));
  }

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected projectName(id: string | null): string | null {
    return id === null ? null : (this.projectList().find((p) => p.id === id)?.name ?? id);
  }

  protected dateTime(iso: string): string {
    return formatDateTime(this.lang(), iso);
  }

  protected date(iso: string): string {
    return formatDate(this.lang(), iso);
  }

  protected ago(iso: string): string {
    return relativeTime(this.lang(), iso);
  }

  protected selectTab(tab: Tab): void {
    void this.router.navigate(['/notifications'], { queryParams: { tab: tab === 'inbox' ? null : tab }, queryParamsHandling: 'merge' });
  }

  /** Arrow keys, Home and End move between tabs, as the tabs pattern expects. */
  protected moveTab(event: KeyboardEvent): void {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const at = TABS.indexOf(this.selectedTab());
    const to =
      event.key === 'Home' ? 0 : event.key === 'End' ? TABS.length - 1 : (at + (event.key === 'ArrowRight' ? 1 : TABS.length - 1)) % TABS.length;
    this.selectTab(TABS[to]);
    queueMicrotask(() => this.focus(`notifications-tab-${TABS[to]}`));
  }

  protected setFilter(key: FilterKey, value: string): void {
    void this.router.navigate(['/notifications'], { queryParams: { [key]: value || null }, queryParamsHandling: 'merge' });
  }

  protected clearFilters(): void {
    void this.router.navigate(['/notifications'], { queryParams: { kind: null, project: null, unread: null }, queryParamsHandling: 'merge' });
    afterNextRender(() => this.focus('notifications-kind'), { injector: this.injector });
  }

  // Marking
  protected async toggle(n: Notification): Promise<void> {
    const read = !n.read_at;
    const updated = await this.commit(() => this.api.markNotifications({ ids: [n.id], read }));
    if (!updated) return;
    this.apply(updated);
    this.say(this.transloco.translate(read ? 'notifications.result.read' : 'notifications.result.unread', { title: n.title }));
    // Out of an "unread only" view the row is gone, so focus goes to the filters.
    afterNextRender(() => this.focus(`notifications-toggle-${n.id}`) ?? this.focus('notifications-kind'), { injector: this.injector });
  }

  protected async markAllRead(): Promise<void> {
    const updated = await this.commit(() => this.api.markNotifications({ all: true, up_to: this.loadedAt }));
    if (!updated) return;
    this.apply(updated);
    this.say(this.transloco.translate(`notifications.result.allRead.${updated.length === 1 ? 'one' : 'other'}`, { count: updated.length }));
    afterNextRender(() => this.focus('notifications-kind'), { injector: this.injector });
  }

  /** Opening a notification reads it. The link navigates regardless: a failed mark is not worth blocking on. */
  protected opened(n: Notification): void {
    if (n.read_at) return;
    this.api.markNotifications({ ids: [n.id], read: true }).then(
      (updated) => this.apply(updated),
      () => undefined,
    );
  }

  // Preferences
  protected saved(kind: NotificationKind): boolean {
    return this.preferenceList().find((p) => p.kind === kind)?.channels.in_app ?? true;
  }

  protected checked(kind: NotificationKind): boolean {
    return this.overrides()[kind] ?? this.saved(kind);
  }

  protected setPreference(kind: NotificationKind, value: boolean): void {
    this.overrides.update((o) => ({ ...o, [kind]: value }));
  }

  protected resetPreferences(): void {
    this.overrides.set({});
    this.say(this.transloco.translate('notifications.result.reset'));
  }

  protected async savePreferences(): Promise<void> {
    const next = this.preferenceList().map((p) => ({ kind: p.kind, channels: { ...p.channels, in_app: this.checked(p.kind) } }));
    const saved = await this.commit(() => this.api.updateNotificationPreferences(next));
    if (!saved) return;
    this.preferences.set(saved);
    this.overrides.set({});
    // Turning in-app off for a kind removes it from the inbox and from the unread count.
    this.notifications.reload();
    this.unreadCount.reload();
    this.say(this.transloco.translate('notifications.result.saved'));
    afterNextRender(() => this.focus('notifications-tab-preferences'), { injector: this.injector });
  }

  /** Shows the new read state without asking again, and refreshes the badge in the shell. */
  private apply(updated: Notification[]): void {
    this.unreadCount.reload();
    if (!this.alive) return;
    // In an "unread only" view a notification that was just read leaves the list.
    const keep = (n: Notification) => !this.unreadOnly() || !n.read_at;
    this.list.update(
      (l) => l && { ...l, items: l.items.map((n) => updated.find((u) => u.id === n.id) ?? n).filter(keep) },
    );
  }

  protected async loadMore(): Promise<void> {
    const cursor = this.list()?.cursor;
    const first = this.notifications.hasValue() ? this.notifications.value() : undefined;
    if (!cursor || this.loadingMore()) return;
    this.loadingMore.set(true);
    this.actionError.set(null);
    try {
      const next = await this.api.listNotifications({ ...this.query(), limit: PAGE_SIZE, cursor });
      // The filters changed while this was in flight: its page belongs to a list that is gone.
      if ((this.notifications.hasValue() ? this.notifications.value() : undefined) !== first) return;
      this.list.update((l) => l && { items: [...l.items, ...next.items], cursor: next.next_cursor });
    } catch (error) {
      this.actionError.set(asApiError(error) ?? INTERNAL_ERROR);
    } finally {
      this.loadingMore.set(false);
    }
  }

  /** Runs a change and returns its result, or `null` after recording why it failed. */
  private async commit<T>(call: () => Promise<T>): Promise<T | null> {
    if (this.busy()) return null;
    this.busy.set(true);
    this.actionError.set(null);
    this.result.set(null);
    try {
      return await call();
    } catch (error) {
      const failure = asApiError(error) ?? INTERNAL_ERROR;
      this.actionError.set(failure);
      // The inbox is stale when the notification is gone or someone changed it.
      if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') this.sources.forEach((s) => s.reload());
      return null;
    } finally {
      this.busy.set(false);
    }
  }

  private say(text: string): void {
    this.result.set(text);
    this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('notifications.simulated')}` : text);
  }

  private focus(id: string): true | undefined {
    const element = document.getElementById(id);
    element?.focus();
    return element ? true : undefined;
  }
}
