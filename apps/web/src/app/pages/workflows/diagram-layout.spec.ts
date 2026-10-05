import { WorkflowNode } from '../../core/models';
import { L, dependentsOf, layoutDiagram, stageOf } from './diagram-layout';

const node = (id: string, ...depends_on: string[]): WorkflowNode => ({
  id,
  node_type: 'agent',
  role: null,
  summary: '',
  depends_on,
  status: 'pending',
});

/** The shape of the default software-change workflow (run r-6). */
const R6 = [
  node('triage'),
  node('orchestrate', 'triage'),
  node('explore_api', 'orchestrate'),
  node('explore_ui', 'orchestrate'),
  node('context', 'explore_api', 'explore_ui'),
  node('plan', 'context'),
  node('approve_plan', 'plan'),
  node('worker_a', 'approve_plan'),
  node('worker_b', 'approve_plan'),
  node('integrate', 'worker_a', 'worker_b'),
  node('tests', 'integrate'),
  node('review', 'tests'),
  node('pull_request', 'review'),
];

describe('diagram layout', () => {
  it('uses the longest dependency path as the stage', () => {
    const stages = stageOf([node('a'), node('b', 'a'), node('c', 'a', 'b'), node('d', 'a')]);
    expect([...stages.values()]).toEqual([0, 1, 2, 1]);
  });

  it('puts the 13 nodes of r-6 in 11 stages, with parallel nodes in one column', () => {
    const layout = layoutDiagram(R6);
    expect(layout.nodes.map((p) => p.stage)).toEqual([0, 1, 2, 2, 3, 4, 5, 6, 6, 7, 8, 9, 10]);
    expect(layout.stages.length).toBe(11);
    const explore = layout.stages[2].map((p) => p.node.id);
    expect(explore).toEqual(['explore_api', 'explore_ui']);
    expect(layout.stages[6].map((p) => p.node.id)).toEqual(['worker_a', 'worker_b']);
  });

  it('centres each column on the tallest one', () => {
    const { nodes, width, height } = layoutDiagram(R6);
    const at = (id: string) => nodes.find((p) => p.node.id === id)!;
    // Two parallel nodes are stacked with a gap, a single node sits in the middle.
    expect(at('explore_ui').y - at('explore_api').y).toBe(L.H + L.GY);
    expect(at('triage').y).toBe((at('explore_api').y + at('explore_ui').y) / 2);
    expect(at('plan').x).toBe(L.PAD + 4 * (L.W + L.GX));
    expect(width).toBe(L.PAD * 2 + 11 * (L.W + L.GX) - L.GX);
    expect(height).toBe(L.LABEL + L.PAD * 2 + 2 * L.H + L.GY);
  });

  it('builds one edge per dependency, coloured by the target status', () => {
    const nodes = R6.map((n) => (n.id === 'worker_a' ? { ...n, status: 'running' as const } : n));
    const { edges } = layoutDiagram(nodes);
    expect(edges.length).toBe(14);
    const toWorker = edges.find((e) => e.to === 'worker_a')!;
    expect(toWorker.from).toBe('approve_plan');
    expect(toWorker.status).toBe('running');
    expect(toWorker.path.startsWith('M')).toBe(true);
    expect(toWorker.arrow.split(' ').length).toBe(3);
  });

  it('lists the dependents of every node', () => {
    const dependents = dependentsOf(R6);
    expect(dependents.get('orchestrate')).toEqual(['explore_api', 'explore_ui']);
    expect(dependents.get('pull_request')).toEqual([]);
  });

  it('ignores unknown dependencies and handles an empty graph', () => {
    const layout = layoutDiagram([node('a', 'ghost')]);
    expect(layout.edges).toEqual([]);
    expect(layout.stages.length).toBe(1);
    const empty = layoutDiagram([]);
    expect(empty.nodes).toEqual([]);
    expect(Number.isFinite(empty.width + empty.height)).toBe(true);
  });
});
