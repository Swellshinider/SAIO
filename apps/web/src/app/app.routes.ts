import { Route, Routes } from '@angular/router';
import { AREAS } from './core/areas';

type Loader = NonNullable<Route['loadComponent']>;

const placeholder: Loader = () => import('./pages/placeholder/placeholder').then((m) => m.Placeholder);

/** Areas with a real page. The rest render the placeholder until their PR lands. */
const BUILT: Partial<Record<string, Loader>> = {
  agents: () => import('./pages/agents/agents').then((m) => m.Agents),
  approvals: () => import('./pages/approvals/approvals').then((m) => m.Approvals),
  artifacts: () => import('./pages/artifacts/artifacts').then((m) => m.Artifacts),
  audit: () => import('./pages/audit/audit').then((m) => m.Audit),
  dashboard: () => import('./pages/dashboard/dashboard').then((m) => m.Dashboard),
  notifications: () => import('./pages/notifications/notifications').then((m) => m.Notifications),
  platform: () => import('./pages/platform/platform').then((m) => m.Platform),
  projects: () => import('./pages/projects/projects').then((m) => m.Projects),
  providers: () => import('./pages/providers/providers').then((m) => m.Providers),
  tasks: () => import('./pages/tasks/tasks').then((m) => m.Tasks),
  team: () => import('./pages/team/team').then((m) => m.Team),
  workflows: () => import('./pages/workflows/workflows').then((m) => m.Workflows),
};

export const routes: Routes = [
  { path: '', pathMatch: 'full', redirectTo: 'dashboard' },
  ...AREAS.map(({ path, key }) => ({
    path,
    data: { area: key },
    loadComponent: BUILT[path] ?? placeholder,
  })),
  // `new` is declared before `:id/edit` so it is never read as a task id.
  // `new` is declared before `:id` so it is never read as a project id.
  // `new` is declared before `:id` so it is never read as an agent id.
  {
    path: 'agents/new',
    data: { area: 'agents' },
    loadComponent: () => import('./pages/agents/agent-form/agent-form').then((m) => m.AgentForm),
  },
  {
    path: 'agents/:id/edit',
    data: { area: 'agents' },
    loadComponent: () => import('./pages/agents/agent-form/agent-form').then((m) => m.AgentForm),
  },
  {
    path: 'agents/:id',
    data: { area: 'agents' },
    loadComponent: () => import('./pages/agents/agent-detail/agent-detail').then((m) => m.AgentDetail),
  },
  {
    path: 'artifacts/:id',
    data: { area: 'artifacts' },
    loadComponent: () => import('./pages/artifacts/artifact-detail/artifact-detail').then((m) => m.ArtifactDetail),
  },
  {
    path: 'projects/new',
    data: { area: 'projects' },
    loadComponent: () => import('./pages/projects/project-form/project-form').then((m) => m.ProjectForm),
  },
  {
    path: 'projects/:id',
    data: { area: 'projects' },
    loadComponent: () => import('./pages/projects/project-detail/project-detail').then((m) => m.ProjectDetail),
  },
  {
    path: 'tasks/new',
    data: { area: 'tasks' },
    loadComponent: () => import('./pages/tasks/task-form/task-form').then((m) => m.TaskForm),
  },
  {
    path: 'tasks/:id/edit',
    data: { area: 'tasks' },
    loadComponent: () => import('./pages/tasks/task-form/task-form').then((m) => m.TaskForm),
  },
  {
    path: 'workflows/:id',
    data: { area: 'workflows' },
    loadComponent: () => import('./pages/workflows/workflow-run').then((m) => m.WorkflowRunPage),
  },
  { path: '**', redirectTo: 'dashboard' },
];
