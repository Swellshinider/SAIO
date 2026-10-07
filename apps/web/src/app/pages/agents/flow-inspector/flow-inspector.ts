import { Component, computed, input, output, signal } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { FlowIssue } from '../../../core/flow/flow-validation';
import {
  AgentProfile,
  FAILURE_ACTIONS,
  FLOW_MODES,
  FailureAction,
  FlowMode,
  FlowNode,
  FlowSettings,
  ORG_CONCURRENCY_CAP,
  READ_ONLY_ROLES,
  Role,
  SPAWN_POLICIES,
  SpawnPolicy,
  WorkflowDefinitionInput,
} from '../../../core/models';
import { instanceLetter, isMultiplied, permissionSummary, profileOf } from '../agents-util';
import { EdgeRef } from '../flow-types';

type Tab = 'node' | 'flow';

/** The confirmation a person types to let a read-only role write. */
export const OVERRIDE_WORD = 'OVERRIDE';

const APPROVER_ROLES: readonly Role[] = ['owner', 'admin', 'reviewer', 'developer'];

const lines = (text: string): string[] =>
  text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);

/** Edits the selected step and the flow's own settings. It reports changes; the page applies them to the flow. */
@Component({
  selector: 'saio-flow-inspector',
  imports: [TranslocoPipe],
  templateUrl: './flow-inspector.html',
  styleUrl: './flow-inspector.scss',
})
export class FlowInspector {
  readonly flow = input.required<WorkflowDefinitionInput>();
  readonly profiles = input.required<AgentProfile[]>();
  readonly selectedId = input<string | null>(null);
  readonly issues = input<FlowIssue[]>([]);

  readonly patchNode = output<{ id: string; patch: Partial<Omit<FlowNode, 'id'>> }>();
  readonly patchFlow = output<Partial<WorkflowDefinitionInput>>();
  readonly connectNodes = output<{ from: string; to: string; rework: boolean }>();
  readonly disconnect = output<EdgeRef>();
  readonly insertOn = output<EdgeRef>();
  readonly move = output<{ id: string; direction: -1 | 1 }>();
  readonly removeNode = output<string>();
  readonly setReworkLoops = output<{ from: string; to: string; max_loops: number }>();

  protected readonly tab = signal<Tab>('node');
  protected readonly confirmText = signal('');
  protected readonly connectTarget = signal('');

  protected readonly policies = SPAWN_POLICIES;
  protected readonly failureActions = FAILURE_ACTIONS;
  protected readonly modes = FLOW_MODES;
  protected readonly approverRoles = APPROVER_ROLES;
  protected readonly orgCap = ORG_CONCURRENCY_CAP;
  protected readonly overrideWord = OVERRIDE_WORD;
  protected readonly letter = instanceLetter;

  protected readonly node = computed(() => this.flow().nodes.find((n) => n.id === this.selectedId()) ?? null);
  protected readonly profile = computed(() => {
    const node = this.node();
    return node ? profileOf(node, this.profiles()) : null;
  });
  protected readonly nodeIssues = computed(() => this.issues().filter((i) => i.node_id === this.selectedId()));
  protected readonly flowIssues = computed(() => this.issues().filter((i) => i.node_id === null));

  protected readonly readOnlyRole = computed(() => {
    const role = this.profile()?.role;
    return !!role && READ_ONLY_ROLES.includes(role);
  });
  protected readonly isWorker = computed(() => this.profile()?.role === 'worker');
  protected readonly summary = computed(() => {
    const profile = this.profile();
    return profile ? permissionSummary(profile.permissions) : null;
  });

  protected readonly spawnPreview = computed(() => {
    const node = this.node();
    return node ? Array.from({ length: node.spawn.max_instances }, (_, i) => instanceLetter(i)) : [];
  });
  protected readonly multiplied = computed(() => {
    const node = this.node();
    return !!node && isMultiplied(node);
  });

  protected readonly incoming = computed(() => this.node()?.depends_on ?? []);
  protected readonly outgoing = computed(() => {
    const id = this.selectedId();
    return this.flow().nodes.filter((n) => n.depends_on.includes(id ?? '')).map((n) => n.id);
  });
  protected readonly rework = computed(() => {
    const id = this.selectedId();
    return this.flow().rework_edges.filter((e) => e.from === id || e.to === id);
  });
  protected readonly connectOptions = computed(() => this.flow().nodes.filter((n) => n.id !== this.selectedId()));

  protected readonly canOverride = computed(() => this.confirmText().trim() === OVERRIDE_WORD);

