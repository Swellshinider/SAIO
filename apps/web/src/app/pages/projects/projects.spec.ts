import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { provideMockApi, root, text, until } from '../../../testing/page';
import { provideTestTransloco } from '../../../testing/transloco';
import { Projects } from './projects';

it('lists separate Git paths and supplies the selected source to each copy action', async () => {
  TestBed.configureTestingModule({
    imports: [Projects],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi('solo')],
  });
  const fixture = TestBed.createComponent(Projects);
  await until(fixture, () => expect(text(fixture)).toContain('C:/Projects/side-project'));
  expect(text(fixture)).toContain('C:/Projects/beacon');
  expect([...root(fixture).querySelectorAll('a')].map((a) => a.getAttribute('href'))).toEqual(expect.arrayContaining([
    '/projects/p-solo/tasks', '/projects/p-beacon/tasks', '/projects/new?from=p-beacon',
  ]));
});
