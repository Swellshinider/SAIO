import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { ProviderDetail } from './provider-detail';

function setup(scenario: ScenarioId, id: string): ComponentFixture<ProviderDetail> {
  TestBed.configureTestingModule({
    imports: [ProviderDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(ProviderDetail);
  fixture.componentRef.setInput('projectId', 'p-solo');
  fixture.componentRef.setInput('id', id);
  fixture.detectChanges();
  return fixture;
}

const ready = (f: ComponentFixture<unknown>) => until(f, () => expect(root(f).querySelector('h2')).not.toBeNull());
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
    const fixture = setup('solo', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('Connection not found'));
    const closed = vi.fn();
    fixture.componentInstance.closed.subscribe(closed);
    button(fixture, 'Close').click();
    expect(closed).toHaveBeenCalled();
  });

  it('shows an API connection with its diagnostics and the project agents using it', async () => {
    const fixture = setup('solo', 'openai');
    await ready(fixture);
    expect(root(fixture).querySelector('h2')?.textContent).toContain('OpenAI API');
    expect(text(fixture)).toContain('provider API transmission');
    expect(text(fixture)).toContain('Status and auth reference');
    expect(checks(fixture)).toEqual([
      expect.stringContaining('Not applicable'),
      expect.stringContaining('Pass'),
      expect.stringContaining('Pass'),
      expect.stringContaining('Pass'),
    ]);

    expect(root(fixture).querySelector('input[type="password"]')).toBeNull();
    expect(root(fixture).querySelector('a.chip[href="/projects/p-solo/settings/agents/orchestrator-core"]')).not.toBeNull();
    expect(text(fixture)).toContain('Used by 3 agent profiles');
  });

  it('shows a failing check as a failure and a native client without any token field', async () => {
    const fixture = setup('solo', 'codex');
    await ready(fixture);
    expect(checks(fixture)).toEqual([
      expect.stringContaining('Pass'),
      expect.stringContaining('Fail'),
      expect.stringContaining('Not checked'),
      expect.stringContaining('Not checked'),
    ]);
    expect(root(fixture).querySelector('input[type="password"]')).toBeNull();
    expect(text(fixture)).toContain('SAIO never extracts tokens from native clients.');
    expect(text(fixture)).toContain('Install the Codex (subscription) client');
    expect(text(fixture)).toContain('native client transmission');
    expect(text(fixture)).toContain('No agent profile uses this connection yet.');
  });

  it('tests the connection, announces the result and tells the list to reload', async () => {
    const fixture = setup('solo', 'anthropic');
    await ready(fixture);
    const changed = vi.fn();
    fixture.componentInstance.changed.subscribe(changed);

    button(fixture, 'Test connection').click();
    await until(fixture, () => expect(text(fixture)).toContain('Test finished for Anthropic API: Rate limited'));
    expect(text(fixture)).toContain('No provider was called');
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it('disables and re-enables the connection only in the active project', async () => {
    const fixture = setup('solo', 'openai');
    await ready(fixture);
    expect(toggle(fixture).getAttribute('aria-checked')).toBe('true');

    toggle(fixture).click();
    await until(fixture, () => expect(toggle(fixture).getAttribute('aria-checked')).toBe('false'));
    expect(text(fixture)).toContain('OpenAI API is disabled');
    expect(text(fixture)).toContain('cannot use this connection until it is enabled again');
    expect((await TestBed.inject(SaioApi).getProvider('p-beacon', 'openai')).enabled).toBe(true);

    toggle(fixture).click();
    await until(fixture, () => expect(toggle(fixture).getAttribute('aria-checked')).toBe('true'));
  });

});