  protected num(event: Event, fallback: number): number {
    const value = Number((event.target as HTMLInputElement).value);
    return Number.isFinite(value) ? value : fallback;
  }

  protected text(event: Event): string {
    return (event.target as HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement).value;
  }

  // ---- node ----

  protected setProfile(node: FlowNode, profileId: string): void {
    const profile = this.profiles().find((p) => p.id === profileId);
    if (!profile) return;
    const max = Math.min(node.spawn.max_instances, profile.limits.max_instances);
    this.patchNode.emit({
      id: node.id,
      patch: {
        profile_id: profileId,
        write_override: false,
        spawn: { ...node.spawn, max_instances: max, min_instances: Math.min(node.spawn.min_instances, max), concurrency_cap: Math.min(node.spawn.concurrency_cap, max) },
      },
    });
  }

  protected setPolicy(node: FlowNode, policy: SpawnPolicy): void {
    this.patchNode.emit({ id: node.id, patch: { spawn: { ...node.spawn, policy } } });
  }

  protected setSpawn(node: FlowNode, key: 'min_instances' | 'max_instances' | 'concurrency_cap', value: number): void {
    const next = { ...node.spawn, [key]: Math.max(1, Math.round(value)) };
    // Keep the three numbers consistent: min <= max, and the cap follows the maximum when it was equal to it.
    if (key === 'max_instances') {
      if (next.min_instances > next.max_instances) next.min_instances = next.max_instances;
      if (node.spawn.concurrency_cap === node.spawn.max_instances) next.concurrency_cap = next.max_instances;
    }
    if (key === 'min_instances' && next.min_instances > next.max_instances) next.max_instances = next.min_instances;
    this.patchNode.emit({ id: node.id, patch: { spawn: next } });
  }

  protected step(node: FlowNode, key: 'min_instances' | 'max_instances', delta: number): void {
    this.setSpawn(node, key, node.spawn[key] + delta);
  }

  protected setTimeout(node: FlowNode, seconds: number): void {
    this.patchNode.emit({ id: node.id, patch: { timeout_seconds: Math.max(1, Math.round(seconds)) } });
  }

  protected setFailure(node: FlowNode, action: FailureAction): void {
    this.patchNode.emit({
      id: node.id,
      patch: { on_failure: { action, max_retries: action === 'retry' ? Math.max(1, node.on_failure.max_retries) : 0 } },
    });
  }

  protected setRetries(node: FlowNode, retries: number): void {
    this.patchNode.emit({ id: node.id, patch: { on_failure: { ...node.on_failure, max_retries: Math.max(1, Math.round(retries)) } } });
  }

  protected setApproval(node: FlowNode, value: boolean): void {
    this.patchNode.emit({ id: node.id, patch: { approval_required: value } });
  }

  protected confirmOverride(node: FlowNode): void {
    if (!this.canOverride()) return;
    this.confirmText.set('');
    this.patchNode.emit({ id: node.id, patch: { write_override: true } });
  }

  protected revokeOverride(node: FlowNode): void {
    this.patchNode.emit({ id: node.id, patch: { write_override: false } });
  }

  protected toggleApprover(node: FlowNode, role: Role, on: boolean): void {
    const current = node.config.approvers ?? [];
    const approvers = on ? [...new Set([...current, role])] : current.filter((r) => r !== role);
    this.patchNode.emit({ id: node.id, patch: { config: { ...node.config, approvers } } });
  }

  protected setExpiry(node: FlowNode, hours: number): void {
    this.patchNode.emit({ id: node.id, patch: { config: { ...node.config, expiry_hours: Math.max(1, Math.round(hours)) } } });
  }

  protected setCommands(node: FlowNode, text: string): void {
    this.patchNode.emit({ id: node.id, patch: { config: { ...node.config, commands: lines(text) } } });
  }

  protected setOptions(node: FlowNode, text: string): void {
    this.patchNode.emit({ id: node.id, patch: { config: { ...node.config, options: lines(text) } } });
  }

  protected addConnection(node: FlowNode, rework: boolean): void {
    const target = this.connectTarget();
    if (!target) return;
    // A forward edge goes from the node to the target; a rework edge goes back to an earlier node.
    this.connectNodes.emit({ from: node.id, to: target, rework });
  }

  // ---- flow ----

  protected patchSettings(settings: FlowSettings, patch: Partial<FlowSettings>): void {
    this.patchFlow.emit({ settings: { ...settings, ...patch } });
  }

  protected setMode(settings: FlowSettings, mode: FlowMode): void {
    this.patchSettings(settings, { mode });
  }
}
