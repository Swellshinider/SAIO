import { CdkTrapFocus, LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, Injector, ResourceStatus, afterNextRender, computed, inject, input, resource, signal } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { ApiError, Invitation, OrganizationMember, ROLES, Role, asApiError } from '../../core/models';
import { hasPermission } from '../../core/permissions';
import { SaioApi } from '../../core/saio-api';
import { formatDate } from '../providers/provider-view';
import { EMAIL, EXPIRES_SOON_DAYS, ICONS, ROLE_ICON, ROLE_TONE, daysLeft, initials } from './team-view';

type ViewState = 'loading' | 'error' | 'ready';
type Tab = 'members' | 'invitations' | 'account';
type Dialog = { kind: 'invite' } | { kind: 'role'; member: OrganizationMember } | { kind: 'remove'; member: OrganizationMember };
/** Why a row's actions are unavailable. Each is a translation key under `team.locks`. */
type Lock = 'ownerOnly' | 'lastOwner' | 'self';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

const INTERNAL_ERROR: ApiError = { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false };

@Component({
  selector: 'saio-team',
  imports: [CdkTrapFocus, RouterLink, TranslocoPipe],
  templateUrl: './team.html',
  styleUrl: './team.scss',
})
export class Team {
  /** Bound from the `tab` query parameter. */
  readonly tab = input<string | undefined>();

  private readonly api = inject(SaioApi);
  private readonly router = inject(Router);
  private readonly injector = inject(Injector);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly lang = toSignal(this.transloco.langChanges$);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly icons = ICONS;
  protected readonly roleIcon = ROLE_ICON;
  protected readonly roleTone = ROLE_TONE;
  protected readonly roles = ROLES;
  protected readonly expiresSoonDays = EXPIRES_SOON_DAYS;
  protected readonly initials = initials;
  protected readonly daysLeft = daysLeft;

