import { TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { RouterTestingHarness } from '@angular/router/testing';
import { routes } from './app.routes';
import { App } from './app';
import { AREAS } from './core/areas';
import { MockSaioApi } from './core/mock/mock-saio-api';
import { SaioApi } from './core/saio-api';
import { LanguageService } from './core/language';
import { provideTestTransloco } from '../testing/transloco';

async function setup() {
  sessionStorage.setItem('saio.mock.scenario', 'team-admin');
  TestBed.configureTestingModule({
    imports: [App],
    providers: [
      provideRouter(routes),
      provideTestTransloco(),
      {
        provide: SaioApi,
        useFactory: () => {
          const api = new MockSaioApi();
          api.latencyMs = 0;
          return api;
        },
      },
    ],
  });
  const fixture = TestBed.createComponent(App);
  fixture.detectChanges();
  await TestBed.inject(Router).navigateByUrl('/dashboard');
  return fixture;
}

const textOf = (f: { nativeElement: unknown }) => (f.nativeElement as HTMLElement).textContent ?? '';

afterEach(() => {
  sessionStorage.clear();
  localStorage.clear();
});

describe('App shell', () => {
  it('always shows the simulation indicator and who is acting', async () => {
    const fixture = await setup();
    await vi.waitFor(() => {
      fixture.detectChanges();
      expect(textOf(fixture)).toContain('Simulation mode.');
      expect(textOf(fixture)).toContain('Signed in as Adam Admin (Admin)');
    });
    expect(textOf(fixture)).toContain('Nothing here calls a backend');
  });

  it('shows the active scenario and language in the selects', async () => {
    const fixture = await setup();
    await vi.waitFor(() => {
      fixture.detectChanges();
      const root = fixture.nativeElement as HTMLElement;
      expect((root.querySelector('#scenario-select') as HTMLSelectElement).value).toBe('team-admin');
      expect((root.querySelector('#language-select') as HTMLSelectElement).value).toBe('en');
    });
  });

  it('links every area of the frontend', async () => {
    const fixture = await setup();
    fixture.detectChanges();
    const links = [...(fixture.nativeElement as HTMLElement).querySelectorAll('nav a')];
    expect(links.map((a) => a.getAttribute('href'))).toEqual(AREAS.map((a) => `/${a.path}`));
  });

  it('renders a page for every area', async () => {
    await setup();
    const harness = await RouterTestingHarness.create();
    for (const { path } of AREAS) {
      const component = await harness.navigateByUrl(`/${path}`);
      expect(component, path).toBeTruthy();
    }
  });

  it('switches language and keeps the choice', async () => {
    const fixture = await setup();
    await vi.waitFor(() => {
      fixture.detectChanges();
      expect(textOf(fixture)).toContain('Simulation mode.');
    });
    TestBed.inject(LanguageService).use('pt-BR');
    await vi.waitFor(() => {
      fixture.detectChanges();
      expect(textOf(fixture)).not.toContain('Simulation mode.');
    });
    expect(document.documentElement.lang).toBe('pt-BR');
    expect(localStorage.getItem('saio.language')).toBe('pt-BR');
  });
});
