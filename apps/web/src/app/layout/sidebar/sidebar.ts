import { Component, ElementRef, computed, inject, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { RouterLink, RouterLinkActive } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { AREAS } from '../../core/areas';
import { LANGUAGES, LanguageCode, LanguageService } from '../../core/language';
import { UnreadNotifications } from '../../core/unread-notifications';

export const SIDEBAR_MIN = 200;
export const SIDEBAR_MAX = 420;
export const SIDEBAR_DEFAULT = 256;
export const SIDEBAR_RAIL = 56;
const KEY_STEP = 16;
const STORAGE_KEY = 'saio.sidebar';

interface SidebarState {
  width: number;
  collapsed: boolean;
}

export function clampWidth(width: number): number {
  return Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, Math.round(width)));
}

/** Reads the saved state; anything missing or malformed falls back to the defaults. */
export function parseSidebarState(raw: string | null): SidebarState {
  const fallback = { width: SIDEBAR_DEFAULT, collapsed: false };
  if (!raw) return fallback;
  try {
    const value = JSON.parse(raw) as Partial<SidebarState> | null;
    return {
      width: typeof value?.width === 'number' ? clampWidth(value.width) : fallback.width,
      collapsed: value?.collapsed === true,
    };
  } catch {
    return fallback;
  }
}

function load(): SidebarState {
  try {
    return parseSidebarState(localStorage.getItem(STORAGE_KEY));
  } catch {
    return parseSidebarState(null);
  }
}

/** Main navigation: collapsible to an icon rail and resizable by dragging its right border. */
@Component({
  selector: 'saio-sidebar',
  imports: [RouterLink, RouterLinkActive, TranslocoPipe],
  templateUrl: './sidebar.html',
  styleUrl: './sidebar.scss',
  host: {
    '[style.width.px]': 'currentWidth()',
    '[class.sidebar--collapsed]': 'collapsed()',
    '[class.sidebar--dragging]': 'dragging()',
  },
})
export class Sidebar {
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);
  private readonly language = inject(LanguageService);
  private readonly notifications = inject(UnreadNotifications);

  protected readonly areas = AREAS;
  protected readonly languages = LANGUAGES;
  protected readonly activeLang = toSignal(inject(TranslocoService).langChanges$);
  protected readonly min = SIDEBAR_MIN;
  protected readonly max = SIDEBAR_MAX;

  private readonly saved = load();
  protected readonly width = signal(this.saved.width);
  protected readonly collapsed = signal(this.saved.collapsed);
  protected readonly dragging = signal(false);
  protected readonly unread = this.notifications.count;
  protected readonly unreadLabel = computed(() => (this.unread() > 99 ? '99+' : String(this.unread())));
  protected readonly currentWidth = computed(() => (this.collapsed() ? SIDEBAR_RAIL : this.width()));

  protected toggle(): void {
    this.collapsed.update((value) => !value);
    this.save();
  }

  protected startDrag(event: PointerEvent): void {
    this.dragging.set(true);
    (event.target as HTMLElement).setPointerCapture?.(event.pointerId);
    event.preventDefault();
  }

  protected drag(event: PointerEvent): void {
    if (!this.dragging()) return;
    this.width.set(clampWidth(event.clientX - this.host.nativeElement.getBoundingClientRect().left));
  }

  protected endDrag(): void {
    if (!this.dragging()) return;
    this.dragging.set(false);
    this.save();
  }

  protected resizeWithKeyboard(event: KeyboardEvent): void {
    const next = {
      ArrowLeft: this.width() - KEY_STEP,
      ArrowRight: this.width() + KEY_STEP,
      Home: SIDEBAR_MIN,
      End: SIDEBAR_MAX,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    this.width.set(clampWidth(next));
    this.save();
  }

  protected selectLanguage(event: Event): void {
    this.language.use((event.target as HTMLSelectElement).value as LanguageCode);
  }

  private save(): void {
    try {
      localStorage.setItem(
        STORAGE_KEY,
        JSON.stringify({ width: this.width(), collapsed: this.collapsed() }),
      );
    } catch {
      // The layout still applies for this session when storage is blocked.
    }
  }
}
