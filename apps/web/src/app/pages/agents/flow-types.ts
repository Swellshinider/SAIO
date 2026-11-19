import { FlowNodeKind } from '../../core/models';

/** What the person is doing with the flow. Not the flow's own `mode` setting. */
export type CanvasMode = 'view' | 'edit' | 'simulate';

/** A step the person can add: a control step, or an agent running `profileId`. */
export interface PaletteItem {
  kind: FlowNodeKind;
  profileId: string | null;
}

/** A forward or rework edge, by the ids of its ends. */
export interface EdgeRef {
  from: string;
  to: string;
  rework: boolean;
}

/** The kinds that are not agents, in palette order. */
export const CONTROL_KINDS: readonly FlowNodeKind[] = [
  'human_approval',
  'test_pipeline',
  'orchestrator_decision',
  'integration',
  'source_control',
  'dynamic_fanout',
  'join',
];

export const KIND_ICONS: Record<FlowNodeKind, string> = {
  agent: 'agent',
  human_approval: 'person',
  test_pipeline: 'test',
  orchestrator_decision: 'decision',
  integration: 'merge',
  source_control: 'pr',
  dynamic_fanout: 'fanout',
  join: 'join',
};
