import { LiveAnnouncer } from '@angular/cdk/a11y';
import { Component, DestroyRef, ElementRef, ResourceStatus, computed, effect, inject, input, resource, signal, untracked } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { AbstractControl, FormControl, FormGroup, ReactiveFormsModule, ValidationErrors } from '@angular/forms';
import { Router, RouterLink } from '@angular/router';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import {
  AgentProfile,
  AgentProfileInput,
  ApiError,
  POLICY_NETWORK_MODES,
  PolicyNetworkMode,
  READ_ONLY_ROLES,
  SECRETS_MODES,
  STANDARD_AGENT_ROLES,
  SecretsMode,
  asApiError,
} from '../../../core/models';
import { SaioApi } from '../../../core/saio-api';

type ViewState = 'loading' | 'error' | 'notFound' | 'ready';

/** Resource statuses that hold a value (a reload keeps showing the previous one). */
const LOADED: readonly ResourceStatus[] = ['resolved', 'reloading', 'local'];

/** Marks the "custom role" choice of the role select. */
const CUSTOM = 'custom';

const required = (control: AbstractControl): ValidationErrors | null => (String(control.value).trim() ? null : { required: true });
const positiveInteger = (control: AbstractControl): ValidationErrors | null =>
  Number.isInteger(control.value) && control.value >= 1 ? null : { positive: true };

const lines = (text: string): string[] =>
  text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);

/** Create, duplicate (`?from=<id>`) or edit (`:id/edit`) an agent profile. */
@Component({
  selector: 'saio-agent-form',
  imports: [ReactiveFormsModule, RouterLink, TranslocoPipe],
  templateUrl: './agent-form.html',
  styleUrl: './agent-form.scss',
})
export class AgentForm {
  readonly projectId = input.required<string>();

  /** Bound from the `:id` route parameter. Absent when creating. */
  readonly id = input<string>();
  /** Bound from the `from` query parameter. Prefills a new profile from an existing one. */
  readonly from = input<string>();

  private readonly api = inject(SaioApi);
  private readonly destroyRef = inject(DestroyRef);
  private readonly announcer = inject(LiveAnnouncer);
  private readonly transloco = inject(TranslocoService);
  private readonly router = inject(Router);
  private readonly host = inject<ElementRef<HTMLElement>>(ElementRef);

  protected readonly simulated = this.api.simulation !== null;
  protected readonly editing = computed(() => this.id() !== undefined);

  protected readonly roles = [...STANDARD_AGENT_ROLES, CUSTOM];
  protected readonly custom = CUSTOM;
  protected readonly networkModes = POLICY_NETWORK_MODES;
  protected readonly secretsModes = SECRETS_MODES;

  private readonly source = resource({
    params: () => ({ projectId: this.projectId(), id: this.id() ?? this.from() }),
    loader: ({ params }) => (params.id === undefined ? Promise.resolve(null) : this.api.getAgentProfile(params.projectId, params.id)),
  });
  private readonly providerList = resource({ params: () => this.projectId(), loader: ({ params }) => this.api.listProviders(params) });
  private readonly sources = [this.source, this.providerList];

  /** Enabled connections, plus the one the profile already uses so editing never blanks it. */
  protected readonly providers = computed(() => {
    const names = (this.providerList.hasValue() ? this.providerList.value() : []).filter((p) => p.enabled).map((p) => p.name);
    const current = this.source.hasValue() ? this.source.value()?.model_policy.provider : undefined;
    return current && !names.includes(current) ? [...names, current] : names;
  });

  protected readonly loadError = computed(() => {
    const failed = this.sources.find((s) => s.status() === 'error');
    return failed ? asApiError(failed.error()) : null;
  });

  protected readonly state = computed<ViewState>(() => {
    if (this.sources.some((s) => s.status() === 'error')) {
      return this.loadError()?.code === 'NOT_FOUND' ? 'notFound' : 'error';
    }
    return this.sources.every((s) => LOADED.includes(s.status())) ? 'ready' : 'loading';
  });

