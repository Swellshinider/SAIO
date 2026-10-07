import type { FlowNode, WorkflowDefinitionInput } from '../models';
import { FLOW_L, layoutFlow } from './flow-layout';

const node = (id: string, depends_on: string[] = [], max_instances = 1): FlowNode => ({
  id,
  kind: 'agent',
  profile_id: 'worker',
  depends_on,
  spawn: { policy: 'fixed', min_instances: 1, max_instances, concurrency_cap: max_instances },
  timeout_seconds: 60,
  on_failure: { action: 'block', max_retries: 0 },
  approval_required: false,
  write_override: false,
  config: {},
});

const flow = (nodes: FlowNode[], rework_edges: WorkflowDefinitionInput['rework_edges'] = []): WorkflowDefinitionInput => ({
  name: 'test',
  description: '',
  nodes,
  rework_edges,
  settings: {
    max_concurrency: 4,
    budget_usd: 10,
    max_rework_loops: 3,
    mode: 'manual',
    default_on_failure: 'block',
  },
});

function deepFreeze<T>(value: T): T {
  if (value && typeof value === 'object' && !Object.isFrozen(value)) {
    Object.freeze(value);
    Object.values(value).forEach((child) => deepFreeze(child));
  }
  return value;
}

describe('flow layout', () => {
  it('places a diamond by its longest dependency path and keeps every stage clear', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a']), node('c', ['a']), node('d', ['b', 'c'])]));
    const layout = layoutFlow(input);

    expect(layout.nodes.map(({ stage }) => stage)).toEqual([0, 1, 1, 2]);
    expect(layout.stages.map(({ index }) => index)).toEqual([0, 1, 2]);
    for (const stage of layout.stages) {
      const boxes = layout.nodes.filter((placed) => placed.stage === stage.index).map(({ box }) => box);
      for (let i = 0; i < boxes.length; i++) {
        for (let j = i + 1; j < boxes.length; j++) {
          expect(boxes[i].y + boxes[i].h <= boxes[j].y || boxes[j].y + boxes[j].h <= boxes[i].y).toBe(true);
        }
      }
    }
  });

  it('expands only selected multiplied nodes and fits the stacked cards without overlap', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a'], 3), node('c', ['a']), node('d', ['b', 'c'])]));
    const collapsed = layoutFlow(input);
    const expanded = layoutFlow(input, new Set(['a', 'b']));
    const collapsedB = collapsed.nodes.find(({ id }) => id === 'b')!;
    const expandedA = expanded.nodes.find(({ id }) => id === 'a')!;
    const expandedB = expanded.nodes.find(({ id }) => id === 'b')!;

    expect(collapsedB.instances).toEqual([]);
    expect(expandedA.instances).toEqual([]);
    expect(expandedB.box.h).toBe(3 * FLOW_L.INST_H + 2 * FLOW_L.INST_GAP);
    expect(expandedB.instances).toHaveLength(3);
    expandedB.instances.forEach((instance, index) => {
      expect(instance.index).toBe(index);
      expect(instance.count).toBe(3);
      expect(instance.x).toBeGreaterThanOrEqual(expandedB.box.x);
      expect(instance.y).toBeGreaterThanOrEqual(expandedB.box.y);
      expect(instance.x + instance.w).toBeLessThanOrEqual(expandedB.box.x + expandedB.box.w);
      expect(instance.y + instance.h).toBeLessThanOrEqual(expandedB.box.y + expandedB.box.h);
      if (index > 0) expect(instance.y - expandedB.instances[index - 1].y).toBe(FLOW_L.INST_H + FLOW_L.INST_GAP);
    });
    for (const stage of expanded.stages) {
      const boxes = expanded.nodes.filter((placed) => placed.stage === stage.index).map(({ box }) => box);
      for (let i = 1; i < boxes.length; i++) expect(boxes[i - 1].y + boxes[i - 1].h).toBeLessThanOrEqual(boxes[i].y);
    }
  });

  it('draws forward arrows at the target and routes bounded rework below the boxes', () => {
    const input = deepFreeze(flow([node('a'), node('b', ['a'])], [{ from: 'b', to: 'a', max_loops: 2 }]));
    const layout = layoutFlow(input);
    const forward = layout.edges.find(({ rework }) => !rework)!;
    const rework = layout.edges.find(({ rework }) => rework)!;
    const boxesBottom = Math.max(...layout.nodes.map(({ box }) => box.y + box.h));

    expect(forward.label).toBeNull();
    expect(forward.path.startsWith('M')).toBe(true);
    expect(forward.arrow.split(' ')).toHaveLength(3);
    expect(rework.rework).toBe(true);
    expect(rework.max_loops).toBe(2);
    expect(rework.label).not.toBeNull();
    expect(rework.path).toContain('C');
    expect(rework.label!.y).toBeGreaterThan(boxesBottom);
    expect(rework.label!.x).toBeGreaterThanOrEqual(0);
    expect(rework.label!.x).toBeLessThanOrEqual(layout.width);
    expect(rework.label!.y).toBeLessThanOrEqual(layout.height);

    for (const { box, instances } of layout.nodes) {
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.y).toBeGreaterThanOrEqual(0);
      expect(box.x + box.w).toBeLessThanOrEqual(layout.width);
      expect(box.y + box.h).toBeLessThanOrEqual(layout.height);
      for (const instance of instances) {
        expect(instance.x + instance.w).toBeLessThanOrEqual(layout.width);
        expect(instance.y + instance.h).toBeLessThanOrEqual(layout.height);
      }
    }

    const coordinates = [...layout.edges.flatMap((edge) => [edge.path, edge.arrow])]
      .flatMap((text) => text.match(/-?\d+(?:\.\d+)?/g)?.map(Number) ?? []);
    for (let i = 0; i < coordinates.length; i += 2) {
      expect(coordinates[i]).toBeGreaterThanOrEqual(0);
      expect(coordinates[i]).toBeLessThanOrEqual(layout.width);
      expect(coordinates[i + 1]).toBeGreaterThanOrEqual(0);
      expect(coordinates[i + 1]).toBeLessThanOrEqual(layout.height);
    }
  });

  it('ignores unknown dependencies and returns padded dimensions for an empty flow', () => {
    const unknown = layoutFlow(deepFreeze(flow([node('a', ['ghost'])])));
    const empty = layoutFlow(deepFreeze(flow([])));

    expect(unknown.nodes[0].stage).toBe(0);
    expect(unknown.edges).toEqual([]);
    expect(empty).toEqual({ nodes: [], edges: [], stages: [], width: 2 * FLOW_L.PAD, height: 2 * FLOW_L.PAD });
  });
});
