import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { ApiError, ToolPolicy } from '../../core/models';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Platform } from './platform';
import {
  BudgetDraft,
  checkEntry,
  checkReference,
  describedBy,
  errorKey,
  isIssue,
  samePolicy,
  validateBudget,
} from './platform-view';

function setup(scenario: ScenarioId, tab?: string): ComponentFixture<Platform> {
  TestBed.configureTestingModule({
    imports: [Platform],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Platform);
  if (tab) fixture.componentRef.setInput('tab', tab);
  fixture.detectChanges();
  return fixture;
}

const panel = (f: ComponentFixture<unknown>) => root(f).querySelector<HTMLElement>('[role="tabpanel"]')!;
const ready = (f: ComponentFixture<unknown>) => until(f, () => expect(panel(f)).not.toBeNull());
const $ = <T extends HTMLElement>(f: ComponentFixture<unknown>, selector: string) => root(f).querySelector<T>(selector)!;
const live = (f: ComponentFixture<unknown>) => $(f, '.result').textContent ?? '';

function type(f: ComponentFixture<unknown>, selector: string, value: string): void {
  const el = $<HTMLInputElement>(f, selector);
  el.value = value;
  el.dispatchEvent(new Event('input', { bubbles: true }));
  f.detectChanges();
}

function choose(f: ComponentFixture<unknown>, selector: string, value: string): void {
  const el = $<HTMLSelectElement>(f, selector);
  el.value = value;
  el.dispatchEvent(new Event('change', { bubbles: true }));
  f.detectChanges();
}

const failure = (code: ApiError['code']): ApiError => ({ code, retryable: false, correlation_id: 'sim-test0001' });

afterEach(() => sessionStorage.clear());

describe('Platform page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading platform settings…'));
    expect(root(fixture).querySelector('[role="tablist"]')).toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Platform settings could not be loaded');
    expect(text(fixture)).toContain('Reference: sim-');

    button(fixture, 'Try again').click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Platform settings could not be loaded');
  });

  it('says it is a simulation', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    expect(text(fixture)).toContain('Everything on this page is simulated local mock data');
  });

  describe('tabs', () => {
    it('shows the five sections with the first selected and counts what needs attention', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      const tabs = [...root(fixture).querySelectorAll<HTMLElement>('[role="tab"]')];
      expect(tabs.map((t) => t.id)).toEqual([
        'platform-tab-budgets',
        'platform-tab-policy',
        'platform-tab-secrets',
        'platform-tab-plugins',
        'platform-tab-diagnostics',
      ]);
      expect(tabs.map((t) => t.getAttribute('aria-selected'))).toEqual(['true', 'false', 'false', 'false', 'false']);
      expect(tabs.map((t) => t.getAttribute('tabindex'))).toEqual(['0', '-1', '-1', '-1', '-1']);
      expect(panel(fixture).getAttribute('aria-labelledby')).toBe('platform-tab-budgets');
      // Redis and provider connections are degraded and source control is unavailable. Unknown is not an issue.
      expect(tabs[4].textContent).toContain('3 issues');
    });

    it('renders every section with translated text and no catalog keys', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      for (const tab of ['budgets', 'policy', 'secrets', 'plugins', 'diagnostics']) {
        fixture.componentRef.setInput('tab', tab);
        await until(fixture, () => expect(panel(fixture).id).toBe(`platform-panel-${tab}`));
        expect(text(fixture)).not.toMatch(/\b(platform|errors|roles|nav|common)\.[A-Za-z_]+\.[A-Za-z_.]*/);
        expect(root(fixture).innerHTML).not.toMatch(/(aria-label|placeholder|title)="(platform|errors)\./);
      }
    });

    it('selects the tab named in the query parameter', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      expect(panel(fixture).id).toBe('platform-panel-secrets');
      expect($(fixture, '#platform-tab-secrets').getAttribute('aria-selected')).toBe('true');
      expect($(fixture, '#platform-tab-secrets').getAttribute('tabindex')).toBe('0');
    });

    it('falls back to budgets for an unknown tab', async () => {
      const fixture = setup('team-admin', 'nope');
      await ready(fixture);
      expect(panel(fixture).id).toBe('platform-panel-budgets');
    });

    it('writes a clicked tab into the query parameters', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
      $(fixture, '#platform-tab-plugins').click();
      expect(navigate).toHaveBeenCalledWith(['/platform'], { queryParams: { tab: 'plugins' }, queryParamsHandling: 'merge' });
      $(fixture, '#platform-tab-budgets').click();
      expect(navigate).toHaveBeenCalledWith(['/platform'], { queryParams: { tab: null }, queryParamsHandling: 'merge' });
    });

    it('moves between tabs with the arrow keys, Home and End, wrapping around', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
      const press = (key: string, id = 'platform-tab-budgets') =>
        $(fixture, `#${id}`).dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));

      press('ArrowRight');
      expect(navigate).toHaveBeenLastCalledWith(['/platform'], { queryParams: { tab: 'policy' }, queryParamsHandling: 'merge' });
      press('End');
      expect(navigate).toHaveBeenLastCalledWith(['/platform'], { queryParams: { tab: 'diagnostics' }, queryParamsHandling: 'merge' });
      press('ArrowLeft');
      expect(navigate).toHaveBeenLastCalledWith(['/platform'], { queryParams: { tab: 'diagnostics' }, queryParamsHandling: 'merge' });
      press('Home');
      expect(navigate).toHaveBeenLastCalledWith(['/platform'], { queryParams: { tab: null }, queryParamsHandling: 'merge' });
      const calls = navigate.mock.calls.length;
      press('a');
      expect(navigate.mock.calls.length).toBe(calls);
    });

    it('moves focus to the activated tab', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      $(fixture, '#platform-tab-budgets').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      await Promise.resolve();
      expect(document.activeElement?.id).toBe('platform-tab-policy');
    });

    it('drops a message when the tab changes', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      button(fixture, 'Reset').click();
      await until(fixture, () => expect(live(fixture)).toContain('Budget edits discarded'));
      fixture.componentRef.setInput('tab', 'plugins');
      await until(fixture, () => expect(live(fixture)).toBe(''));
    });
  });

  describe('budgets', () => {
    const field = (name: string) => `#platform-budget-${name}`;

    it('shows the saved values and explains subscription cost', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      expect($<HTMLInputElement>(fixture, field('max_cost_per_task')).value).toBe('20');
      expect($<HTMLInputElement>(fixture, field('max_agent_runs')).value).toBe('20');
      expect($<HTMLInputElement>(fixture, field('max_total_tokens')).value).toBe('2000000');
      expect($<HTMLInputElement>(fixture, field('max_runtime_minutes')).value).toBe('90');
      expect($<HTMLInputElement>(fixture, field('warning_threshold_percent')).value).toBe('80');
      expect($<HTMLSelectElement>(fixture, field('on_threshold')).value).toBe('pause_for_approval');
      expect(text(fixture)).toContain('never as a fabricated price');
    });

    it('refuses invalid values with a message per field and does not save', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      const api = TestBed.inject(SaioApi);
      const update = vi.spyOn(api, 'updatePlatformSettings');
      type(fixture, field('max_cost_per_task'), 'abc');
      type(fixture, field('max_agent_runs'), '1.5');
      type(fixture, field('max_total_tokens'), '0');
      type(fixture, field('warning_threshold_percent'), '101');
      button(fixture, 'Save budgets').click();
      fixture.detectChanges();

      expect(update).not.toHaveBeenCalled();
      expect($(fixture, field('max_cost_per_task')).getAttribute('aria-invalid')).toBe('true');
      expect($(fixture, '#platform-budget-max_cost_per_task-error').textContent).toContain('Enter a positive number.');
      expect($(fixture, '#platform-budget-max_agent_runs-error').textContent).toContain('Enter a whole number.');
      expect($(fixture, '#platform-budget-max_total_tokens-error').textContent).toContain('Enter a positive number.');
      expect($(fixture, '#platform-budget-warning_threshold_percent-error').textContent).toContain('1 to 100');
      expect($(fixture, field('max_runtime_minutes')).getAttribute('aria-invalid')).toBeNull();
      expect($(fixture, field('max_cost_per_task')).getAttribute('aria-describedby')).toContain('platform-budget-max_cost_per_task-error');
      expect(text(fixture)).toContain('4 fields need attention. Budgets were not saved.');

      // Fixing a field clears its message.
      type(fixture, field('max_cost_per_task'), '12.5');
      expect(root(fixture).querySelector('#platform-budget-max_cost_per_task-error')).toBeNull();
    });

    it('saves valid values and says it is simulated', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      type(fixture, field('max_cost_per_task'), '12.5');
      type(fixture, field('max_agent_runs'), '8');
      choose(fixture, field('on_threshold'), 'stop');
      button(fixture, 'Save budgets').click();
      await until(fixture, () => expect(live(fixture)).toContain('Budget defaults saved.'));
      expect(live(fixture)).toContain('Simulated. Nothing is saved or sent outside this page.');

      const saved = (await TestBed.inject(SaioApi).getPlatformSettings()).budget;
      expect(saved).toMatchObject({ max_cost_per_task: 12.5, max_agent_runs: 8, on_threshold: 'stop', max_total_tokens: 2_000_000 });
      expect($<HTMLInputElement>(fixture, field('max_cost_per_task')).value).toBe('12.5');
    });

    it('discards edits with Reset', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      type(fixture, field('max_agent_runs'), '99');
      choose(fixture, field('on_threshold'), 'warn');
      button(fixture, 'Reset').click();
      fixture.detectChanges();
      expect($<HTMLInputElement>(fixture, field('max_agent_runs')).value).toBe('20');
      expect($<HTMLSelectElement>(fixture, field('on_threshold')).value).toBe('pause_for_approval');
      expect(live(fixture)).toContain('Budget edits discarded');
    });

    it('explains a VALIDATION_FAILED answer and keeps what was typed', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      vi.spyOn(TestBed.inject(SaioApi), 'updatePlatformSettings').mockRejectedValue(failure('VALIDATION_FAILED'));
      type(fixture, field('max_agent_runs'), '8');
      button(fixture, 'Save budgets').click();
      await until(fixture, () => expect(text(fixture)).toContain('The service rejected these budget values'));
      expect(text(fixture)).toContain('VALIDATION_FAILED');
      expect(text(fixture)).toContain('Reference: sim-test0001');
      expect($<HTMLInputElement>(fixture, field('max_agent_runs')).value).toBe('8');
    });
  });

  describe('tool policy', () => {
    const chips = (f: ComponentFixture<unknown>, list: string) =>
      [...root(f).querySelectorAll<HTMLElement>(`[aria-labelledby="platform-list-${list}"] .chip code`)].map((c) => c.textContent);
    const addForm = (f: ComponentFixture<unknown>, list: string) => $<HTMLInputElement>(f, `#platform-add-${list}`).closest('form')!;
    const addTo = (f: ComponentFixture<unknown>, list: string, value: string) => {
      type(f, `#platform-add-${list}`, value);
      addForm(f, list).dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
      f.detectChanges();
    };

    it('lists the saved entries, a clean status and the hard system policy', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      expect(chips(fixture, 'allowlist')).toEqual(['github.com', 'api.github.com', 'registry.npmjs.org', 'pypi.org', '*.pythonhosted.org']);
      expect(chips(fixture, 'denied_paths').length).toBe(4);
      expect(chips(fixture, 'denied_commands').length).toBe(4);
      expect($<HTMLSelectElement>(fixture, '#platform-network-mode').value).toBe('allowlist');
      expect($<HTMLSelectElement>(fixture, '#platform-escalation').value).toBe('human_approval');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect(button(fixture, 'Reset').disabled).toBe(true);
      expect(text(fixture)).toContain('The policy is saved.');
      expect(root(fixture).querySelectorAll('.rules li').length).toBe(5);
      expect(text(fixture)).toContain('No host Docker socket is ever mounted into a sandbox.');
    });

    it('adds an entry to the draft, marks it unsaved and saves it', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      addTo(fixture, 'allowlist', '  Api.Example.com  ');
      expect(chips(fixture, 'allowlist')).toContain('Api.Example.com');
      expect($<HTMLInputElement>(fixture, '#platform-add-allowlist').value).toBe('');
      expect(live(fixture)).toContain('Api.Example.com added to allowed hosts in the draft policy.');
      expect(text(fixture)).toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(false);
      expect((await TestBed.inject(SaioApi).getPlatformSettings()).tool_policy.allowlist).not.toContain('Api.Example.com');

      button(fixture, 'Save policy').click();
      await until(fixture, () => expect(live(fixture)).toContain('Tool policy saved.'));
      expect(live(fixture)).toContain('Simulated.');
      expect(text(fixture)).not.toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect((await TestBed.inject(SaioApi).getPlatformSettings()).tool_policy.allowlist).toContain('Api.Example.com');
    });

    it('refuses a host with a scheme or path, an empty value and a long one', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      addTo(fixture, 'allowlist', 'https://example.com/path');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('Enter a host such as api.example.com');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('VALIDATION_FAILED');
      expect($(fixture, '#platform-add-allowlist').getAttribute('aria-invalid')).toBe('true');
      addTo(fixture, 'allowlist', 'localhost');
      expect($(fixture, '#platform-add-allowlist-error')).toBeTruthy();
      addTo(fixture, 'denied_paths', '   ');
      expect($(fixture, '#platform-add-denied_paths-error').textContent).toContain('Enter a value to add.');
      expect(root(fixture).querySelector('#platform-add-allowlist-error')).toBeNull();
      addTo(fixture, 'denied_commands', 'x'.repeat(121));
      expect($(fixture, '#platform-add-denied_commands-error').textContent).toContain('at most 120 characters');
      expect(text(fixture)).not.toContain('Unsaved changes');
    });

    it('refuses a duplicate as a conflict', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      addTo(fixture, 'allowlist', 'github.com');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('CONFLICT');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('already in the list');
      addTo(fixture, 'denied_commands', 'sudo *');
      expect($(fixture, '#platform-add-denied_commands-error').textContent).toContain('already in the list');
    });

    it('removes an entry from the draft and resets to the saved policy', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      const remove = $<HTMLButtonElement>(fixture, 'button[aria-label="Remove pypi.org from Allowed hosts"]');
      remove.click();
      fixture.detectChanges();
      expect(chips(fixture, 'allowlist')).not.toContain('pypi.org');
      expect(live(fixture)).toContain('pypi.org removed from allowed hosts in the draft policy.');
      expect(text(fixture)).toContain('Unsaved changes');

      choose(fixture, '#platform-network-mode', 'restricted');
      button(fixture, 'Reset').click();
      fixture.detectChanges();
      expect(chips(fixture, 'allowlist')).toContain('pypi.org');
      expect($<HTMLSelectElement>(fixture, '#platform-network-mode').value).toBe('allowlist');
      expect(text(fixture)).not.toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect(live(fixture)).toContain('Policy edits discarded.');
    });

    it('is not dirty when an edit is undone', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      addTo(fixture, 'denied_paths', '**/secrets/**');
      expect(button(fixture, 'Save policy').disabled).toBe(false);
      $<HTMLButtonElement>(fixture, 'button[aria-label="Remove **/secrets/** from Denied paths"]').click();
      fixture.detectChanges();
      expect(button(fixture, 'Save policy').disabled).toBe(true);
    });

    it('warns about unrestricted network and auto-allow, and explains each mode', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      expect(root(fixture).querySelector('#platform-network-warning')).toBeNull();
      expect($(fixture, '#platform-network-help').textContent).toContain('Only the hosts in the allowlist below can be reached.');

      choose(fixture, '#platform-network-mode', 'unrestricted');
      expect($(fixture, '#platform-network-warning').textContent).toContain('Unrestricted needs explicit policy or approval.');
      expect($(fixture, '#platform-network-mode').getAttribute('aria-describedby')).toContain('platform-network-warning');
      expect($(fixture, '#platform-network-help').textContent).toContain('Any host can be reached.');

      expect(root(fixture).querySelector('#platform-escalation-warning')).toBeNull();
      choose(fixture, '#platform-escalation', 'auto_allow');
      expect($(fixture, '#platform-escalation-warning').textContent).toContain('Auto-allow widens access without a human.');
      expect($(fixture, '#platform-escalation-help').textContent).toContain('fails closed');
      expect(button(fixture, 'Save policy').disabled).toBe(false);
    });

    it('explains a VALIDATION_FAILED answer and keeps the draft', async () => {
      const fixture = setup('team-admin', 'policy');
      await ready(fixture);
      vi.spyOn(TestBed.inject(SaioApi), 'updatePlatformSettings').mockRejectedValue(failure('VALIDATION_FAILED'));
      addTo(fixture, 'allowlist', 'api.example.com');
      button(fixture, 'Save policy').click();
      await until(fixture, () => expect(text(fixture)).toContain('The service rejected this policy'));
      expect(chips(fixture, 'allowlist')).toContain('api.example.com');
      expect(text(fixture)).toContain('Unsaved changes');
    });
  });

  describe('secrets', () => {
    const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];
    const refInput = (f: ComponentFixture<unknown>) => $<HTMLInputElement>(f, '#platform-secret-ref');
    const addReference = (f: ComponentFixture<unknown>, value: string) => {
      type(f, '#platform-secret-ref', value);
      refInput(f).closest('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
      f.detectChanges();
    };

    it('lists references with scope, consumers, status and age, and says values are never shown', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const all = await TestBed.inject(SaioApi).listSecretReferences();
      expect(rows(fixture).length).toBe(all.length);
      expect(text(fixture)).toContain('Values are never shown');
      expect(text(fixture)).toContain('never the secret itself');
      const used = all.find((s) => s.used_by.length > 0)!;
      const row = rows(fixture).find((r) => r.textContent?.includes(used.reference))!;
      expect(row.textContent).toContain(used.used_by[0]);
      expect(row.querySelector('time')?.getAttribute('title')).toBeTruthy();
      expect(row.querySelector('.badge')?.textContent).toMatch(/Resolved|Unresolved|Misconfigured/);
      const idle = rows(fixture).find((r) => r.textContent?.includes('secret://projects/atlas-api/deploy-token'))!;
      expect(idle.textContent).toContain('Not in use');
      expect(idle.textContent).toContain('Project');
    });

    it('adds a reference as unresolved', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const before = rows(fixture).length;
      choose(fixture, '#platform-secret-scope', 'project');
      addReference(fixture, 'secret://providers/mistral/default');
      await until(fixture, () => expect(rows(fixture).length).toBe(before + 1));
      expect(live(fixture)).toContain('Reference secret://providers/mistral/default added as unresolved. No value was stored.');
      expect(live(fixture)).toContain('Simulated.');
      expect(refInput(fixture).value).toBe('');
      const created = (await TestBed.inject(SaioApi).listSecretReferences()).find((s) => s.reference === 'secret://providers/mistral/default')!;
      expect(created.scope).toBe('project');
      expect(created.resolve_status).toBe('unresolved');
    });

    it('refuses a pasted key, clears the field and never shows it', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const api = TestBed.inject(SaioApi);
      const create = vi.spyOn(api, 'createSecretReference');
      const before = rows(fixture).length;
      const pasted = 'sk-ant-api03-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
      addReference(fixture, pasted);

      expect(create).not.toHaveBeenCalled();
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('looks like a secret value, not a reference');
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('VALIDATION_FAILED');
      expect(refInput(fixture).value).toBe('');
      expect(refInput(fixture).getAttribute('aria-invalid')).toBe('true');
      expect(rows(fixture).length).toBe(before);
      expect(root(fixture).innerHTML).not.toContain(pasted);
      expect(text(fixture)).not.toContain('ABCDEFGHIJKLMNOPQRSTUVWXYZ');
      expect(live(fixture)).toBe('');
      expect(document.body.innerHTML).not.toContain(pasted);
    });

    it('treats a long unprefixed token as a value too', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      addReference(fixture, 'Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA');
      expect(refInput(fixture).value).toBe('');
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('looks like a secret value');
    });

    it('refuses a malformed reference and a duplicate', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      addReference(fixture, 'providers/anthropic');
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('must start with secret://');
      addReference(fixture, '');
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('required');
      const existing = (await TestBed.inject(SaioApi).listSecretReferences())[0].reference;
      addReference(fixture, existing);
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('CONFLICT');
      expect($(fixture, '#platform-secret-ref-error').textContent).toContain('already exists');
      // Typing again clears the message.
      type(fixture, '#platform-secret-ref', 'secret://x');
      expect(root(fixture).querySelector('#platform-secret-ref-error')).toBeNull();
    });

    it('explains a VALIDATION_FAILED and a CONFLICT answered by the service without echoing the value', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const create = vi.spyOn(TestBed.inject(SaioApi), 'createSecretReference').mockRejectedValue(failure('CONFLICT'));
      addReference(fixture, 'secret://providers/new/default');
      await until(fixture, () => expect(text(fixture)).toContain('This reference already exists. The list was refreshed.'));
      create.mockRejectedValue(failure('VALIDATION_FAILED'));
      addReference(fixture, 'secret://providers/other/default');
      await until(fixture, () => expect(text(fixture)).toContain('accepts only secret:// references, never a value'));
    });

    it('removes a reference nothing uses', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const before = rows(fixture).length;
      $<HTMLButtonElement>(fixture, 'button[aria-label="Remove secret://projects/atlas-api/deploy-token"]').click();
      await until(fixture, () => expect(rows(fixture).length).toBe(before - 1));
      expect(live(fixture)).toContain('Reference secret://projects/atlas-api/deploy-token removed.');
      expect(live(fixture)).toContain('Simulated.');
    });

    it('explains a conflict when a provider still uses the reference and keeps the list', async () => {
      const fixture = setup('team-admin', 'secrets');
      await ready(fixture);
      const used = (await TestBed.inject(SaioApi).listSecretReferences()).find((s) => s.used_by.length > 0)!;
      const before = rows(fixture).length;
      $<HTMLButtonElement>(fixture, `#platform-secret-remove-${used.id}`).click();
      await until(fixture, () => expect(text(fixture)).toContain('still used by a provider'));
      expect(text(fixture)).toContain('CONFLICT');
      expect(rows(fixture).length).toBe(before);
      expect(rows(fixture).some((r) => r.textContent?.includes(used.reference))).toBe(true);
    });
  });

  describe('plugins', () => {
    const cards = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('li.plugin')];
    const switchOf = (f: ComponentFixture<unknown>, id: string) => $<HTMLButtonElement>(f, `#platform-plugin-switch-${id}`);

    it('shows each plugin with its extension point, version, description and capabilities', async () => {
      const fixture = setup('team-admin', 'plugins');
      await ready(fixture);
      expect(cards(fixture).length).toBe(7);
      const github = cards(fixture)[0];
      expect(github.textContent).toContain('GitHub');
      expect(github.textContent).toContain('SourceControlProvider');
      expect(github.textContent).toContain('v1.4.0');
      expect(github.textContent).toContain('pull_request.create');
      expect(text(fixture)).toContain('5 of 7 enabled');
      expect(text(fixture)).toContain('Installing is not trusting.');
      expect(root(fixture).querySelectorAll('details li').length).toBe(10);
      expect(switchOf(fixture, 'github').getAttribute('role')).toBe('switch');
      expect(switchOf(fixture, 'github').getAttribute('aria-checked')).toBe('true');
      expect(switchOf(fixture, 'linear').getAttribute('aria-checked')).toBe('false');
    });

    it('enables and disables a plugin', async () => {
      const fixture = setup('team-admin', 'plugins');
      await ready(fixture);
      switchOf(fixture, 'linear').click();
      await until(fixture, () => expect(switchOf(fixture, 'linear').getAttribute('aria-checked')).toBe('true'));
      expect(live(fixture)).toContain('Linear enabled.');
      expect(live(fixture)).toContain('Simulated.');
      expect(text(fixture)).toContain('6 of 7 enabled');

      switchOf(fixture, 'linear').click();
      await until(fixture, () => expect(switchOf(fixture, 'linear').getAttribute('aria-checked')).toBe('false'));
      expect(live(fixture)).toContain('Linear disabled.');
      expect(text(fixture)).toContain('5 of 7 enabled');
    });

    it('cannot enable a plugin without an adapter and says why', async () => {
      const fixture = setup('team-admin', 'plugins');
      await ready(fixture);
      const slack = switchOf(fixture, 'slack');
      expect(slack.disabled).toBe(true);
      expect(slack.getAttribute('aria-describedby')).toBe('platform-plugin-slack-note');
      expect($(fixture, '#platform-plugin-slack-note').textContent).toContain('No adapter exists for this plugin yet');
      expect(text(fixture)).toContain('No adapter yet');
      slack.click();
      expect(slack.getAttribute('aria-checked')).toBe('false');
    });

    it('explains a CONFLICT answered for a plugin', async () => {
      const fixture = setup('team-admin', 'plugins');
      await ready(fixture);
      vi.spyOn(TestBed.inject(SaioApi), 'setPluginEnabled').mockRejectedValue(failure('CONFLICT'));
      switchOf(fixture, 'linear').click();
      await until(fixture, () => expect(text(fixture)).toContain('has no adapter yet, so it cannot be enabled. Nothing was changed.'));
      expect(switchOf(fixture, 'linear').getAttribute('aria-checked')).toBe('false');
    });
  });

  describe('diagnostics', () => {
    const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];

    it('shows one row per component with a translated name, status, detail and age', async () => {
      const fixture = setup('team-admin', 'diagnostics');
      await ready(fixture);
      expect(rows(fixture).length).toBe(8);
      expect(rows(fixture)[0].textContent).toContain('PostgreSQL');
      expect(rows(fixture)[0].textContent).toContain('Healthy');
      expect(rows(fixture)[0].textContent).toContain('All 14 migrations applied.');
      expect(rows(fixture)[5].textContent).toContain('Source control integrations');
      expect(rows(fixture)[5].textContent).toContain('Unavailable');
      expect(rows(fixture)[7].textContent).toContain('Unknown');
      expect(rows(fixture)[0].querySelector('time')?.getAttribute('title')).toBeTruthy();
      expect(text(fixture)).toContain('4 healthy');
      expect(text(fixture)).toContain('2 degraded');
      expect(text(fixture)).toContain('1 unavailable');
      expect(text(fixture)).not.toContain('Checks have not run yet.');
      expect(text(fixture)).toContain('no real service is probed');
    });

    it('shows a busy state while running, then the scripted result', async () => {
      const fixture = setup('team-admin', 'diagnostics');
      await ready(fixture);
      const run = $<HTMLButtonElement>(fixture, '#platform-run-checks');
      run.focus();
      run.click();
      fixture.detectChanges();

      expect(run.getAttribute('aria-disabled')).toBe('true');
      expect(run.textContent).toContain('Running checks…');
      expect(root(fixture).querySelector('.table-wrap')?.getAttribute('aria-busy')).toBe('true');
      expect(rows(fixture).every((r) => r.textContent?.includes('Checking…'))).toBe(true);
      expect(live(fixture)).toContain('no real service is probed');
      expect(document.activeElement).toBe(run);

      await until(fixture, () => expect(live(fixture)).toContain('Checks finished (scripted): 5 healthy, 3 need attention.'));
      expect(run.getAttribute('aria-disabled')).toBeNull();
      expect(run.textContent).toContain('Run checks');
      expect(root(fixture).querySelector('.table-wrap')?.getAttribute('aria-busy')).toBe('false');
      expect(rows(fixture)[1].textContent).toContain('Replica lag 12 ms.');
      expect(live(fixture)).toContain('Simulated.');
      expect(document.activeElement).toBe(run);
    });

    it('ignores a second click while running', async () => {
      const fixture = setup('team-admin', 'diagnostics');
      await ready(fixture);
      const run = vi.spyOn(TestBed.inject(SaioApi), 'runHealthChecks');
      const buttonEl = $<HTMLButtonElement>(fixture, '#platform-run-checks');
      buttonEl.click();
      buttonEl.click();
      expect(run).toHaveBeenCalledTimes(1);
      await until(fixture, () => expect(live(fixture)).toContain('Checks finished'));
    });
  });

  describe('empty workspace', () => {
    it('shows defaults, empty secrets and plugins, and checks that never ran', async () => {
      const fixture = setup('empty');
      await ready(fixture);
      expect($<HTMLInputElement>(fixture, '#platform-budget-max_cost_per_task').value).toBe('10');
      expect($<HTMLSelectElement>(fixture, '#platform-budget-on_threshold').value).toBe('warn');
      expect($(fixture, '#platform-tab-diagnostics').textContent).not.toContain('issue');

      fixture.componentRef.setInput('tab', 'policy');
      await until(fixture, () => expect(panel(fixture).id).toBe('platform-panel-policy'));
      expect($<HTMLSelectElement>(fixture, '#platform-network-mode').value).toBe('disabled');
      expect(text(fixture)).toContain('Nothing listed.');

      fixture.componentRef.setInput('tab', 'secrets');
      await until(fixture, () => expect(text(fixture)).toContain('No secret references yet'));
      expect(root(fixture).querySelector('table')).toBeNull();

      fixture.componentRef.setInput('tab', 'plugins');
      await until(fixture, () => expect(text(fixture)).toContain('No plugins installed'));
      expect(text(fixture)).toContain('0 of 0 enabled');

      fixture.componentRef.setInput('tab', 'diagnostics');
      await until(fixture, () => expect(text(fixture)).toContain('Checks have not run yet.'));
      expect(root(fixture).querySelectorAll('tbody tr').length).toBe(8);
      expect(text(fixture)).toContain('Never');
      expect(text(fixture)).toContain('8 unknown');
    });
  });

  describe('roles', () => {
    const tabs = ['budgets', 'policy', 'secrets', 'plugins', 'diagnostics'];
    const controls = (f: ComponentFixture<unknown>) =>
      [...panel(f).querySelectorAll<HTMLInputElement | HTMLSelectElement | HTMLButtonElement>('input, select, button')];

    it('lets an Admin edit every section', async () => {
      const fixture = setup('team-admin');
      await ready(fixture);
      expect(text(fixture)).toContain('You can edit platform settings.');
      expect(text(fixture)).toContain('As Admin you can change');
      for (const tab of tabs) {
        fixture.componentRef.setInput('tab', tab);
        await until(fixture, () => expect(panel(fixture).id).toBe(`platform-panel-${tab}`));
        const enabled = controls(fixture).filter((c) => !c.disabled);
        expect(enabled.length).toBeGreaterThan(0);
        // Without an edit, Save policy and Reset are the only controls that wait.
        const disabled = controls(fixture).filter((c) => c.disabled).map((c) => c.id || c.textContent?.trim());
        expect(disabled.every((d) => ['platform-policy-save', 'platform-policy-reset', 'platform-plugin-switch-slack'].includes(d ?? ''))).toBe(true);
      }
    });

    it('lets the solo Owner edit', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      expect(text(fixture)).toContain('As Owner you can change');
      expect($<HTMLInputElement>(fixture, '#platform-budget-max_agent_runs').disabled).toBe(false);
    });

    for (const [scenario, role] of [
      ['team-developer', 'Developer'],
      ['team-reviewer', 'Reviewer'],
      ['team-viewer', 'Viewer'],
    ] as const) {
      it(`shows a ${role} everything read-only with the reason`, async () => {
        const fixture = setup(scenario);
        await ready(fixture);
        expect(text(fixture)).toContain(`Read-only for ${role}.`);
        expect(text(fixture)).toContain('only Owner and Admin can change them');
        for (const tab of tabs) {
          fixture.componentRef.setInput('tab', tab);
          await until(fixture, () => expect(panel(fixture).id).toBe(`platform-panel-${tab}`));
          const all = controls(fixture);
          expect(all.length).toBeGreaterThan(0);
          const enabled = all.filter((c) => !c.disabled).map((c) => c.id || c.textContent?.trim());
          expect(enabled).toEqual([]);
          // Every disabled control points at the note that explains it.
          for (const control of all) expect(control.getAttribute('aria-describedby')).toContain('platform-role-note');
        }
        expect(root(fixture).querySelector('#platform-role-note')).toBeTruthy();
      });
    }

    it('still shows a read-only role the data it may see', async () => {
      const fixture = setup('team-viewer', 'secrets');
      await ready(fixture);
      expect(root(fixture).querySelectorAll('tbody tr').length).toBeGreaterThan(0);
      expect(text(fixture)).toContain('Values are never shown');
    });
  });
});