  protected readonly form = new FormGroup({
    name: new FormControl('', { nonNullable: true, validators: [required] }),
    description: new FormControl('', { nonNullable: true }),
    role: new FormControl('worker', { nonNullable: true }),
    customRole: new FormControl('', { nonNullable: true }),
    provider: new FormControl('', { nonNullable: true, validators: [required] }),
    model: new FormControl('', { nonNullable: true, validators: [required] }),
    fallbacks: new FormControl('', { nonNullable: true }),
    preset: new FormControl('', { nonNullable: true }),
    instructions: new FormControl('', { nonNullable: true }),
    fsRead: new FormControl(true, { nonNullable: true }),
    fsWrite: new FormControl(false, { nonNullable: true }),
    fsDelete: new FormControl(false, { nonNullable: true }),
    paths: new FormControl('', { nonNullable: true }),
    shell: new FormControl(false, { nonNullable: true }),
    gitRead: new FormControl(true, { nonNullable: true }),
    gitCommit: new FormControl(false, { nonNullable: true }),
    gitPush: new FormControl(false, { nonNullable: true }),
    network: new FormControl<PolicyNetworkMode>('disabled', { nonNullable: true }),
    secrets: new FormControl<SecretsMode>('none', { nonNullable: true }),
    maxTurns: new FormControl(50, { nonNullable: true, validators: [positiveInteger] }),
    maxRuntime: new FormControl(1800, { nonNullable: true, validators: [positiveInteger] }),
    maxToolCalls: new FormControl(200, { nonNullable: true, validators: [positiveInteger] }),
    maxInstances: new FormControl(1, { nonNullable: true, validators: [positiveInteger] }),
    outputSchema: new FormControl('', { nonNullable: true, validators: [required] }),
  });

  protected readonly submitted = signal(false);
  protected readonly saving = signal(false);
  protected readonly actionError = signal<ApiError | null>(null);

  // `touched` is not a signal; listening to the controls' events keeps the errors in step.
  private readonly events = toSignal(this.form.events);
  private readonly role = computed(() => {
    this.events();
    const { role, customRole } = this.form.getRawValue();
    return role === CUSTOM ? customRole.trim() : role;
  });
  /** Planner, explorer and reviewer cannot write, delete, commit or push. */
  protected readonly readOnlyRole = computed(() => READ_ONLY_ROLES.includes(this.role()));
  protected readonly isCustomRole = computed(() => {
    this.events();
    return this.form.controls.role.value === CUSTOM;
  });

  constructor() {
    // Fill the form once, from the profile being edited or duplicated.
    effect(() => {
      this.projectId();
      this.id();
      this.from();
      this.submitted.set(false);
      this.actionError.set(null);
      if (this.source.hasValue()) {
        const profile = this.source.value();
        untracked(() => {
          if (profile) this.fill(profile);
          else this.form.reset({ provider: this.providers()[0] ?? '' });
        });
      }
    });

    // A new profile starts on the first enabled connection.
    effect(() => {
      const [first] = this.providers();
      if (first && !this.editing() && !this.from()) {
        untracked(() => {
          if (!this.form.controls.provider.value) this.form.controls.provider.setValue(first);
        });
      }
    });

    effect(() => {
      const readOnly = this.readOnlyRole();
      untracked(() => {
        const { fsWrite, fsDelete, gitCommit, gitPush } = this.form.controls;
        for (const control of [fsWrite, fsDelete, gitCommit, gitPush]) {
          if (readOnly) control.setValue(false, { emitEvent: false });
          if (readOnly) control.disable({ emitEvent: false });
          else control.enable({ emitEvent: false });
        }
      });
    });
  }

