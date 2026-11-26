import { ComponentFixture, TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { ScenarioId } from '../../../core/saio-api';
import { provideTestTransloco } from '../../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../../testing/page';
import { ArtifactDetail } from './artifact-detail';

const PLAN_V2 = 'art-ar-r-s4-plan-implementation_plan.v1-v2';
const PLAN_V1 = 'art-ar-r-s4-plan-implementation_plan.v1-v1';
const TRIAGE = 'art-ar-r-s4-triage-triage_report.v1-v1';
const INTEGRATION = 'art-ar-r-s4-integrate-integration_report.v1-v1';
const RUN_PATH = ['/projects', 'p-solo', 'workflows', 'r-s4'];

function setup(
  scenario: ScenarioId,
  artifactId: string,
  inputs: { tab?: string; compare?: string; format?: string; projectId?: string; id?: string } = {},
): ComponentFixture<ArtifactDetail> {
  TestBed.configureTestingModule({
    imports: [ArtifactDetail],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(ArtifactDetail);
  fixture.componentRef.setInput('projectId', 'p-solo');
  fixture.componentRef.setInput('id', 'r-s4');
  fixture.componentRef.setInput('artifactId', artifactId);
  for (const [name, value] of Object.entries(inputs)) fixture.componentRef.setInput(name, value);
  fixture.detectChanges();
  return fixture;
}

const ready = (f: ComponentFixture<unknown>) => until(f, () => expect(root(f).querySelector('h1')).not.toBeNull());
const code = (f: ComponentFixture<unknown>) => root(f).querySelector('.code')?.textContent ?? '';
const tab = (f: ComponentFixture<unknown>, name: string) =>
  [...root(f).querySelectorAll<HTMLElement>('[role="tab"]')].find((t) => t.textContent?.includes(name)) as HTMLElement;

afterEach(() => sessionStorage.clear());

describe('Artifact detail', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading', PLAN_V2);
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error', PLAN_V2);
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('shows not found for an unknown artifact, with a way back', async () => {
    const fixture = setup('solo', 'nope');
    await until(fixture, () => expect(text(fixture)).toContain('This artifact could not be found'));
    expect(root(fixture).querySelector('a.saio-button')?.getAttribute('href')).toBe(RUN_PATH.join('/'));
  });

  it('rejects an artifact when the project or run in the URL does not own it', async () => {
    const fixture = setup('solo', PLAN_V2, { projectId: 'p-beacon' });
    await until(fixture, () => expect(text(fixture)).toContain('This artifact could not be found'));
    fixture.componentRef.setInput('projectId', 'p-solo');
    fixture.componentRef.setInput('id', 'r-s1');
    await until(fixture, () => expect(text(fixture)).toContain('This artifact could not be found'));
  });

  it('shows the header, the structured view and the provenance', async () => {
    const fixture = setup('solo', INTEGRATION);
    await ready(fixture);
    expect(root(fixture).querySelector('h1')?.textContent).toContain('integration_report.v1');
    expect(text(fixture)).toContain('Immutable once finalized');
    expect(text(fixture)).not.toContain('Finalized');
    expect(root(fixture).querySelector('.notice')).toBeNull();
    expect(code(fixture)).toContain('"schema": "integration_report.v1"');

    const provenance = root(fixture).querySelector('.prov')!.textContent!;
    expect(provenance).toContain('9f3c2ab41d07');
    expect(provenance).toContain('implementation_plan.v1 v2');
    expect(provenance).toContain('r-s4');
    expect(root(fixture).querySelector('.prov a.chip')?.getAttribute('href')).toBe(`${RUN_PATH.join('/')}/artifacts/${PLAN_V2}`);
  });

  it('says a first step has no sources and no commit', async () => {
    const fixture = setup('solo', TRIAGE);
    await ready(fixture);
    const provenance = root(fixture).querySelector('.prov')!.textContent!;
    expect(provenance).toContain('None. This is a first step of the run.');
    expect(provenance).toContain('none');
  });

  it('shows the Markdown source on the Markdown tab and moves between tabs with the keyboard', async () => {
    const fixture = setup('solo', PLAN_V2, { tab: 'markdown' });
    await ready(fixture);
    expect(tab(fixture, 'Markdown').getAttribute('aria-selected')).toBe('true');
    expect(code(fixture)).toContain('# Implementation plan');

    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    tab(fixture, 'Markdown').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' }));
    expect(navigate).toHaveBeenCalledWith([...RUN_PATH, 'artifacts', PLAN_V2], { queryParams: { tab: 'diff' }, queryParamsHandling: 'merge' });
  });

  it('lists the versions, newest first, and switches to another one', async () => {
    const fixture = setup('solo', PLAN_V2);
    await ready(fixture);
    const select = root(fixture).querySelector<HTMLSelectElement>('select')!;
    expect([...select.options].map((o) => o.textContent?.trim())).toEqual(['v2 (latest)', 'v1']);

    const navigate = vi.spyOn(TestBed.inject(Router), 'navigate');
    select.value = PLAN_V1;
    select.dispatchEvent(new Event('change'));
    expect(navigate).toHaveBeenCalledWith([...RUN_PATH, 'artifacts', PLAN_V1], { queryParams: { compare: null }, queryParamsHandling: 'merge' });
  });

  it('diffs a version against the previous one, with the added line marked', async () => {
    const fixture = setup('solo', PLAN_V2, { tab: 'diff' });
    await until(fixture, () => expect(root(fixture).querySelector('.dsum')).not.toBeNull());
    expect(root(fixture).querySelector('.dsum')?.textContent).toContain('v1 → v2');
    expect(root(fixture).querySelector('.dsum')?.textContent).toContain('+1 added');
    expect(root(fixture).querySelector('.dsum')?.textContent).toContain('−0 removed');

    const added = [...root(fixture).querySelectorAll('.dl--added')];
    expect(added.length).toBe(1);
    expect(added[0].textContent).toContain('Worker B: web table and hook');
    expect(added[0].textContent).toContain('Added:');
    expect(added[0].querySelector('.gut')?.textContent).toBe('+');
  });

  it('diffs the structured JSON when asked', async () => {
    const fixture = setup('solo', PLAN_V1, { tab: 'diff', format: 'structured' });
    await until(fixture, () => expect(root(fixture).querySelector('.dsum')).not.toBeNull());
    expect(root(fixture).querySelector('.dsum')?.textContent).toContain('v1 → v2');
    expect(root(fixture).querySelector('.dl--added')?.textContent).toContain('"Worker B: web table and hook"');
  });

  it('explains that a single version has nothing to compare', async () => {
    const fixture = setup('solo', TRIAGE, { tab: 'diff' });
    await ready(fixture);
    expect(text(fixture)).toContain('only one version');
    expect(root(fixture).querySelector('.dsum')).toBeNull();
  });

  it('exports the structured content as JSON and the Markdown view as a file', async () => {
    const fixture = setup('solo', PLAN_V2);
    await ready(fixture);
    const created: Blob[] = [];
    const urls = URL as unknown as { createObjectURL: (b: Blob) => string; revokeObjectURL: (u: string) => void };
    const original = { create: urls.createObjectURL, revoke: urls.revokeObjectURL };
    urls.createObjectURL = (blob) => (created.push(blob), 'blob:test');
    urls.revokeObjectURL = () => undefined;
    const names: string[] = [];
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) {
      names.push(this.download);
    });

    try {
      button(fixture, 'Export JSON').click();
      button(fixture, 'Export Markdown').click();
    } finally {
      urls.createObjectURL = original.create;
      urls.revokeObjectURL = original.revoke;
      click.mockRestore();
    }

    expect(names).toEqual(['implementation_plan.v1-v2.json', 'implementation_plan.v1-v2.md']);
    expect(JSON.parse(await created[0].text())['schema']).toBe('implementation_plan.v1');
    expect(await created[1].text()).toContain('# Implementation plan');
  });
});
