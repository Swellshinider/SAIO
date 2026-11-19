import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Providers } from './providers';

function setup(scenario: ScenarioId, inputs: { tab?: string; provider?: string } = {}): ComponentFixture<Providers> {
  TestBed.configureTestingModule({
    imports: [Providers],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Providers);
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  fixture.detectChanges();
  return fixture;
}

const cards = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('article.card')];
const names = (f: ComponentFixture<unknown>) => cards(f).map((c) => c.querySelector('h2')?.textContent?.trim());
const card = (f: ComponentFixture<unknown>, name: string) =>
  cards(f).find((c) => c.querySelector('h2')?.textContent?.trim() === name) as HTMLElement;
const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];
const tab = (f: ComponentFixture<unknown>, name: string) =>
  [...root(f).querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent?.includes(name)) as HTMLElement;

afterEach(() => sessionStorage.clear());

describe('Providers page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(cards(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Providers could not be loaded');
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows the empty state when there are no connections', async () => {
    const fixture = setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain('No provider connections yet'));
    expect(root(fixture).querySelector('[role="tablist"]')).toBeNull();
  });

  it('lists the four connections to an Admin, each with status, billing, boundary and secret reference', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    expect(names(fixture)).toEqual(['OpenAI API', 'Anthropic API', 'Codex (subscription)', 'Claude Code (subscription)']);
    expect(text(fixture)).toContain('Everything on this page is local mock data');
    expect(text(fixture)).not.toContain('Restricted');

    const openai = card(fixture, 'OpenAI API');
    expect(openai.textContent).toContain('Authenticated');
    expect(openai.textContent).toContain('Adapter: API');
    expect(openai.textContent).toContain('API-billed');
    expect(openai.textContent).toContain('secret://providers/openai/default');
    expect(openai.textContent).toContain('provider API transmission');
    expect(openai.textContent).toContain('Used by 3 agent profiles');

    const claude = card(fixture, 'Claude Code (subscription)');
    expect(claude.textContent).toContain('Adapter: native client');
    expect(claude.textContent).toContain('Subscription');
    expect(claude.textContent).not.toContain('secret://');
    expect(claude.textContent).toContain('native client transmission');

    // Failing connections are never shown as healthy.
    expect(card(fixture, 'Anthropic API').textContent).toContain('Rate limited');
    expect(card(fixture, 'Codex (subscription)').textContent).toContain('Misconfigured');
    expect(card(fixture, 'Codex (subscription)').textContent).toContain('Used by 0 agent profiles');
  });

  it('links a connection to the agent profiles that use it and collapses the rest', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    const openai = card(fixture, 'OpenAI API');
    const hrefs = [...openai.querySelectorAll('a.chip')].map((a) => a.getAttribute('href'));
    expect(hrefs).toEqual(['/agents/orchestrator-core', '/agents/worker-impl-gpt', '/agents/worker-legacy']);

    const anthropic = card(fixture, 'Anthropic API');
    expect(anthropic.querySelectorAll('a.chip').length).toBe(3);
    expect(anthropic.textContent).toContain('+3 more');
  });

  it('tells a Viewer that managing providers is restricted', async () => {
    const fixture = setup('team-viewer');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    expect(text(fixture)).toContain('Restricted: Only Owners and Admins can manage providers.');
  });

  it('switches to the models tab from the keyboard and the mouse', async () => {
    const fixture = setup('team-admin');
    await until(fixture, () => expect(cards(fixture).length).toBe(4));
    expect(tab(fixture, 'Connections').getAttribute('aria-selected')).toBe('true');
    expect(tab(fixture, 'Models').getAttribute('tabindex')).toBe('-1');

    tab(fixture, 'Models').click();
    await fixture.whenStable();
    expect(TestBed.inject(Router).url).toContain('tab=models');
  });

  describe('models tab', () => {
    it('lists every model with its capabilities, pricing and lifecycle', async () => {
      const fixture = setup('team-admin', { tab: 'models' });
      await until(fixture, () => expect(rows(fixture).length).toBe(8));
      expect(text(fixture)).toContain('8 models');

      const mini = rows(fixture)[0];
      expect(mini.textContent).toContain('gpt-mini');
      expect(mini.textContent).toContain('gpt-mini-2026-08');
      expect(mini.textContent).toContain('1,000,000 tokens');
      expect(mini.textContent).toContain('$0.4 in / $1.6 out per 1M tokens');
      expect(mini.textContent).toContain('Tools: supported');
      expect(mini.textContent).toContain('Reasoning: not supported');
      expect(mini.textContent).toContain('Current');

      const legacy = rows(fixture)[2];
      expect(legacy.textContent).toContain('Structured output: not supported');
      expect(legacy.textContent).toContain('Deprecated, retires');
    });

    it('shows no price for a native client and the availability the backend reports', async () => {
      const fixture = setup('team-admin', { tab: 'models' });
      await until(fixture, () => expect(rows(fixture).length).toBe(8));
      const cells = (r: HTMLElement) => r.textContent ?? '';
      const claude = rows(fixture).find((r) => cells(r).includes('opus (client alias)')) as HTMLElement;
      expect(claude.textContent).toContain('Provider-native or unknown');
      expect(claude.textContent).toContain('Available');

      const sonnet = rows(fixture).find((r) => cells(r).includes('claude-sonnet-2026-07')) as HTMLElement;
      // The model listing decides, not the connection's rate limit.
      expect(sonnet.textContent).toContain('Available');
      const alias = rows(fixture).find((r) => cells(r).includes('sonnet (client alias)')) as HTMLElement;
      expect(alias.textContent).toContain('Unknown');
      const codex = rows(fixture).find((r) => cells(r).includes('client default')) as HTMLElement;
      expect(codex.textContent).toContain('Unavailable');
    });

    it('filters by provider', async () => {
      const fixture = setup('team-admin', { tab: 'models' });
      await until(fixture, () => expect(rows(fixture).length).toBe(8));
      const select = root(fixture).querySelector('select') as HTMLSelectElement;
      select.value = 'anthropic';
      select.dispatchEvent(new Event('change'));
      await until(fixture, () => expect(rows(fixture).length).toBe(2));
      expect(text(fixture)).toContain('2 models');
    });
  });

  describe('detail drawer', () => {
    it('opens a dialog for the connection in the query parameter and closes from the button', async () => {
      const fixture = setup('team-admin', { provider: 'codex' });
      await until(fixture, () => expect(root(fixture).querySelector('[role="dialog"]')).not.toBeNull());
      await until(fixture, () => expect(root(fixture).querySelector('saio-provider-detail h2')?.textContent).toContain('Codex'));

      const router = TestBed.inject(Router);
      const navigate = vi.spyOn(router, 'navigate');
      (root(fixture).querySelector('.drawer__bar button') as HTMLButtonElement).click();
      expect(navigate).toHaveBeenCalledWith(['/providers'], { queryParams: { provider: null }, queryParamsHandling: 'merge' });
    });

    it('reloads the list when a connection changes in the drawer', async () => {
      const fixture = setup('team-admin', { provider: 'openai' });
      const api = TestBed.inject(SaioApi);
      const list = vi.spyOn(api, 'listProviders');
      await until(fixture, () => expect(root(fixture).querySelector('saio-provider-detail h2')).not.toBeNull());
      const before = list.mock.calls.length;

      button(fixture, 'Test connection').click();
      await until(fixture, () => expect(list.mock.calls.length).toBeGreaterThan(before));
    });
  });
});
