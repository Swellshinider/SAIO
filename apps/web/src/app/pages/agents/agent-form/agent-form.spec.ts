import { vi } from 'vitest';
import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { SaioApi, ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { AgentForm } from './agent-form';

function setup(
  scenario: ScenarioId,
  inputs: { id?: string; from?: string } = {},
  prepare?: (api: SaioApi) => void,
): ComponentFixture<AgentForm> {
  TestBed.configureTestingModule({
    imports: [AgentForm],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  prepare?.(TestBed.inject(SaioApi));
  const fixture = TestBed.createComponent(AgentForm);
  fixture.componentRef.setInput('projectId', 'p-solo');
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  fixture.detectChanges();
  return fixture;
}

const field = <T extends HTMLElement>(f: ComponentFixture<unknown>, id: string) => root(f).querySelector(`#agent-${id}`) as T;

function type(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('input'));
}

function choose(el: HTMLSelectElement, value: string): void {
  el.value = value;
  el.dispatchEvent(new Event('change'));
}

afterEach(() => sessionStorage.clear());

describe('Agent form', () => {
  it('requires a name, a model and an output schema before creating', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'Create agent')).toBeTruthy());
    expect(text(fixture)).toContain('Simulation');
    button(fixture, 'Create agent').click();
    await until(fixture, () => expect(root(fixture).querySelector('#agent-name-error')?.getAttribute('role')).toBe('alert'));
    expect(field(fixture, 'name').getAttribute('aria-invalid')).toBe('true');
    expect(root(fixture).querySelector('#agent-model-error')).not.toBeNull();
    expect(root(fixture).querySelector('#agent-schema-error')).not.toBeNull();
    expect(TestBed.inject(Router).url).toBe('/');
  });

  it('creates the profile, announces the simulation and opens it', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'Create agent')).toBeTruthy());
    type(field(fixture, 'name'), '  Release notes  ');
    type(field(fixture, 'model'), 'claude-sonnet');
    type(field(fixture, 'schema'), 'NotesReport.v1');
    button(fixture, 'Create agent').click();

    await until(fixture, () => expect(TestBed.inject(Router).url).toMatch(/^\/projects\/p-solo\/settings\/agents\/release-notes-/));
    const created = (await TestBed.inject(SaioApi).listAgentProfiles('p-solo')).find((p) => p.name === 'Release notes');
    expect(created).toMatchObject({ version: 1, enabled: true });
    expect(created?.limits.max_instances).toBe(1);
    await until(fixture, () =>
      expect(document.querySelector('.cdk-live-announcer-element')?.textContent).toContain('Simulated agent creation'),
    );
  });

  it('offers the enabled provider connections and starts a new profile on the first one', async () => {
    const fixture = setup('solo', {}, (api) => void api.updateProvider('p-solo', 'anthropic', { enabled: false }));
    const select = () => field<HTMLSelectElement>(fixture, 'provider');
    const options = () => [...select().options].map((o) => o.value);
    await until(fixture, () => expect(options()).toEqual(['OpenAI API', 'Codex (subscription)', 'Claude Code (subscription)']));
    expect(select().value).toBe('OpenAI API');
  });

  it('keeps the provider of the profile being edited even when its connection is disabled', async () => {
    const fixture = setup('solo', { id: 'worker-legacy' }, (api) => void api.updateProvider('p-solo', 'openai', { enabled: false }));
    await until(fixture, () => expect(field<HTMLSelectElement>(fixture, 'provider')?.value).toBe('OpenAI API'));
  });

  it('cannot be saved without a provider, and says so, when no connection is enabled', async () => {
    const fixture = setup('solo', {}, (api) => vi.spyOn(api, 'listProviders').mockResolvedValue([]));
    await until(fixture, () => expect(button(fixture, 'Create agent')).toBeTruthy());
    type(field(fixture, 'name'), 'Release notes');
    type(field(fixture, 'model'), 'claude-sonnet');
    type(field(fixture, 'schema'), 'NotesReport.v1');
    button(fixture, 'Create agent').click();
    await until(fixture, () => expect(root(fixture).querySelector('#agent-provider-error')?.getAttribute('role')).toBe('alert'));
    expect(text(fixture)).toContain('Choose a provider');
    expect(TestBed.inject(Router).url).toBe('/');
  });

  it('prefills a duplicate from another profile with a copy name', async () => {
    const fixture = setup('solo', { from: 'worker-impl' });
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'name')?.value).toBe('Worker (copy)'));
    expect(field<HTMLInputElement>(fixture, 'model').value).toBe('claude-opus');
    expect(field<HTMLInputElement>(fixture, 'instances').value).toBe('4');
    expect(text(fixture)).toContain('Duplicate agent');
  });

  it('edits a profile and creates a new version', async () => {
    const fixture = setup('solo', { id: 'worker-impl' });
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'name')?.value).toBe('Worker'));
    expect(text(fixture)).toContain('Saving creates a new version');
    type(field(fixture, 'description'), 'Implements one plan node.');
    button(fixture, 'Save as new version').click();
    await until(fixture, () => expect(TestBed.inject(Router).url).toBe('/projects/p-solo/settings/agents/worker-impl'));
    const saved = await TestBed.inject(SaioApi).getAgentProfile('p-solo', 'worker-impl');
    expect(saved).toMatchObject({ version: 8, description: 'Implements one plan node.' });
  });

  it('locks write permissions for read-only roles', async () => {
    const fixture = setup('solo', { id: 'planner-structured' });
    await until(fixture, () => expect(field<HTMLInputElement>(fixture, 'name')?.value).toBe('Planner'));
    expect(text(fixture)).toContain('This role is read-only by default');
    const boxes = [...root(fixture).querySelectorAll<HTMLInputElement>('.checks input')];
    const locked = boxes.filter((b) => b.disabled).length;
    expect(locked).toBe(4);
    // Switching to a worker role unlocks them.
    choose(field(fixture, 'role'), 'worker');
    await until(fixture, () => expect([...root(fixture).querySelectorAll<HTMLInputElement>('.checks input')].some((b) => b.disabled)).toBe(false));
  });

  it('needs a name for a custom role', async () => {
    const fixture = setup('solo');
    await until(fixture, () => expect(button(fixture, 'Create agent')).toBeTruthy());
    choose(field(fixture, 'role'), 'custom');
    await until(fixture, () => expect(field(fixture, 'custom-role')).not.toBeNull());
    button(fixture, 'Create agent').click();
    await until(fixture, () => expect(root(fixture).querySelector('#agent-custom-role-error')).not.toBeNull());
  });

  it('says so when the profile to edit does not exist', async () => {
    const fixture = setup('solo', { id: 'nope' });
    await until(fixture, () => expect(text(fixture)).toContain('This agent was not found'));
  });

  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(button(fixture, 'Create agent')).toBeUndefined();
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });
});
