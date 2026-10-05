import { WorkflowNode, WorkflowNodeStatus } from '../../core/models';

/** Geometry of the workflow diagram, in world pixels (before the view zoom). */
export const L = { W: 232, H: 104, GX: 56, GY: 24, PAD: 32, LABEL: 36 } as const;

export interface PlacedNode {
  node: WorkflowNode;
  /** Column index: the longest dependency path that ends at the node. */
  stage: number;
  /** Top-left corner of the node card. */
  x: number;
  y: number;
}

export interface LayoutEdge {
  from: string;
  to: string;
  /** Status of the target node. It colours the edge. */
  status: WorkflowNodeStatus;
  /** Cubic curve from the right side of `from` to the left side of `to`. */
  path: string;
  /** Arrow head touching the left side of `to`. */
  arrow: string;
}

export interface DiagramLayout {
  nodes: PlacedNode[];
  /** Placed nodes per stage, in input order. */
  stages: PlacedNode[][];
  edges: LayoutEdge[];
  width: number;
  height: number;
}

/** Stage of every node: 0 without dependencies, else 1 + the deepest dependency. Unknown ids are ignored. */
export function stageOf(nodes: readonly WorkflowNode[]): Map<string, number> {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const stages = new Map<string, number>();
  const visiting = new Set<string>();
  const depth = (node: WorkflowNode): number => {
    const known = stages.get(node.id);
    if (known !== undefined) return known;
    // The backend rejects cycles. This guard only keeps a malformed input from recursing forever.
    if (visiting.has(node.id)) return 0;
    visiting.add(node.id);
    const parents = node.depends_on.flatMap((id) => byId.get(id) ?? []);
    const value = parents.length > 0 ? 1 + Math.max(...parents.map(depth)) : 0;
    visiting.delete(node.id);
    stages.set(node.id, value);
    return value;
  };
  nodes.forEach(depth);
  return stages;
}

/** Ids of the nodes that depend on each node. */
export function dependentsOf(nodes: readonly WorkflowNode[]): Map<string, string[]> {
  const result = new Map<string, string[]>(nodes.map((n) => [n.id, []]));
  for (const node of nodes) {
    for (const id of node.depends_on) result.get(id)?.push(node.id);
  }
  return result;
}

export function layoutDiagram(nodes: readonly WorkflowNode[]): DiagramLayout {
  const stageIndex = stageOf(nodes);
  const stages: PlacedNode[][] = [];
  const placed: PlacedNode[] = nodes.map((node) => {
    const placement: PlacedNode = { node, stage: stageIndex.get(node.id) ?? 0, x: 0, y: 0 };
    (stages[placement.stage] ??= []).push(placement);
    return placement;
  });

  const tallest = Math.max(0, ...stages.map((column) => column.length));
  const columnHeight = tallest > 0 ? tallest * L.H + (tallest - 1) * L.GY : 0;
  const centerY = L.LABEL + L.PAD + columnHeight / 2;
  stages.forEach((column, c) =>
    column.forEach((p, i) => {
      p.x = L.PAD + c * (L.W + L.GX);
      p.y = centerY + (i - (column.length - 1) / 2) * (L.H + L.GY) - L.H / 2;
    }),
  );

  const byId = new Map(placed.map((p) => [p.node.id, p]));
  const edges = placed.flatMap((target) =>
    target.node.depends_on.flatMap((id) => {
      const source = byId.get(id);
      return source ? [edge(source, target)] : [];
    }),
  );

  return {
    nodes: placed,
    stages,
    edges,
    width: L.PAD * 2 + stages.length * (L.W + L.GX) - (stages.length > 0 ? L.GX : 0),
    height: L.LABEL + L.PAD * 2 + columnHeight,
  };
}

function edge(source: PlacedNode, target: PlacedNode): LayoutEdge {
  const x1 = source.x + L.W;
  const y1 = source.y + L.H / 2;
  const x2 = target.x;
  const y2 = target.y + L.H / 2;
  const dx = (x2 - x1) / 2;
  return {
    from: source.node.id,
    to: target.node.id,
    status: target.node.status,
    path: `M${x1} ${y1}C${x1 + dx} ${y1} ${x2 - dx} ${y2} ${x2 - 7} ${y2}`,
    arrow: `${x2 - 8},${y2 - 4.5} ${x2},${y2} ${x2 - 8},${y2 + 4.5}`,
  };
}