  private fill(profile: AgentProfile): void {
    const duplicating = !this.editing();
    const standard = STANDARD_AGENT_ROLES.includes(profile.role);
    const { permissions: p, limits: l } = profile;
    this.form.reset(
      {
        name: duplicating ? this.transloco.translate('agents.form.copyName', { name: profile.name }) : profile.name,
        description: profile.description,
        role: standard ? profile.role : CUSTOM,
        customRole: standard ? '' : profile.role,
        provider: profile.model_policy.provider,
        model: profile.model_policy.model,
        fallbacks: profile.model_policy.fallbacks.join(', '),
        preset: profile.instructions.preset,
        instructions: profile.instructions.custom ?? '',
        fsRead: p.filesystem.read,
        fsWrite: p.filesystem.write,
        fsDelete: p.filesystem.delete,
        paths: p.filesystem.allowed_paths.join('\n'),
        shell: p.shell.execute,
        gitRead: p.git.read,
        gitCommit: p.git.commit,
        gitPush: p.git.push,
        network: p.network.mode,
        secrets: p.secrets.mode,
        maxTurns: l.max_turns,
        maxRuntime: l.max_runtime_seconds,
        maxToolCalls: l.max_tool_calls,
        maxInstances: l.max_instances,
        outputSchema: profile.output_schema,
      },
      { emitEvent: true },
    );
  }

  protected retry(): void {
    this.sources.filter((s) => s.status() === 'error').forEach((s) => s.reload());
  }

  /** The control is invalid and the person has touched it or tried to save. */
  protected invalid(name: string): boolean {
    this.events();
    const control = this.form.get(name);
    return !!control && control.invalid && (control.touched || this.submitted());
  }

  protected customRoleInvalid(): boolean {
    this.events();
    return this.isCustomRole() && !this.form.controls.customRole.value.trim() && (this.form.controls.customRole.touched || this.submitted());
  }

  private toInput(): AgentProfileInput {
    const v = this.form.getRawValue();
    return {
      name: v.name.trim(),
      description: v.description.trim(),
      role: this.role(),
      model_policy: {
        strategy: 'user_fixed',
        provider: v.provider,
        model: v.model.trim(),
        fallbacks: v.fallbacks.split(',').map((f) => f.trim()).filter(Boolean),
      },
      instructions: { preset: v.preset.trim() || this.role(), custom: v.instructions.trim() || null },
      permissions: {
        filesystem: { read: v.fsRead, write: v.fsWrite, delete: v.fsDelete, allowed_paths: lines(v.paths) },
        shell: { execute: v.shell },
        git: { read: v.gitRead, commit: v.gitCommit, push: v.gitPush },
        network: { mode: v.network },
        secrets: { mode: v.secrets },
      },
      limits: {
        max_turns: v.maxTurns,
        max_runtime_seconds: v.maxRuntime,
        max_tool_calls: v.maxToolCalls,
        max_instances: v.maxInstances,
      },
      output_schema: v.outputSchema.trim(),
    };
  }

  protected async save(): Promise<void> {
    if (this.saving()) return;
    this.submitted.set(true);
    if (this.form.invalid || !this.role()) {
      const first = this.host.nativeElement.querySelector<HTMLElement>('[aria-invalid="true"], .ng-invalid');
      first?.focus();
      return;
    }
    const projectId = this.projectId();
    const id = this.id();
    this.saving.set(true);
    this.actionError.set(null);
    try {
      const input = this.toInput();
      const saved = id
        ? await this.api.updateAgentProfile(projectId, id, input)
        : await this.api.createAgentProfile(projectId, input);
      if (this.destroyRef.destroyed || projectId !== this.projectId() || id !== this.id()) return;
      if (this.simulated) {
        this.announcer.announce(this.transloco.translate(`agents.simulated.${this.editing() ? 'save' : 'create'}`));
      }
      await this.router.navigate(['/projects', projectId, 'settings', 'agents', saved.id]);
    } catch (error) {
      if (this.destroyRef.destroyed || projectId !== this.projectId() || id !== this.id()) return;
      this.actionError.set(asApiError(error) ?? { code: 'INTERNAL_ERROR', correlation_id: '-', retryable: false });
    } finally {
      this.saving.set(false);
    }
  }
}
