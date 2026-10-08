import { AgentRun, ArtifactDetail, WorkflowRunDetail } from '../models';

// Artifact fixtures are derived from the agent runs, so every hash a run lists resolves
// to a record. Contents are stand-ins for backend data and are intentionally not translated.

/** Which nodes feed each node, by the artifacts they produced. */
const SOURCES: Record<string, string[]> = {
  orchestrate: ['triage'],
  context: ['explore_api', 'explore_ui'],
  plan: ['context'],
  integrate: ['plan'],
};

const COMMITS: Record<string, string> = { integrate: '9f3c2ab41d07' };

interface Body {
  title: string;
  summary: string;
  items: string[];
}

const BODIES: Record<string, Body> = {
  'triage_report.v1': {
    title: 'Triage report',
    summary: 'The task is a contained change touching the API and the web client.',
    items: ['Classification: software change', 'Risk: medium', 'Needs approval before implementation'],
  },
  'orchestrator_decision.v1': {
    title: 'Orchestrator decision',
    summary: 'Run the software-change workflow with two explorers in parallel.',
    items: ['Explorer: api', 'Explorer: ui', 'Budget within project limits'],
  },
  'exploration_report.v1': {
    title: 'Exploration report',
    summary: 'Relevant files, conventions and tests found in the read-only workspace.',
    items: ['Entry points located', 'Existing tests identified', 'No conflicting in-flight changes'],
  },
  'context_bundle.v1': {
    title: 'Context bundle',
    summary: 'Curated context for planning, merged from both exploration reports.',
    items: ['Relevant files: 12', 'Project rules applied', 'Known commands listed'],
  },
  'implementation_plan.v1': {
    title: 'Implementation plan',
    summary: 'Two independent workstreams with a final integration step.',
    items: ['Worker A: API route and schema', 'Worker B: web table and hook', 'Integrator merges and runs tests'],
  },
  'integration_report.v1': {
    title: 'Integration report',
    summary: 'Both worker branches merged without conflicts.',
    items: ['Merged: worker_a', 'Merged: worker_b', 'Diff reviewed against the base commit'],
  },
};

const FALLBACK: Body = { title: 'Artifact', summary: 'Structured agent output.', items: [] };

/** Older plan attempts differ here so the version diff has something to show. */
const EARLIER_ITEMS: Record<string, string[]> = {
  'implementation_plan.v1': ['Worker A: API route and schema', 'Integrator merges and runs tests'],
};

function markdown(body: Body, schema: string): string {
  const items = body.items.map((item) => `- ${item}`).join('\n');
  return `# ${body.title}\n\nSchema: \`${schema}\`\n\n${body.summary}\n${items ? `\n## Items\n\n${items}\n` : ''}`;
}

/** Deterministic stand-in for a content hash of an earlier version. */
function fakeHash(seed: string): string {
  let h = 2166136261;
  for (const ch of seed) h = Math.imul(h ^ ch.charCodeAt(0), 16777619) >>> 0;
  return `sha256:${h.toString(16).padStart(8, '0')}${(h ^ 0x9e3779b9).toString(16).padStart(8, '0').slice(0, 4)}`;
}

function build(run: WorkflowRunDetail, agentRun: AgentRun, schema: string, hash: string, version: number): ArtifactDetail {
  const current = version === agentRun.attempt;
  const body: Body = { ...(BODIES[schema] ?? FALLBACK) };
  if (!current) body.items = EARLIER_ITEMS[schema] ?? body.items;
  const back = (agentRun.attempt - version) * 600_000;
  const lineage = `ln-${agentRun.id}-${schema}`;
  const sources = (SOURCES[agentRun.node_id] ?? []).flatMap((node) => {
    const source = run.agent_runs.find((r) => r.node_id === node);
    return source?.artifacts.map((a) => `art-${source.id}-${a.schema}-v${source.attempt}`) ?? [];
  });
  return {
    id: `art-${agentRun.id}-${schema}-v${version}`,
    project_id: run.project_id,
    task_id: run.task_id,
    workflow_run_id: run.id,
    agent_run_id: agentRun.id,
    agent_role: agentRun.role,
    schema,
    lineage_id: lineage,
    version,
    created_at: new Date(Date.parse(agentRun.finished_at ?? agentRun.started_at) - back).toISOString().replace('.000Z', 'Z'),
    content_hash: current ? hash : fakeHash(`${lineage}:${version}`),
    provenance: { source_artifact_ids: sources, commit_sha: COMMITS[agentRun.node_id] ?? null },
    content: { schema, ...body },
    markdown: markdown(body, schema),
  };
}

/** Every version of every artifact the runs produced. A retried agent run keeps its earlier attempts as versions. */
export function artifactsFor(runs: WorkflowRunDetail[]): ArtifactDetail[] {
  return runs.flatMap((run) =>
    run.agent_runs.flatMap((agentRun) =>
      agentRun.artifacts.flatMap(({ schema, content_hash }) =>
        Array.from({ length: agentRun.attempt }, (_, i) => build(run, agentRun, schema, content_hash, i + 1)),
      ),
    ),
  );
}