describe('platform helpers', () => {
  const draft: BudgetDraft = {
    max_cost_per_task: '20',
    max_agent_runs: '20',
    max_total_tokens: '2000000',
    max_runtime_minutes: '90',
    warning_threshold_percent: '80',
    on_threshold: 'warn',
  };

  describe('validateBudget', () => {
    it('turns valid text into numbers', () => {
      expect(validateBudget({ ...draft, max_cost_per_task: ' 12.50 ' })).toEqual({
        budget: {
          max_cost_per_task: 12.5,
          max_agent_runs: 20,
          max_total_tokens: 2_000_000,
          max_runtime_minutes: 90,
          warning_threshold_percent: 80,
          on_threshold: 'warn',
        },
        problems: {},
      });
    });

    it('wants a positive number, whole numbers for counts and a whole percent from 1 to 100', () => {
      const { budget, problems } = validateBudget({
        ...draft,
        max_cost_per_task: '0',
        max_agent_runs: '2.5',
        max_total_tokens: '-1',
        max_runtime_minutes: '',
        warning_threshold_percent: '0',
      });
      expect(budget).toBeNull();
      expect(problems).toEqual({
        max_cost_per_task: 'positive',
        max_agent_runs: 'whole',
        max_total_tokens: 'positive',
        max_runtime_minutes: 'positive',
        warning_threshold_percent: 'percent',
      });
    });

    it('accepts the ends of the percent range and refuses what is past them', () => {
      expect(validateBudget({ ...draft, warning_threshold_percent: '1' }).budget).not.toBeNull();
      expect(validateBudget({ ...draft, warning_threshold_percent: '100' }).budget).not.toBeNull();
      expect(validateBudget({ ...draft, warning_threshold_percent: '101' }).problems.warning_threshold_percent).toBe('percent');
      expect(validateBudget({ ...draft, warning_threshold_percent: '50.5' }).problems.warning_threshold_percent).toBe('percent');
      expect(validateBudget({ ...draft, max_cost_per_task: '1e3' }).problems.max_cost_per_task).toBe('positive');
    });
  });

  describe('checkEntry', () => {
    it('trims and accepts a host with a wildcard or port', () => {
      expect(checkEntry('allowlist', '  *.example.com ', [])).toEqual({ value: '*.example.com' });
      expect(checkEntry('allowlist', 'api.example.com:8443', [])).toEqual({ value: 'api.example.com:8443' });
      expect(checkEntry('allowlist', 'API.Example.COM', [])).toEqual({ value: 'API.Example.COM' });
    });

    it('refuses a host with a scheme, path, no dot or a bad label', () => {
      for (const bad of ['https://example.com', 'example.com/path', 'localhost', '-a.example.com', 'a..com', 'a.com:99999x']) {
        expect(checkEntry('allowlist', bad, [])).toEqual({ problem: 'host', code: 'VALIDATION_FAILED' });
      }
    });

    it('takes any text for paths and commands but not an empty or long one', () => {
      expect(checkEntry('denied_paths', '**/secrets/**', [])).toEqual({ value: '**/secrets/**' });
      expect(checkEntry('denied_commands', 'curl * | sh', [])).toEqual({ value: 'curl * | sh' });
      expect(checkEntry('denied_paths', '   ', [])).toEqual({ problem: 'empty', code: 'VALIDATION_FAILED' });
      expect(checkEntry('denied_paths', 'x'.repeat(120), [])).toEqual({ value: 'x'.repeat(120) });
      expect(checkEntry('denied_paths', 'x'.repeat(121), [])).toEqual({ problem: 'length', code: 'VALIDATION_FAILED' });
    });

    it('reports a duplicate as a conflict', () => {
      expect(checkEntry('denied_commands', ' sudo * ', ['sudo *'])).toEqual({ problem: 'duplicate', code: 'CONFLICT' });
    });
  });

  describe('checkReference', () => {
    it('accepts a secret:// reference', () => {
      expect(checkReference(' secret://providers/openai/default ', [])).toEqual({ value: 'secret://providers/openai/default' });
    });

    it('recognises well-known key shapes and long tokens as values', () => {
      for (const value of ['sk-abc123', 'ghp_abcdef', 'github_pat_abc', 'xoxb-1234', 'AKIAABCDEFG', 'AIzaSyAbc', 'eyJhbGciOi', 'abcdefghijklmnopqrstuvwxyz0123456789']) {
        expect(checkReference(value, [])).toEqual({ problem: 'keylike', code: 'VALIDATION_FAILED' });
      }
    });

    it('refuses other text that is not a reference, and an empty one', () => {
      for (const value of ['providers/openai', 'secret:/x', 'secret://', 'secret://has space', 'short']) {
        expect(checkReference(value, [])).toEqual({ problem: 'format', code: 'VALIDATION_FAILED' });
      }
      expect(checkReference('  ', [])).toEqual({ problem: 'empty', code: 'VALIDATION_FAILED' });
    });

    it('reports an existing reference as a conflict', () => {
      expect(checkReference('secret://a/b', ['secret://a/b'])).toEqual({ problem: 'duplicate', code: 'CONFLICT' });
    });
  });

  it('chooses the specific explanation for an action or the generic one', () => {
    expect(errorKey('secretRemove', 'CONFLICT')).toBe('platform.errors.secretRemove.CONFLICT');
    expect(errorKey('budget', 'VALIDATION_FAILED')).toBe('platform.errors.budget.VALIDATION_FAILED');
    expect(errorKey('plugin', 'CONFLICT')).toBe('platform.errors.plugin.CONFLICT');
    expect(errorKey('checks', 'CONFLICT')).toBe('errors.CONFLICT');
    expect(errorKey('budget', 'PERMISSION_DENIED')).toBe('errors.PERMISSION_DENIED');
    expect(errorKey('secretAdd', 'INTERNAL_ERROR')).toBe('errors.INTERNAL_ERROR');
  });

  it('joins only the ids that apply', () => {
    expect(describedBy('a', false, 'b', null, undefined)).toBe('a b');
    expect(describedBy(false, null)).toBeNull();
  });

  it('counts degraded and unavailable as issues but not unknown', () => {
    expect(['healthy', 'degraded', 'unavailable', 'unknown'].map((s) => isIssue(s as never))).toEqual([false, true, true, false]);
  });

  it('compares policies by content', () => {
    const policy: ToolPolicy = { network_mode: 'disabled', allowlist: ['a.com'], denied_paths: [], denied_commands: [], escalation_default: 'auto_deny' };
    expect(samePolicy(policy, structuredClone(policy))).toBe(true);
    expect(samePolicy(policy, { ...policy, allowlist: [] })).toBe(false);
  });
});
