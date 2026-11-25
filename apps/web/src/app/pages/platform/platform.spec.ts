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
  describedBy,
  errorKey,
  samePolicy,
  validateBudget,
} from './platform-view';

function setup(scenario: ScenarioId, tab?: string): ComponentFixture<Platform> {
  TestBed.configureTestingModule({
    imports: [Platform],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Platform);
  fixture.componentRef.setInput('projectId', 'p-solo');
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

describe('Project limits and policies', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(root(fixture).querySelector('.state[role="status"]')).not.toBeNull());
    expect(root(fixture).querySelector('[role="tablist"]')).toBeNull();
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');

    button(fixture, 'Try again').click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
  });

  it('says it is a simulation', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    expect(text(fixture)).toMatch(/simulat/i);
  });

  describe('tabs', () => {
    it('shows the budget and policy tabs with budgets selected', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      const tabs = [...root(fixture).querySelectorAll<HTMLElement>('[role="tab"]')];
      expect(tabs.map((t) => t.id)).toEqual(['platform-tab-budgets', 'platform-tab-policy']);
      expect(tabs.map((t) => t.getAttribute('aria-selected'))).toEqual(['true', 'false']);
      expect(tabs.map((t) => t.getAttribute('tabindex'))).toEqual(['0', '-1']);
      expect(panel(fixture).getAttribute('aria-labelledby')).toBe('platform-tab-budgets');
    });

    it('renders every section with translated text and no catalog keys', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      for (const tab of ['budgets', 'policy']) {
        fixture.componentRef.setInput('tab', tab);
        await until(fixture, () => expect(panel(fixture).id).toBe(`platform-panel-${tab}`));
        expect(text(fixture)).not.toMatch(/\b(platform|errors|roles|nav|common)\.[A-Za-z_]+\.[A-Za-z_.]*/);
        expect(root(fixture).innerHTML).not.toMatch(/(aria-label|placeholder|title)="(platform|errors)\./);
      }
    });

    it('selects the tab named in the query parameter', async () => {
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      expect(panel(fixture).id).toBe('platform-panel-policy');
      expect($(fixture, '#platform-tab-policy').getAttribute('aria-selected')).toBe('true');
      expect($(fixture, '#platform-tab-policy').getAttribute('tabindex')).toBe('0');
    });

    it('falls back to budgets for an unknown tab', async () => {
      const fixture = setup('solo', 'nope');
      await ready(fixture);
      expect(panel(fixture).id).toBe('platform-panel-budgets');
    });

    it('writes a clicked tab into the query parameters', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
      $(fixture, '#platform-tab-policy').click();
      expect(navigate).toHaveBeenCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: 'policy' }, queryParamsHandling: 'merge' });
      $(fixture, '#platform-tab-budgets').click();
      expect(navigate).toHaveBeenCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: null }, queryParamsHandling: 'merge' });
    });

    it('moves between tabs with the arrow keys, Home and End, wrapping around', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
      const press = (key: string, id = 'platform-tab-budgets') =>
        $(fixture, `#${id}`).dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));

      press('ArrowRight');
      expect(navigate).toHaveBeenLastCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: 'policy' }, queryParamsHandling: 'merge' });
      press('End');
      expect(navigate).toHaveBeenLastCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: 'policy' }, queryParamsHandling: 'merge' });
      press('ArrowLeft');
      expect(navigate).toHaveBeenLastCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: 'policy' }, queryParamsHandling: 'merge' });
      press('Home');
      expect(navigate).toHaveBeenLastCalledWith(['/projects', 'p-solo', 'settings', 'policies'], { queryParams: { tab: null }, queryParamsHandling: 'merge' });
      const calls = navigate.mock.calls.length;
      press('a');
      expect(navigate.mock.calls.length).toBe(calls);
    });

    it('moves focus to the activated tab', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      $(fixture, '#platform-tab-budgets').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      await Promise.resolve();
      expect(document.activeElement?.id).toBe('platform-tab-policy');
    });

    it('drops a message when the tab changes', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      button(fixture, 'Reset').click();
      await until(fixture, () => expect(live(fixture)).toContain('Budget edits discarded'));
      fixture.componentRef.setInput('tab', 'policy');
      await until(fixture, () => expect(live(fixture)).toBe(''));
    });
  });

  describe('budgets', () => {
    const field = (name: string) => `#platform-budget-${name}`;

    it('shows the saved values and explains subscription cost', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      expect($<HTMLInputElement>(fixture, field('max_cost_per_task')).value).toBe('10');
      expect($<HTMLInputElement>(fixture, field('max_agent_runs')).value).toBe('10');
      expect($<HTMLInputElement>(fixture, field('max_total_tokens')).value).toBe('500000');
      expect($<HTMLInputElement>(fixture, field('max_runtime_minutes')).value).toBe('60');
      expect($<HTMLInputElement>(fixture, field('warning_threshold_percent')).value).toBe('80');
      expect($<HTMLSelectElement>(fixture, field('on_threshold')).value).toBe('warn');
      expect(text(fixture)).toContain('never as a fabricated price');
    });

    it('refuses invalid values with a message per field and does not save', async () => {
      const fixture = setup('solo');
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
      const fixture = setup('solo');
      await ready(fixture);
      type(fixture, field('max_cost_per_task'), '12.5');
      type(fixture, field('max_agent_runs'), '8');
      choose(fixture, field('on_threshold'), 'stop');
      button(fixture, 'Save budgets').click();
      await until(fixture, () => expect(live(fixture)).toContain('Budget defaults saved.'));
      expect(live(fixture)).toMatch(/simulat/i);

      const saved = (await TestBed.inject(SaioApi).getPlatformSettings('p-solo')).budget;
      expect(saved).toMatchObject({ max_cost_per_task: 12.5, max_agent_runs: 8, on_threshold: 'stop', max_total_tokens: 500_000 });
      expect($<HTMLInputElement>(fixture, field('max_cost_per_task')).value).toBe('12.5');
      expect((await TestBed.inject(SaioApi).getPlatformSettings('p-beacon')).budget.max_cost_per_task).toBe(15);
    });

    it('discards edits with Reset', async () => {
      const fixture = setup('solo');
      await ready(fixture);
      type(fixture, field('max_agent_runs'), '99');
      choose(fixture, field('on_threshold'), 'stop');
      button(fixture, 'Reset').click();
      fixture.detectChanges();
      expect($<HTMLInputElement>(fixture, field('max_agent_runs')).value).toBe('10');
      expect($<HTMLSelectElement>(fixture, field('on_threshold')).value).toBe('warn');
      expect(live(fixture)).toContain('Budget edits discarded');
    });

    it('explains a VALIDATION_FAILED answer and keeps what was typed', async () => {
      const fixture = setup('solo');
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
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      expect(chips(fixture, 'allowlist')).toEqual([]);
      expect(chips(fixture, 'denied_paths').length).toBe(3);
      expect(chips(fixture, 'denied_commands').length).toBe(2);
      expect($<HTMLSelectElement>(fixture, '#platform-network-mode').value).toBe('disabled');
      expect($<HTMLSelectElement>(fixture, '#platform-escalation').value).toBe('human_approval');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect(button(fixture, 'Reset').disabled).toBe(true);
      expect(text(fixture)).toContain('The policy is saved.');
      expect(root(fixture).querySelectorAll('.rules li').length).toBe(5);
      expect(text(fixture)).toContain('No host Docker socket is ever mounted into a sandbox.');
    });

    it('adds an entry to the draft, marks it unsaved and saves it', async () => {
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      addTo(fixture, 'allowlist', '  Api.Example.com  ');
      expect(chips(fixture, 'allowlist')).toContain('Api.Example.com');
      expect($<HTMLInputElement>(fixture, '#platform-add-allowlist').value).toBe('');
      expect(live(fixture)).toContain('Api.Example.com added to allowed hosts in the draft policy.');
      expect(text(fixture)).toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(false);
      expect((await TestBed.inject(SaioApi).getPlatformSettings('p-solo')).tool_policy.allowlist).not.toContain('Api.Example.com');

      button(fixture, 'Save policy').click();
      await until(fixture, () => expect(live(fixture)).toContain('Tool policy saved.'));
      expect(live(fixture)).toMatch(/simulat/i);
      expect(text(fixture)).not.toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect((await TestBed.inject(SaioApi).getPlatformSettings('p-solo')).tool_policy.allowlist).toContain('Api.Example.com');
    });

    it('refuses a host with a scheme or path, an empty value and a long one', async () => {
      const fixture = setup('solo', 'policy');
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
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      addTo(fixture, 'allowlist', 'github.com');
      addTo(fixture, 'allowlist', 'github.com');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('CONFLICT');
      expect($(fixture, '#platform-add-allowlist-error').textContent).toContain('already in the list');
      addTo(fixture, 'denied_commands', 'sudo *');
      expect($(fixture, '#platform-add-denied_commands-error').textContent).toContain('already in the list');
    });

    it('removes an entry from the draft and resets to the saved policy', async () => {
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      const remove = $<HTMLButtonElement>(fixture, 'button[aria-label="Remove sudo * from Denied command patterns"]');
      remove.click();
      fixture.detectChanges();
      expect(chips(fixture, 'denied_commands')).not.toContain('sudo *');
      expect(live(fixture)).toContain('sudo * removed from denied command patterns in the draft policy.');
      expect(text(fixture)).toContain('Unsaved changes');

      choose(fixture, '#platform-network-mode', 'restricted');
      button(fixture, 'Reset').click();
      fixture.detectChanges();
      expect(chips(fixture, 'denied_commands')).toContain('sudo *');
      expect($<HTMLSelectElement>(fixture, '#platform-network-mode').value).toBe('disabled');
      expect(text(fixture)).not.toContain('Unsaved changes');
      expect(button(fixture, 'Save policy').disabled).toBe(true);
      expect(live(fixture)).toContain('Policy edits discarded.');
    });

    it('is not dirty when an edit is undone', async () => {
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      addTo(fixture, 'denied_paths', '**/secrets/**');
      expect(button(fixture, 'Save policy').disabled).toBe(false);
      $<HTMLButtonElement>(fixture, 'button[aria-label="Remove **/secrets/** from Denied paths"]').click();
      fixture.detectChanges();
      expect(button(fixture, 'Save policy').disabled).toBe(true);
    });

    it('warns about unrestricted network and auto-allow, and explains each mode', async () => {
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      expect(root(fixture).querySelector('#platform-network-warning')).toBeNull();
      expect($(fixture, '#platform-network-help').textContent).toContain('Sandboxes have no outbound network access.');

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
      const fixture = setup('solo', 'policy');
      await ready(fixture);
      vi.spyOn(TestBed.inject(SaioApi), 'updatePlatformSettings').mockRejectedValue(failure('VALIDATION_FAILED'));
      addTo(fixture, 'allowlist', 'api.example.com');
      button(fixture, 'Save policy').click();
      await until(fixture, () => expect(text(fixture)).toContain('The service rejected this policy'));
      expect(chips(fixture, 'allowlist')).toContain('api.example.com');
      expect(text(fixture)).toContain('Unsaved changes');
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

  it('chooses the specific explanation for an action or the generic one', () => {
    expect(errorKey('budget', 'VALIDATION_FAILED')).toBe('platform.errors.budget.VALIDATION_FAILED');
    expect(errorKey('policy', 'VALIDATION_FAILED')).toBe('platform.errors.policy.VALIDATION_FAILED');
    expect(errorKey('policy', 'CONFLICT')).toBe('errors.CONFLICT');
    expect(errorKey('budget', 'PERMISSION_DENIED')).toBe('errors.PERMISSION_DENIED');
  });

  it('joins only the ids that apply', () => {
    expect(describedBy('a', false, 'b', null, undefined)).toBe('a b');
    expect(describedBy(false, null)).toBeNull();
  });

  it('compares policies by content', () => {
    const policy: ToolPolicy = { network_mode: 'disabled', allowlist: ['a.com'], denied_paths: [], denied_commands: [], escalation_default: 'auto_deny' };
    expect(samePolicy(policy, structuredClone(policy))).toBe(true);
    expect(samePolicy(policy, { ...policy, allowlist: [] })).toBe(false);
  });
});
