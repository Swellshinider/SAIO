import { WorkflowDefinitionInput } from '../models';

// CONTRACT STUB. Task `flow-engine` replaces the body. Types and constants are fixed.
// Geometry is in world pixels, before the view zoom, like `pages/workflows/diagram-layout.ts`.

/** Same horizontal rhythm as the workflow diagram. `INST_H` is the height of one expanded instance card. */
export const FLOW_L = { W: 248, H: 120, GX: 64, GY: 28, PAD: 32, LABEL: 36, INST_H: 72, INST_GAP: 8 } as const;

export interface FlowBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface FlowLayoutInstance extends FlowBox {
  /** Zero-based; the UI shows `index + 1` of `count`. */
  index: number;
  count: number;
}

export interface FlowLayoutNode {
  id: string;
  /** Column: the longest forward dependency path ending at the node. */
  stage: number;
  /** The node card. Taller when the node is expanded. */
  box: FlowBox;
  /** Instance cards, only for an expanded node with `spawn.max_instances > 1`. Empty otherwise. */
  instances: FlowLayoutInstance[];
}

export interface FlowLayoutEdge {
  from: string;
  to: string;
  rework: boolean;
  /** `max_loops` for a rework edge, `null` for a forward edge. */
  max_loops: number | null;
  /** Cubic curve. A rework edge is a curved back edge routed around the nodes. */
  path: string;
  /** Arrow head polygon points touching the target. */
  arrow: string;
  /** Where the "Rework up to N" label goes, `null` for a forward edge. */
  label: { x: number; y: number } | null;
}

export interface FlowLayoutStage {
  index: number;
  x: number;
  w: number;
}

export interface FlowLayout {
  nodes: FlowLayoutNode[];
  edges: FlowLayoutEdge[];
  stages: FlowLayoutStage[];
  width: number;
  height: number;
}

/**
 * Stage layout for a flow. Nodes keep the array order inside a stage. A stage is centred on a
 * common axis; an expanded node grows to fit its instance cards and its stage reflows without
 * overlap. Reuse the stage algorithm of `layoutDiagram` (map `FlowNode` to its `depends_on`).
 * Unknown dependency ids are ignored. An empty flow gives width and height of `2 * PAD`.
 */
export function layoutFlow(
  flow: Pick<WorkflowDefinitionInput, 'nodes' | 'rework_edges'>,
  expanded: ReadonlySet<string> = new Set(),
): FlowLayout {
  void flow;
  void expanded;
  return { nodes: [], edges: [], stages: [], width: FLOW_L.PAD * 2, height: FLOW_L.PAD * 2 };
}
