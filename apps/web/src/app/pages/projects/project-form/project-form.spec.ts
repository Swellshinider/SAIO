import { TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { provideMockApi, root, text, until } from '../../../../testing/page';
import { provideTestTransloco } from '../../../../testing/transloco';
import { SaioApi } from '../../../core/saio-api';
import { ProjectForm } from './project-form';

function setup(from?: string) {
  TestBed.configureTestingModule({
    imports: [ProjectForm],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi('solo')],
  });
  const fixture = TestBed.createComponent(ProjectForm);
  fixture.componentRef.setInput('from', from);
  fixture.detectChanges();
  return fixture;
}

it('starts with no import selections and automatically includes agents when selecting flows', async () => {
  const fixture = setup('p-solo');
  const submit = () => root(fixture).querySelector<HTMLButtonElement>('button[type="submit"]')!;
  await until(fixture, () => expect(text(fixture)).toContain('Import from Side project'));
  const [agents, flows] = Array.from(root(fixture).querySelectorAll<HTMLInputElement>('input[type="checkbox"]'));
  expect(agents.checked).toBe(false);
  expect(flows.checked).toBe(false);
  expect(submit().disabled).toBe(true);
  flows.click();
  fixture.detectChanges();
  expect(agents.checked).toBe(true);
  expect(agents.disabled).toBe(true);
  expect(submit().disabled).toBe(false);
});

it('creates and opens a project after the Git directory and name have been provided', async () => {
  const fixture = setup();
  const navigate = vi.spyOn(TestBed.inject(Router), 'navigate').mockResolvedValue(true);
  const form = root(fixture).querySelector('form')!;
  const submit = () => form.dispatchEvent(new Event('submit', { cancelable: true }));
  submit();
  await until(fixture, () => expect(text(fixture)).toContain('Enter a Git directory.'));
  for (const [selector, value] of [['#project-name', 'Notes'], ['#project-path', 'C:/Projects/notes']]) {
    const input = form.querySelector<HTMLInputElement>(selector)!;
    input.value = value;
    input.dispatchEvent(new Event('input'));
  }
  submit();
  await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith(['/projects', expect.any(String), 'tasks']));
  expect(await TestBed.inject(SaioApi).listProjects()).toEqual(expect.arrayContaining([
    expect.objectContaining({ name: 'Notes', repository_path: 'C:/Projects/notes' }),
  ]));
});

it('reports a missing import source without showing a submit control', async () => {
  const fixture = setup('missing');
  await until(fixture, () => expect(text(fixture)).toContain('Could not load the source project.'));
  expect(root(fixture).querySelector('button[type="submit"]')).toBeNull();
});
