import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { ProviderDetail } from './provider-detail';

function setup(scenario: ScenarioId, id: string): ComponentFixture<ProviderDetail> {
  TestBed.configureTestingModule({
    imports: [ProviderDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(ProviderDetail);
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

const ready = (f: ComponentFixture<unknown>) => until(f, () => expect(root(f).querySelector('h2')).not.toBeNull());
const secretInput = (f: ComponentFixture<unknown>) => root(f).querySelector('#provider-secret-ref') as HTMLInputElement;
const toggle = (f: ComponentFixture<unknown>) => root(f).querySelector('[role="switch"]') as HTMLButtonElement;
const checks = (f: ComponentFixture<unknown>) =>
  [...root(f).querySelectorAll('.check')].map((c) => c.textContent?.replace(/\s+/g, ' ').trim());

afterEach(() => sessionStorage.clear());

describe('Provider detail', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading', 'openai');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error', 'openai');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found for an unknown connection, with a way to close', async () => {
    const fixture = setup('team-admin', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('Connection not found'));
    const closed = vi.fn();
    fixture.componentInstance.closed.subscribe(closed);
    button(fixture, 'Close').click();
    expect(closed).toHaveBeenCalled();
  });

  it('shows an API connection with its diagnostics, a write-only secret field and the agents using it', async () => {
    const fixture = setup('team-admin', 'openai');
    await ready(fixture);
    expect(root(fixture).querySelector('h2')?.textContent).toContain('OpenAI API');
    expect(text(fixture)).toContain('Simulation. No provider is called from this panel');
    expect(checks(fixture)).toEqual([
      expect.stringContaining('Not applicable'),
      expect.stringContaining('Pass'),
      expect.stringContaining('Pass'),
      expect.stringContaining('Pass'),
    ]);

    expect(text(fixture)).toContain('secret://providers/openai/default');
    expect(secretInput(fixture).type).toBe('password');
    expect(secretInput(fixture).value).toBe('');
    expect(root(fixture).querySelector('a.chip[href="/agents/orchestrator-core"]')).not.toBeNull();
    expect(text(fixture)).toContain('Used by 3 agent profiles');
  });

  it('shows a failing check as a failure and a native client without any token field', async () => {
    const fixture = setup('team-admin', 'codex');
    await ready(fixture);
    expect(checks(fixture)).toEqual([
      expect.stringContaining('Pass'),
      expect.stringContaining('Fail'),
      expect.stringContaining('Not checked'),
      expect.stringContaining('Not checked'),
    ]);
    expect(secretInput(fixture)).toBeNull();
    expect(root(fixture).querySelector('input[type="password"]')).toBeNull();
    expect(text(fixture)).toContain('SAIO never extracts tokens from native clients.');
    expect(text(fixture)).toContain('Install the Codex (subscription) client');
    expect(text(fixture)).toContain('No agent profile uses this connection yet.');
  });

  it('tests the connection, announces the result and tells the list to reload', async () => {
    const fixture = setup('team-admin', 'anthropic');
    await ready(fixture);
    const changed = vi.fn();
    fixture.componentInstance.changed.subscribe(changed);

    button(fixture, 'Test connection').click();
    await until(fixture, () => expect(text(fixture)).toContain('Test finished for Anthropic API: Rate limited'));
    expect(text(fixture)).toContain('No provider was called');
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it('disables and re-enables the connection', async () => {
    const fixture = setup('team-admin', 'openai');
    await ready(fixture);
    expect(toggle(fixture).getAttribute('aria-checked')).toBe('true');

    toggle(fixture).click();
    await until(fixture, () => expect(toggle(fixture).getAttribute('aria-checked')).toBe('false'));
    expect(text(fixture)).toContain('OpenAI API is disabled');
    expect(text(fixture)).toContain('cannot use this connection until it is enabled again');

    toggle(fixture).click();
    await until(fixture, () => expect(toggle(fixture).getAttribute('aria-checked')).toBe('true'));
  });

  describe('secret reference', () => {
    const submit = (f: ComponentFixture<unknown>, value: string) => {
      secretInput(f).value = value;
      root(f).querySelector('form')!.dispatchEvent(new Event('submit'));
    };

    it('asks for a value and refuses something that looks like a key, without calling the API', async () => {
      const fixture = setup('team-admin', 'openai');
      await ready(fixture);

      submit(fixture, '  ');
      await until(fixture, () => expect(text(fixture)).toContain('Enter a secret reference.'));
      expect(secretInput(fixture).getAttribute('aria-invalid')).toBe('true');

      submit(fixture, 'sk-live-123');
      await until(fixture, () => expect(text(fixture)).toContain('not a key'));
      expect(text(fixture)).toContain('secret://providers/openai/default');
    });

    it('rotates the reference and empties the field', async () => {
      const fixture = setup('team-admin', 'openai');
      await ready(fixture);

      submit(fixture, 'secret://providers/openai/rotated');
      await until(fixture, () => expect(text(fixture)).toContain('secret://providers/openai/rotated'));
      expect(text(fixture)).toContain('The secret reference for OpenAI API was changed');
      expect(secretInput(fixture).value).toBe('');
    });
  });

  it('keeps every action disabled and says why for a role that cannot manage providers', async () => {
    const fixture = setup('team-viewer', 'openai');
    await ready(fixture);
    expect(text(fixture)).toContain('Restricted: Only Owners and Admins can manage providers.');
    expect(button(fixture, 'Test connection').disabled).toBe(true);
    expect(toggle(fixture).disabled).toBe(true);
    expect(secretInput(fixture).disabled).toBe(true);
    expect(button(fixture, 'Rotate secret reference').disabled).toBe(true);
  });
});
