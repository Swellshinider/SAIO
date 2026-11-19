import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideRouter } from '@angular/router';
import { vi } from 'vitest';
import { SaioApi, ScenarioId } from '../../core/saio-api';
import { provideTestTransloco } from '../../../testing/transloco';
import { button, provideMockApi, root, text, until } from '../../../testing/page';
import { Team } from './team';

function setup(scenario: ScenarioId, tab?: string): ComponentFixture<Team> {
  TestBed.configureTestingModule({
    imports: [Team],
    providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi(scenario)],
  });
  const fixture = TestBed.createComponent(Team);
  if (tab) fixture.componentRef.setInput('tab', tab);
  fixture.detectChanges();
  return fixture;
}

const rows = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll<HTMLElement>('tbody tr')];
const row = (f: ComponentFixture<unknown>, name: string) => rows(f).find((r) => r.textContent?.includes(name))!;
const dialog = (f: ComponentFixture<unknown>) => root(f).querySelector<HTMLElement>('[role="dialog"]');
const byLabel = (f: ComponentFixture<unknown>, label: string) => root(f).querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)!;
const tabNames = (f: ComponentFixture<unknown>) => [...root(f).querySelectorAll('[role="tab"]')].map((t) => t.textContent?.trim());

function type(f: ComponentFixture<unknown>, selector: string, value: string): void {
  const input = root(f).querySelector<HTMLInputElement>(selector)!;
  input.value = value;
  input.dispatchEvent(new Event('input'));
  f.detectChanges();
}

function choose(f: ComponentFixture<unknown>, selector: string, value: string): void {
  const select = root(f).querySelector<HTMLSelectElement>(selector)!;
  select.value = value;
  select.dispatchEvent(new Event('change'));
  f.detectChanges();
}

async function ready(f: ComponentFixture<unknown>): Promise<void> {
  await until(f, () => expect(rows(f).length).toBeGreaterThan(0));
}

afterEach(() => sessionStorage.clear());

