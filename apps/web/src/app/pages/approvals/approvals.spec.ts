import { ComponentFixture, TestBed } from '@angular/core/testing';
import { MockSaioApi } from '../../core/mock/mock-saio-api';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { Approvals } from './approvals';

async function setup(scenario: ScenarioId): Promise<ComponentFixture<Approvals>> {
  sessionStorage.setItem('saio.mock.scenario', scenario);
  TestBed.configureTestingModule({
    imports: [Approvals],
    providers: [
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
  const fixture = TestBed.createComponent(Approvals);
  fixture.detectChanges();
  return fixture;
}

const root = (f: ComponentFixture<unknown>) => f.nativeElement as HTMLElement;
const text = (f: ComponentFixture<unknown>) => root(f).textContent ?? '';

async function until(fixture: ComponentFixture<unknown>, check: () => void): Promise<void> {
  await vi.waitFor(() => {
    fixture.detectChanges();
    check();
  });
}

function button(fixture: ComponentFixture<unknown>, label: string, index = 0): HTMLButtonElement {
  const matches = [...root(fixture).querySelectorAll('button')].filter((b) =>
    b.textContent?.includes(label),
  );
  return matches[index];
}

afterEach(() => sessionStorage.clear());

describe('Approvals page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = await setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(root(fixture).querySelector('article')).toBeNull();
  });

  it('shows the empty state', async () => {
    const fixture = await setup('empty');
    await until(fixture, () => expect(text(fixture)).toContain('Nothing to approve'));
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = await setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('Something went wrong');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('lists pending approvals first, with the simulation notice', async () => {
    const fixture = await setup('solo');
    await until(fixture, () => expect(root(fixture).querySelectorAll('article').length).toBe(3));
    expect(text(fixture)).toContain('Pending decisions: 3');
    expect(text(fixture)).toContain('Workflow runs waiting: 2');
    expect(text(fixture)).toContain('Decisions on this page are simulated');
    expect(button(fixture, 'Approve once').disabled).toBe(false);
  });

  it('approves once and labels the result as a simulation', async () => {
    const fixture = await setup('solo');
    await until(fixture, () => expect(button(fixture, 'Approve once')).toBeTruthy());
    button(fixture, 'Approve once').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated approval'));
    expect(text(fixture)).toContain('Pending decisions: 2');
    expect(text(fixture)).toContain('Decided by you');
  });

  it('denies with a reason', async () => {
    const fixture = await setup('solo');
    await until(fixture, () => expect(button(fixture, 'Deny')).toBeTruthy());
    button(fixture, 'Deny').click();
    fixture.detectChanges();
    const textarea = root(fixture).querySelector('textarea') as HTMLTextAreaElement;
    textarea.value = 'Too risky';
    textarea.dispatchEvent(new Event('input'));
    button(fixture, 'Confirm denial').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated denial'));
    expect(text(fixture)).toContain('Reason: Too risky');
  });

  it('disables decisions for a role without approval authority and says why', async () => {
    const fixture = await setup('team-viewer');
    await until(fixture, () => expect(root(fixture).querySelector('article')).not.toBeNull());
    expect(button(fixture, 'Approve once').disabled).toBe(true);
    expect(button(fixture, 'Deny').disabled).toBe(true);
    expect(text(fixture)).toContain('The backend enforces this');
  });

  it('gates a Developer per project using the approval switch', async () => {
    const fixture = await setup('team-developer-approver');
    await until(fixture, () => expect(root(fixture).querySelector('article')).not.toBeNull());
    const cards = [...root(fixture).querySelectorAll('article')];
    const state = (project: string) =>
      cards
        .filter((c) => c.textContent?.includes(project) && c.querySelector('button'))
        .map((c) => (c.querySelector('button') as HTMLButtonElement).disabled);
    // In Atlas only the gate of the run this Developer started (the JWT library) stays disabled.
    expect(state('Atlas API').filter((disabled) => disabled)).toHaveLength(1);
    expect(state('Beacon Web').every((disabled) => disabled)).toBe(true);
  });

  it('keeps a Developer from approving a gate in a run they started, but lets them deny it', async () => {
    const fixture = await setup('team-developer-approver');
    await until(fixture, () => expect(root(fixture).querySelector('article')).not.toBeNull());
    const own = [...root(fixture).querySelectorAll('article')].find((c) => c.textContent?.includes('JWT library'))!;
    const buttonOf = (label: string) => [...own.querySelectorAll('button')].find((b) => b.textContent?.includes(label))!;
    expect(buttonOf('Approve once').disabled).toBe(true);
    expect(buttonOf('Deny').disabled).toBe(false);
    expect(own.textContent).toContain('You started this run');
  });

  it('lets an Owner or Admin approve a run they started', async () => {
    const fixture = await setup('solo');
    await until(fixture, () => expect(root(fixture).querySelector('article')).not.toBeNull());
    expect(button(fixture, 'Approve once').disabled).toBe(false);
    expect(text(fixture)).not.toContain('You started this run');
  });

  it('offers "Approve for scope" only on pending persistent requests, enabled for someone who can manage the project', async () => {
    const fixture = await setup('team-admin');
    await until(fixture, () => expect(root(fixture).querySelector('article')).not.toBeNull());
    const cards = [...root(fixture).querySelectorAll('article')];
    const scopeButtons = (card: Element) => [...card.querySelectorAll('button')].filter((b) => b.textContent?.includes('Approve for scope'));
    for (const card of cards) {
      const persistent = card.textContent?.includes('(persistent)') && card.querySelector('.badge--pending') !== null;
      expect(scopeButtons(card).length, card.textContent ?? '').toBe(persistent ? 1 : 0);
    }
    expect(cards.filter((c) => scopeButtons(c).length > 0).length).toBeGreaterThan(0);
    expect(button(fixture, 'Approve for scope').disabled).toBe(false);

    button(fixture, 'Approve for scope').click();
    await until(fixture, () => expect(text(fixture)).toContain('Simulated approval'));
    const api = TestBed.inject(SaioApi);
    expect((await api.listApprovals()).filter((a) => a.granted_persistence === 'persistent').length).toBe(1);
  });

  it('disables "Approve for scope" without project.manage, even for a Reviewer or approving Developer', async () => {
    for (const scenario of ['team-reviewer', 'team-developer-approver'] as const) {
      const fixture = await setup(scenario);
      await until(fixture, () => expect(button(fixture, 'Approve for scope')).toBeTruthy());
      expect(button(fixture, 'Approve for scope').disabled, scenario).toBe(true);
      expect(button(fixture, 'Approve once').disabled, scenario).toBe(false);
      TestBed.resetTestingModule();
    }
  });

  it('shows the backend error when a decision is refused', async () => {
    const fixture = await setup('team-admin');
    await until(fixture, () => expect(button(fixture, 'Approve once')).toBeTruthy());
    const api = TestBed.inject(SaioApi);
    const firstId = 'ap-1';
    // Someone else decides first; the UI still shows the stale pending card.
    await api.approve(firstId);
    const card = root(fixture).querySelectorAll('article')[0];
    expect(card.textContent).toContain('Run a schema migration');
    (card.querySelector('button') as HTMLButtonElement).click();
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('This item changed in the meantime');
  });
});
