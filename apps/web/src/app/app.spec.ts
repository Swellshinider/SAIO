import { TestBed } from '@angular/core/testing';
import { RouteReuseStrategy, Router, provideRouter, withComponentInputBinding, withRouterConfig } from '@angular/router';
import { ProjectRouteReuse, routes } from './app.routes';
import { App } from './app';
import { provideMockApi, root, text, until } from '../testing/page';
import { provideTestTransloco } from '../testing/transloco';

function setup() {
  TestBed.configureTestingModule({
    imports: [App],
    providers: [
      provideRouter(routes, withComponentInputBinding(), withRouterConfig({ paramsInheritanceStrategy: 'always' })),
      { provide: RouteReuseStrategy, useClass: ProjectRouteReuse },
      provideTestTransloco(),
      provideMockApi('solo'),
    ],
  });
  const fixture = TestBed.createComponent(App);
  fixture.detectChanges();
  return { fixture, router: TestBed.inject(Router) };
}

afterEach(() => {
  sessionStorage.clear();
  localStorage.clear();
});

describe('App shell', () => {
  it('opens the launcher and agrees which links appear inside a project', async () => {
    const { fixture, router } = setup();
    await router.navigateByUrl('/');
    await until(fixture, () => expect(text(fixture)).toContain('Side project'));
    const links = () => [...root(fixture).querySelectorAll('saio-sidebar nav a')].map((a) => a.getAttribute('href'));
    expect(links()).toEqual(['/projects']);
    expect(text(fixture)).toContain('Simulation mode.');
    await router.navigateByUrl('/projects/p-solo');
    await until(fixture, () => expect(text(fixture)).toContain('C:/Projects/side-project'));
    expect(links()).toEqual(['/projects', '/projects/p-solo/tasks', '/projects/p-solo/workflows', '/projects/p-solo/settings']);
    await router.navigateByUrl('/projects/p-beacon/tasks');
    await until(fixture, () => expect(text(fixture)).toContain('Improve the checkout flow'));
    expect(links()).toContain('/projects/p-beacon/workflows');
    expect(text(fixture)).not.toContain('C:/Projects/side-project');
  });

  it('rejects missing projects and cross-project run links', async () => {
    const { fixture, router } = setup();
    await router.navigateByUrl('/projects/p-beacon/workflows/r-s1');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).toBeTruthy());
    await router.navigateByUrl('/projects/missing/settings');
    await until(fixture, () => expect(text(fixture)).toContain('Could not open this project.'));
  });
});
