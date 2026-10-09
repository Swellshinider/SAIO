import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { provideMockApi, until } from '../../../testing/page';
import { provideTestTransloco } from '../../../testing/transloco';
import { routes } from '../../app.routes';
import { ScenarioId } from '../../core/saio-api';
import {
  SIDEBAR_DEFAULT,
  SIDEBAR_MAX,
  SIDEBAR_MIN,
  SIDEBAR_RAIL,
  Sidebar,
  clampWidth,
  parseSidebarState,
} from './sidebar';

const STORAGE_KEY = 'saio.sidebar';

async function setup(scenario: ScenarioId = 'team-admin'): Promise<ComponentFixture<Sidebar>> {
  TestBed.configureTestingModule({
    imports: [Sidebar],
    providers: [provideRouter(routes), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Sidebar);
  fixture.detectChanges();
  await vi.waitFor(() => {
    fixture.detectChanges();
    expect(root(fixture).querySelector('.sidebar__toggle')?.getAttribute('aria-label')).toBeTruthy();
  });
  return fixture;
}

const root = (f: ComponentFixture<unknown>) => f.nativeElement as HTMLElement;
const toggle = (f: ComponentFixture<unknown>) => root(f).querySelector('.sidebar__toggle') as HTMLButtonElement;
const handle = (f: ComponentFixture<unknown>) => root(f).querySelector('[role="separator"]') as HTMLElement;
const saved = () => JSON.parse(localStorage.getItem(STORAGE_KEY) ?? 'null');

const badge = (f: ComponentFixture<unknown>) => root(f).querySelector('.sidebar__badge');

afterEach(() => {
  localStorage.clear();
  sessionStorage.clear();
});

describe('sidebar state helpers', () => {
  it('clamps widths to the allowed range', () => {
    expect(clampWidth(50)).toBe(SIDEBAR_MIN);
    expect(clampWidth(999)).toBe(SIDEBAR_MAX);
    expect(clampWidth(300.4)).toBe(300);
  });

  it('falls back to defaults for missing or malformed saved state', () => {
    const defaults = { width: SIDEBAR_DEFAULT, collapsed: false };
    expect(parseSidebarState(null)).toEqual(defaults);
    expect(parseSidebarState('not json')).toEqual(defaults);
    expect(parseSidebarState('{"width":"wide","collapsed":"yes"}')).toEqual(defaults);
  });

  it('restores saved state and clamps an out-of-range width', () => {
    expect(parseSidebarState('{"width":9999,"collapsed":true}')).toEqual({
      width: SIDEBAR_MAX,
      collapsed: true,
    });
  });
});

describe('Sidebar', () => {
  it('links every area, marks the active one and starts expanded at the default width', async () => {
    const fixture = await setup();
    expect(root(fixture).querySelectorAll('nav a').length).toBe(12);
    expect(root(fixture).style.width).toBe(`${SIDEBAR_DEFAULT}px`);
    expect(toggle(fixture).getAttribute('aria-label')).toBe('Collapse sidebar');
    expect(toggle(fixture).getAttribute('aria-expanded')).toBe('true');
  });

  it('collapses to an icon rail, keeps link names, and remembers it', async () => {
    const fixture = await setup();
    toggle(fixture).click();
    fixture.detectChanges();
    expect(root(fixture).style.width).toBe(`${SIDEBAR_RAIL}px`);
    expect(toggle(fixture).getAttribute('aria-label')).toBe('Expand sidebar');
    expect(handle(fixture)).toBeNull();
    const first = root(fixture).querySelector('nav a') as HTMLElement;
    expect(first.getAttribute('title')).toBe('Dashboard');
    expect(first.textContent).toContain('Dashboard');
    expect(saved()).toEqual({ width: SIDEBAR_DEFAULT, collapsed: true });

    toggle(fixture).click();
    fixture.detectChanges();
    expect(root(fixture).style.width).toBe(`${SIDEBAR_DEFAULT}px`);
  });

  it('restores the saved width and collapsed state on startup', async () => {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ width: 320, collapsed: false }));
    const fixture = await setup();
    expect(root(fixture).style.width).toBe('320px');
    expect(handle(fixture).getAttribute('aria-valuenow')).toBe('320');
  });

  it('resizes by dragging the border within limits and saves the result', async () => {
    const fixture = await setup();
    const separator = handle(fixture);
    separator.dispatchEvent(new MouseEvent('pointerdown', { clientX: SIDEBAR_DEFAULT, bubbles: true }));
    separator.dispatchEvent(new MouseEvent('pointermove', { clientX: 330, bubbles: true }));
    fixture.detectChanges();
    expect(root(fixture).style.width).toBe('330px');
    separator.dispatchEvent(new MouseEvent('pointermove', { clientX: 900, bubbles: true }));
    fixture.detectChanges();
    expect(root(fixture).style.width).toBe(`${SIDEBAR_MAX}px`);
    separator.dispatchEvent(new MouseEvent('pointerup', { bubbles: true }));
    expect(saved()).toEqual({ width: SIDEBAR_MAX, collapsed: false });

    // Moving after release changes nothing.
    separator.dispatchEvent(new MouseEvent('pointermove', { clientX: 250, bubbles: true }));
    fixture.detectChanges();
    expect(root(fixture).style.width).toBe(`${SIDEBAR_MAX}px`);
  });

  it('resizes with the keyboard', async () => {
    const fixture = await setup();
    const press = (key: string) => {
      handle(fixture).dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      fixture.detectChanges();
    };
    press('ArrowRight');
    expect(root(fixture).style.width).toBe(`${SIDEBAR_DEFAULT + 16}px`);
    press('Home');
    expect(root(fixture).style.width).toBe(`${SIDEBAR_MIN}px`);
    press('ArrowLeft');
    expect(root(fixture).style.width).toBe(`${SIDEBAR_MIN}px`);
    press('End');
    expect(root(fixture).style.width).toBe(`${SIDEBAR_MAX}px`);
    expect(saved().width).toBe(SIDEBAR_MAX);
  });

  it('shows the unread count on the notifications link, also on the collapsed rail', async () => {
    const fixture = await setup();
    await until(fixture, () => expect(badge(fixture)).not.toBeNull());
    const link = root(fixture).querySelector('a[href="/notifications"]') as HTMLElement;
    expect(link.contains(badge(fixture))).toBe(true);
    expect(badge(fixture)?.textContent?.trim()).toMatch(/^\d+$/);
    expect(link.textContent).toContain(`Unread: ${badge(fixture)?.textContent?.trim()}`);

    toggle(fixture).click();
    fixture.detectChanges();
    expect(badge(fixture)).not.toBeNull();
  });

  it('shows no badge when nothing is unread', async () => {
    const fixture = await setup('empty');
    await new Promise((resolve) => setTimeout(resolve, 20));
    fixture.detectChanges();
    expect(badge(fixture)).toBeNull();
  });

  it('exposes the handle as a named separator with its range', async () => {
    const fixture = await setup();
    const separator = handle(fixture);
    expect(separator.getAttribute('aria-label')).toBe('Resize sidebar');
    expect(separator.getAttribute('aria-valuemin')).toBe(String(SIDEBAR_MIN));
    expect(separator.getAttribute('aria-valuemax')).toBe(String(SIDEBAR_MAX));
  });
});
