import { TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { provideMockApi, text, until } from '../../../../testing/page';
import { provideTestTransloco } from '../../../../testing/transloco';
import { ProjectDetail } from './project-detail';

it('loads the repository for the current workspace and reports unknown projects', async () => {
  TestBed.configureTestingModule({
    imports: [ProjectDetail],
    providers: [provideRouter([]), provideTestTransloco(), provideMockApi('solo')],
  });
  const fixture = TestBed.createComponent(ProjectDetail);
  fixture.componentRef.setInput('projectId', 'p-solo');
  await until(fixture, () => expect(text(fixture)).toContain('C:/Projects/side-project'));
  fixture.componentRef.setInput('projectId', 'unknown');
  await until(fixture, () => expect(text(fixture)).toContain('Could not open this project.'));
  expect(text(fixture)).not.toContain('C:/Projects/side-project');
});
