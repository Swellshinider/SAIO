import type { FlowNode, WorkflowDefinitionInput } from '../models';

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
  if (flow.nodes.length === 0) {
    return { nodes: [], edges: [], stages: [], width: FLOW_L.PAD * 2, height: FLOW_L.PAD * 2 };
  }

  const byId = new Map(flow.nodes.map((node) => [node.id, node]));
  const stageIndex = new Map<string, number>();
  const visiting = new Set<string>();
  const depth = (node: FlowNode): number => {
    const known = stageIndex.get(node.id);
    if (known !== undefined) return known;
    if (visiting.has(node.id)) return 0;
    visiting.add(node.id);
    const parents = node.depends_on.flatMap((id) => byId.get(id) ?? []);
    const stage = parents.length ? 1 + Math.max(...parents.map(depth)) : 0;
    visiting.delete(node.id);
    stageIndex.set(node.id, stage);
    return stage;
  };
  flow.nodes.forEach(depth);

  const nodes: FlowLayoutNode[] = flow.nodes.map((node) => {
    const stage = stageIndex.get(node.id) ?? 0;
    const count = expanded.has(node.id) && node.spawn.max_instances > 1 ? node.spawn.max_instances : 0;
    const stackedHeight = count * FLOW_L.INST_H + Math.max(0, count - 1) * FLOW_L.INST_GAP;
    return {
      id: node.id,
      stage,
      box: {
        x: FLOW_L.PAD + stage * (FLOW_L.W + FLOW_L.GX),
        y: 0,
        w: FLOW_L.W,
        h: Math.max(FLOW_L.H, stackedHeight),
      },
      instances: [],
    };
  });
  const columns: FlowLayoutNode[][] = [];
  for (const node of nodes) (columns[node.stage] ??= []).push(node);

  const columnHeight = (column: readonly FlowLayoutNode[]) =>
    column.reduce((height, node) => height + node.box.h, 0) + Math.max(0, column.length - 1) * FLOW_L.GY;
  const tallest = Math.max(0, ...columns.map(columnHeight));
  const centerY = FLOW_L.LABEL + FLOW_L.PAD + tallest / 2;
  columns.forEach((column) => {
    let y = centerY - columnHeight(column) / 2;
    for (const placed of column) {
      placed.box.y = y;
      const source = byId.get(placed.id)!;
      const count = expanded.has(source.id) && source.spawn.max_instances > 1 ? source.spawn.max_instances : 0;
      const stackHeight = count * FLOW_L.INST_H + Math.max(0, count - 1) * FLOW_L.INST_GAP;
      const top = y + (placed.box.h - stackHeight) / 2;
      placed.instances = Array.from({ length: count }, (_, index) => ({
        x: placed.box.x,
        y: top + index * (FLOW_L.INST_H + FLOW_L.INST_GAP),
        w: placed.box.w,
        h: FLOW_L.INST_H,
        index,
        count,
      }));
      y += placed.box.h + FLOW_L.GY;
    }
  });

  const placedById = new Map(nodes.map((node) => [node.id, node]));
  const edges = flow.nodes.flatMap((target) =>
    target.depends_on.flatMap((id) => {
      const source = placedById.get(id);
      const destination = placedById.get(target.id);
      return source && destination ? [forwardEdge(source, destination)] : [];
    }),
  );
  const reworkEdges = flow.rework_edges.flatMap((edge) => {
    const source = placedById.get(edge.from);
    const target = placedById.get(edge.to);
    return source && target ? [{ edge, source, target }] : [];
  });
  const boxBottom = FLOW_L.LABEL + FLOW_L.PAD + tallest;
  reworkEdges.forEach(({ edge, source, target }, index) =>
    edges.push(reworkEdge(source, target, edge.max_loops, boxBottom + FLOW_L.GY * (index + 1))),
  );

  const width = FLOW_L.PAD * 2 + columns.length * (FLOW_L.W + FLOW_L.GX) - FLOW_L.GX;
  const height = reworkEdges.length ? boxBottom + FLOW_L.GY * reworkEdges.length + FLOW_L.PAD : boxBottom + FLOW_L.PAD;
  return {
    nodes,
    edges,
    stages: columns.map((_, index) => ({ index, x: FLOW_L.PAD + index * (FLOW_L.W + FLOW_L.GX), w: FLOW_L.W })),
    width,
    height,
  };
}

function forwardEdge(source: FlowLayoutNode, target: FlowLayoutNode): FlowLayoutEdge {
  const x1 = source.box.x + source.box.w;
  const y1 = source.box.y + source.box.h / 2;
  const x2 = target.box.x;
  const y2 = target.box.y + target.box.h / 2;
  const dx = (x2 - x1) / 2;
  return {
    from: source.id,
    to: target.id,
    rework: false,
    max_loops: null,
    path: `M${x1} ${y1}C${x1 + dx} ${y1} ${x2 - dx} ${y2} ${x2 - 7} ${y2}`,
    arrow: `${x2 - 8},${y2 - 4.5} ${x2},${y2} ${x2 - 8},${y2 + 4.5}`,
    label: null,
  };
}

function reworkEdge(
  source: FlowLayoutNode,
  target: FlowLayoutNode,
  maxLoops: number,
  routeY: number,
): FlowLayoutEdge {
  const x1 = source.box.x + source.box.w / 2;
  const y1 = source.box.y + source.box.h;
  const x2 = target.box.x + target.box.w / 2;
  const y2 = target.box.y + target.box.h;
  // Use the empty stage gaps as vertical corridors, then a shared lane below every card.
  const sourceLane = source.box.x - FLOW_L.GX / 2;
  const targetLane = target.box.x - FLOW_L.GX / 2;
  const sourceDepth = routeY - y1;
  const targetDepth = routeY - y2;
  return {
    from: source.id,
    to: target.id,
    rework: true,
    max_loops: maxLoops,
    path: `M${x1} ${y1}C${x1} ${y1} ${sourceLane} ${y1} ${sourceLane} ${y1}` +
      `C${sourceLane} ${y1 + sourceDepth / 3} ${sourceLane} ${routeY - sourceDepth / 3} ${sourceLane} ${routeY}` +
      `C${sourceLane + (targetLane - sourceLane) / 3} ${routeY} ${targetLane - (targetLane - sourceLane) / 3} ${routeY} ${targetLane} ${routeY}` +
      `C${targetLane} ${y2 + targetDepth / 3} ${targetLane} ${routeY - targetDepth / 3} ${targetLane} ${y2}` +
      `C${targetLane} ${y2} ${x2} ${y2} ${x2} ${y2}`,
    arrow: `${x2 - 4.5},${y2 + 8} ${x2},${y2} ${x2 + 4.5},${y2 + 8}`,
    label: { x: (sourceLane + targetLane) / 2, y: routeY },
  };
}