  private readonly session = resource({ loader: () => this.api.getSession() });
  private readonly members = resource({ loader: () => this.api.listOrganizationMembers() });
  private readonly projects = resource({ loader: () => this.api.listProjects() });
  /** Only Owners and Admins may list invitations; for everyone else this resolves to none without asking. */
  private readonly invitations = resource({
    loader: async () => {
      const session = await this.api.getSession();
      return hasPermission(session, 'organization.manage') ? this.api.listInvitations() : [];
    },
  });
  private readonly sources = [this.session, this.members, this.projects, this.invitations];

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) return 'error';
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly me = computed(() => (this.session.hasValue() ? this.session.value().user : null));
  protected readonly organizationName = computed(() => (this.session.hasValue() ? this.session.value().organization.name : ''));

  // UI gating only. The backend decides who may manage the organization.
  protected readonly canManage = computed(
    () => this.session.hasValue() && hasPermission(this.session.value(), 'organization.manage'),
  );

  protected readonly memberList = computed<OrganizationMember[]>(() => (this.members.hasValue() ? this.members.value() : []));
  protected readonly invitationList = computed<Invitation[]>(() => (this.invitations.hasValue() ? this.invitations.value() : []));

  protected readonly tabs = computed<Tab[]>(() => (this.canManage() ? ['members', 'invitations', 'account'] : ['members', 'account']));
  protected readonly selectedTab = computed<Tab>(() => this.tabs().find((t) => t === this.tab()) ?? 'members');

  // Members
  protected readonly query = signal('');
  protected readonly roleFilter = signal<Role | ''>('');
  protected readonly menuFor = signal<string | null>(null);

  protected readonly rows = computed(() => {
    const q = this.query().trim().toLowerCase();
    return this.memberList().filter(
      (m) =>
        (!this.roleFilter() || m.role === this.roleFilter()) &&
        (!q || `${m.display_name} ${m.email ?? ''}`.toLowerCase().includes(q)),
    );
  });

  private readonly ownerCount = computed(() => this.memberList().filter((m) => m.role === 'owner').length);

  // Dialogs and feedback
  protected readonly dialog = signal<Dialog | null>(null);
  protected readonly busy = signal(false);
  protected readonly result = signal<string | null>(null);
  protected readonly actionError = signal<ApiError | null>(null);
  /** A translation key for a problem found before anything is sent. */
  protected readonly fieldError = signal<string | null>(null);

  protected readonly inviteEmail = signal('');
  protected readonly inviteRole = signal<Role>('developer');
  protected readonly newRole = signal<Role>('viewer');

  /** Only an Owner can grant Owner. */
  protected readonly assignableRoles = computed(() => ROLES.filter((r) => r !== 'owner' || this.me()?.role === 'owner'));

  // Account
  private readonly nameDraft = signal<string | null>(null);
  protected readonly name = computed(() => this.nameDraft() ?? this.me()?.display_name ?? '');
  protected readonly myMember = computed(() => this.memberList().find((m) => m.user_id === this.me()?.id) ?? null);

  protected readonly memberships = computed(() => {
    if (!this.session.hasValue() || !this.projects.hasValue()) return [];
    const session = this.session.value();
    const projects = this.projects.value();
    // Owners and Admins reach every project in their organization role; everyone else holds project roles.
    const held = this.canManage()
      ? projects.map((project) => ({ project, role: session.user.role }))
      : session.memberships.flatMap((m) => {
          const project = projects.find((p) => p.id === m.project_id);
          return project ? [{ project, role: m.role }] : [];
        });
    return held.map((h) => ({ ...h, canApprove: hasPermission(session, 'approval.grant', h.project.id) }));
  });

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  protected date(iso: string): string {
    return formatDate(this.lang(), iso);
  }

  protected lock(m: OrganizationMember): Lock | null {
    if (this.me()?.role === 'admin' && m.role === 'owner') return 'ownerOnly';
    if (m.role === 'owner' && this.ownerCount() === 1) return 'lastOwner';
    return m.user_id === this.me()?.id ? 'self' : null;
  }

  protected selectTab(tab: Tab): void {
    void this.router.navigate(['/team'], { queryParams: { tab: tab === 'members' ? null : tab }, queryParamsHandling: 'merge' });
  }

  /** Arrow keys, Home and End move between tabs, as the tabs pattern expects. */
  protected moveTab(event: KeyboardEvent): void {
    if (!['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const tabs = this.tabs();
    const at = tabs.indexOf(this.selectedTab());
    const to =
      event.key === 'Home' ? 0 : event.key === 'End' ? tabs.length - 1 : (at + (event.key === 'ArrowRight' ? 1 : tabs.length - 1)) % tabs.length;
    this.selectTab(tabs[to]);
    queueMicrotask(() => document.getElementById(`team-tab-${tabs[to]}`)?.focus());
  }

  // Row menu
  protected toggleMenu(userId: string): void {
    const open = this.menuFor() !== userId;
    this.menuFor.set(open ? userId : null);
    if (open) afterNextRender(() => document.querySelector<HTMLElement>(`#team-menu-${userId} [role="menuitem"]`)?.focus(), { injector: this.injector });
  }

  protected closeMenu(refocus: boolean): void {
    const id = this.menuFor();
    this.menuFor.set(null);
    if (refocus && id) this.focus(`team-actions-${id}`);
  }

  /** Closes the menu when focus leaves it. Moving to its own trigger is left to the trigger's click, which toggles. */
  protected menuFocusOut(event: FocusEvent): void {
    const next = event.relatedTarget as Element | null;
    if (!(event.currentTarget as Node).contains(next) && next?.id !== `team-actions-${this.menuFor()}`) this.menuFor.set(null);
  }

  protected menuKeys(event: KeyboardEvent): void {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const items = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="menuitem"]')];
    const at = items.indexOf(document.activeElement as HTMLElement);
    const to = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (at + (event.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
    items[to].focus();
  }

  // Dialogs
  protected openInvite(): void {
    this.inviteEmail.set('');
    this.inviteRole.set('developer');
    this.open({ kind: 'invite' });
  }

  protected openRole(member: OrganizationMember): void {
    this.newRole.set(member.role);
    this.open({ kind: 'role', member });
  }

  protected openRemove(member: OrganizationMember): void {
    this.open({ kind: 'remove', member });
  }

  private open(dialog: Dialog): void {
    this.menuFor.set(null);
    this.fieldError.set(null);
    this.actionError.set(null);
    this.result.set(null);
    this.dialog.set(dialog);
  }

  protected closeDialog(): void {
    const d = this.dialog();
    this.dialog.set(null);
    this.fieldError.set(null);
    this.actionError.set(null);
    // The row menu is gone, so focus goes to the row's action button; the trap restores it for every other dialog.
    if (d && d.kind !== 'invite') this.focus(`team-actions-${d.member.user_id}`);
  }

  protected async submitInvite(event: Event): Promise<void> {
    event.preventDefault();
    const email = this.inviteEmail().trim().toLowerCase();
    const problem = !email
      ? 'required'
      : !EMAIL.test(email)
        ? 'invalid'
        : this.memberList().some((m) => m.email?.toLowerCase() === email)
          ? 'member'
          : this.invitationList().some((i) => i.email === email)
            ? 'invited'
            : null;
    if (problem) {
      this.fieldError.set(`team.invite.errors.${problem}`);
      return;
    }
    const role = this.inviteRole();
    if (await this.commit(() => this.api.createInvitation({ email, role }), 'invited', { email, role: this.roleName(role) })) {
      this.dialog.set(null);
      this.selectTab('invitations');
      afterNextRender(() => this.focus('team-invite-button'), { injector: this.injector });
    }
  }

  protected async submitRole(event: Event, member: OrganizationMember): Promise<void> {
    event.preventDefault();
    const role = this.newRole();
    if (await this.commit(() => this.api.updateOrganizationMember(member.user_id, role), 'role', { name: member.display_name, role: this.roleName(role) })) {
      this.closeDialog();
    }
  }

  protected async submitRemove(event: Event, member: OrganizationMember): Promise<void> {
    event.preventDefault();
    if (await this.commit(() => this.api.removeOrganizationMember(member.user_id), 'removed', { name: member.display_name })) {
      this.dialog.set(null);
      afterNextRender(() => this.focus('team-search'), { injector: this.injector });
    }
  }

  protected async revoke(invitation: Invitation): Promise<void> {
    this.actionError.set(null);
    this.result.set(null);
    if (await this.commit(() => this.api.revokeInvitation(invitation.id), 'revoked', { email: invitation.email })) {
      afterNextRender(() => this.focus('team-invite-button'), { injector: this.injector });
    }
  }

  protected async saveName(event: Event): Promise<void> {
    event.preventDefault();
    const display_name = this.name().trim();
    if (!display_name) {
      this.fieldError.set('team.account.errors.required');
      return;
    }
    this.fieldError.set(null);
    this.result.set(null);
    this.actionError.set(null);
    if (await this.commit(() => this.api.updateAccount({ display_name }), 'name', { name: display_name })) this.nameDraft.set(null);
  }

  protected setName(value: string): void {
    this.nameDraft.set(value);
    if (value.trim()) this.fieldError.set(null);
  }

  /** Runs a change, then shows (and announces) what happened or why it failed. Returns whether it succeeded. */
  private async commit(call: () => Promise<unknown>, result: string, params: Record<string, string>): Promise<boolean> {
    if (this.busy()) return false;
    this.busy.set(true);
    this.actionError.set(null);
    try {
      await call();
      this.sources.forEach((s) => s.reload());
      const text = this.transloco.translate(`team.result.${result}`, params);
      this.result.set(text);
      this.announcer.announce(this.simulated ? `${text} ${this.transloco.translate('team.simulated')}` : text);
      return true;
    } catch (error) {
      const failure = asApiError(error) ?? INTERNAL_ERROR;
      this.actionError.set(failure);
      // The page is stale when someone else changed the same person or access was lost.
      if (failure.code === 'CONFLICT' || failure.code === 'NOT_FOUND') this.sources.forEach((s) => s.reload());
      return false;
    } finally {
      this.busy.set(false);
    }
  }

  private roleName(role: Role): string {
    return this.transloco.translate(`roles.${role}`);
  }

  private focus(id: string): void {
    document.getElementById(id)?.focus();
  }
}