describe('Team page', () => {
  it('shows the loading state while data is pending', async () => {
    const fixture = setup('loading');
    await until(fixture, () => expect(text(fixture)).toContain('Loading…'));
    expect(rows(fixture).length).toBe(0);
  });

  it('shows a coded error with a way to retry', async () => {
    const fixture = setup('error');
    await until(fixture, () => expect(root(fixture).querySelector('[role="alert"]')).not.toBeNull());
    expect(text(fixture)).toContain('The team could not be loaded');
    expect(text(fixture)).toContain('Reference: sim-');
    expect(button(fixture, 'Try again')).toBeTruthy();
  });

  it('lists members with emails and explains why a row is locked', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    expect(text(fixture)).toContain('Everything on this page is simulated local mock data');
    expect(tabNames(fixture)).toEqual(['Members 6', 'Invitations 3', 'Account']);
    expect(rows(fixture).length).toBe(6);
    expect(row(fixture, 'Dana Developer').textContent).toContain('u-senior@example.test');
    expect(row(fixture, 'Olivia Owner').textContent).toContain('3');

    // An Admin never acts on an Owner, and nobody acts on themselves.
    const owner = row(fixture, 'Olivia Owner');
    expect(owner.querySelector('button')?.getAttribute('aria-disabled')).toBe('true');
    expect(owner.querySelector('[role="tooltip"]')?.textContent).toContain('Only an Owner can change an Owner.');
    expect(row(fixture, 'Adam Admin').textContent).toContain('you');
    expect(row(fixture, 'Adam Admin').querySelector('[role="tooltip"]')?.textContent).toContain('You cannot change your own role');
    expect(row(fixture, 'Dana Developer').querySelector('[role="tooltip"]')).toBeNull();
  });

  it('gives a Viewer a read-only view without emails, actions or invitations', async () => {
    const fixture = setup('team-viewer');
    await ready(fixture);
    expect(text(fixture)).toContain('Read-only view');
    expect(tabNames(fixture)).toEqual(['Members 6', 'Account']);
    expect(text(fixture)).not.toContain('u-senior@example.test');
    expect(root(fixture).querySelector('tbody button')).toBeNull();
    expect(button(fixture, 'Invite member')).toBeUndefined();
    expect(root(fixture).querySelector('thead')?.textContent).not.toContain('Email');
  });

  it('filters by role and by name or email', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    choose(fixture, 'select', 'developer');
    expect(rows(fixture).map((r) => r.querySelector('th')?.textContent?.trim())).toEqual(
      expect.arrayContaining([expect.stringContaining('Dana Developer'), expect.stringContaining('Jun Developer')]),
    );
    expect(rows(fixture).length).toBe(2);
    expect(text(fixture)).toContain('2 of 6 members');

    type(fixture, '#team-search', 'u-junior@');
    expect(rows(fixture).length).toBe(1);
    type(fixture, '#team-search', 'nobody');
    expect(rows(fixture).length).toBe(0);
    expect(text(fixture)).toContain('No members match these filters.');
  });

  it('opens a row menu with the keyboard and closes it with Escape', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    byLabel(fixture, 'Actions for Dana Developer').click();
    fixture.detectChanges();
    const menu = root(fixture).querySelector('[role="menu"]')!;
    expect([...menu.querySelectorAll('[role="menuitem"]')].map((i) => i.textContent?.trim())).toEqual([
      'Change role',
      'Remove from organization',
    ]);
    menu.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    fixture.detectChanges();
    expect(root(fixture).querySelector('[role="menu"]')).toBeNull();
  });

  it('changes a role and says so', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    byLabel(fixture, 'Actions for Victor Viewer').click();
    fixture.detectChanges();
    button(fixture, 'Change role').click();
    fixture.detectChanges();
    expect(dialog(fixture)?.textContent).toContain('Victor Viewer is currently Viewer.');
    // An Admin cannot grant Owner.
    expect([...dialog(fixture)!.querySelectorAll('option')].map((o) => o.value)).toEqual(['admin', 'developer', 'reviewer', 'viewer']);

    choose(fixture, '#team-new-role', 'reviewer');
    button(fixture, 'Save role').click();
    await until(fixture, () => expect(dialog(fixture)).toBeNull());
    await until(fixture, () => expect(row(fixture, 'Victor Viewer').textContent).toContain('Reviewer'));
    expect(text(fixture)).toContain('Victor Viewer is now Reviewer.');
    expect(text(fixture)).toContain('Simulated. Only local mock data changed');
  });

  it('removes a member after confirmation', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    byLabel(fixture, 'Actions for Jun Developer').click();
    fixture.detectChanges();
    button(fixture, 'Remove from organization').click();
    fixture.detectChanges();
    expect(dialog(fixture)?.textContent).toContain('would lose access to 2 projects in Acme Engineering');

    button(fixture, 'Cancel').click();
    fixture.detectChanges();
    expect(dialog(fixture)).toBeNull();
    expect(rows(fixture).length).toBe(6);

    byLabel(fixture, 'Actions for Jun Developer').click();
    fixture.detectChanges();
    button(fixture, 'Remove from organization').click();
    fixture.detectChanges();
    button(fixture, 'Remove from organization').click();
    await until(fixture, () => expect(text(fixture)).toContain('Jun Developer was removed from the organization.'));
    await until(fixture, () => expect(rows(fixture).length).toBe(5));
  });

  it('validates an invitation before sending it, then creates it', async () => {
    const fixture = setup('team-admin');
    await ready(fixture);
    button(fixture, 'Invite member').click();
    fixture.detectChanges();
    // An Admin cannot invite an Owner.
    expect([...dialog(fixture)!.querySelectorAll('select option')].map((o) => (o as HTMLOptionElement).value)).not.toContain('owner');
    expect(dialog(fixture)?.textContent).toContain('Owner is not offered because only an Owner can grant it.');

    const submit = () => {
      button(fixture, 'Create invitation').click();
      fixture.detectChanges();
    };
    submit();
    expect(dialog(fixture)?.textContent).toContain('Enter an email address.');
    type(fixture, '#team-invite-email', 'not-an-email');
    expect(dialog(fixture)?.textContent).not.toContain('Enter a valid email address');
    submit();
    expect(dialog(fixture)?.textContent).toContain('Enter a valid email address');
    type(fixture, '#team-invite-email', 'U-VIEWER@example.test');
    submit();
    expect(dialog(fixture)?.textContent).toContain('already a member');
    type(fixture, '#team-invite-email', 'grace@example.test');
    submit();
    expect(dialog(fixture)?.textContent).toContain('already has a pending invitation');

    type(fixture, '#team-invite-email', 'new@example.test');
    choose(fixture, '#team-invite-role', 'reviewer');
    submit();
    await until(fixture, () => expect(dialog(fixture)).toBeNull());
    expect(text(fixture)).toContain('Invitation created for new@example.test as Reviewer. No email was sent.');
    await until(fixture, () => expect(text(fixture)).toContain('Invitations 4'));
  });

  it('lists invitations, flags the ones about to expire and revokes one', async () => {
    const fixture = setup('team-admin', 'invitations');
    await ready(fixture);
    expect(rows(fixture).length).toBe(3);
    expect(row(fixture, 'grace@example.test').textContent).toContain('in 6 days');
    expect(row(fixture, 'grace@example.test').textContent).not.toContain('Expires soon');
    expect(row(fixture, 'lee@partner.example').textContent).toContain('Expires soon');
    expect(row(fixture, 'sam.ops@example.test').textContent).toContain('Adam Admin');

    byLabel(fixture, 'Revoke the invitation for grace@example.test').click();
    await until(fixture, () => expect(rows(fixture).length).toBe(2));
    expect(text(fixture)).toContain('The invitation for grace@example.test was revoked.');
  });

  it('invites teammates from a solo workspace and never lets the only Owner leave', async () => {
    const fixture = setup('solo');
    await ready(fixture);
    expect(text(fixture)).toContain('Invite teammates when you are ready.');
    expect(rows(fixture).length).toBe(1);
    expect(row(fixture, 'Sam Solo').querySelector('[role="tooltip"]')?.textContent).toContain('The last Owner cannot be demoted or removed.');

    fixture.componentRef.setInput('tab', 'invitations');
    await until(fixture, () => expect(text(fixture)).toContain('No pending invitations'));
    expect(rows(fixture).length).toBe(0);
  });

  it('shows the account with project roles and whether the person can approve', async () => {
    const fixture = setup('team-developer-approver', 'account');
    await until(fixture, () => expect(rows(fixture).length).toBeGreaterThan(0));
    const email = root(fixture).querySelector<HTMLInputElement>('#team-email')!;
    expect(email.value).toBe('u-senior@example.test');
    expect(email.readOnly).toBe(true);
    expect(text(fixture)).toContain('Developer');
    expect(row(fixture, 'Atlas API').textContent).toContain('Yes');
    expect(row(fixture, 'Beacon Web').textContent).toContain('No');
    expect(text(fixture)).toContain('An Owner or Admin changes your approval switch');
  });

  it('saves a new display name and refuses a blank one', async () => {
    const fixture = setup('team-developer', 'account');
    await until(fixture, () => expect(root(fixture).querySelector('#team-name')).not.toBeNull());
    expect(root(fixture).querySelector<HTMLInputElement>('#team-name')!.value).toBe('Jun Developer');

    type(fixture, '#team-name', '   ');
    button(fixture, 'Save display name').click();
    fixture.detectChanges();
    expect(text(fixture)).toContain('Enter a display name.');

    type(fixture, '#team-name', 'Jun D.');
    expect(text(fixture)).not.toContain('Enter a display name.');
    button(fixture, 'Save display name').click();
    await until(fixture, () => expect(text(fixture)).toContain('Your display name is now “Jun D.”.'));
    expect(root(fixture).querySelector<HTMLInputElement>('#team-name')!.value).toBe('Jun D.');
  });

  it('locks the revoke button of an Owner invitation for an Admin, as the backend refuses it', async () => {
    TestBed.configureTestingModule({
      imports: [Team],
      providers: [provideRouter([{ path: '**', children: [] }]), provideTestTransloco(), provideMockApi('team-admin')],
    });
    const api = TestBed.inject(SaioApi);
    const [first] = await api.listInvitations();
    vi.spyOn(api, 'listInvitations').mockResolvedValue([{ ...first, role: 'owner' }]);
    const fixture = TestBed.createComponent(Team);
    fixture.componentRef.setInput('tab', 'invitations');
    fixture.detectChanges();
    await ready(fixture);
    const revoke = byLabel(fixture, `Revoke the invitation for ${first.email}`);
    expect(revoke.disabled).toBe(true);
    expect(revoke.getAttribute('title')).toBe('Only an Owner can change an Owner.');
  });
});
