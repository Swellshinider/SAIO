import { ActivatedRouteSnapshot, BaseRouteReuseStrategy, Routes } from '@angular/router';
import { ProjectDetail } from './pages/projects/project-detail/project-detail';

export class ProjectRouteReuse extends BaseRouteReuseStrategy {
  override shouldReuseRoute(future: ActivatedRouteSnapshot, current: ActivatedRouteSnapshot): boolean {
    return super.shouldReuseRoute(future, current) && future.params['projectId'] === current.params['projectId'];
  }
}

export const routes: Routes = [
  { path: '', pathMatch: 'full', redirectTo: 'projects' },
  { path: 'projects', pathMatch: 'full', loadComponent: () => import('./pages/projects/projects').then((m) => m.Projects) },
  { path: 'projects/new', loadComponent: () => import('./pages/projects/project-form/project-form').then((m) => m.ProjectForm) },
  {
    path: 'projects/:projectId',
    component: ProjectDetail,
    children: [
      { path: '', pathMatch: 'full', redirectTo: 'tasks' },
      { path: 'tasks', loadComponent: () => import('./pages/tasks/tasks').then((m) => m.Tasks) },
      { path: 'tasks/new', loadComponent: () => import('./pages/tasks/task-form/task-form').then((m) => m.TaskForm) },
      { path: 'tasks/:id/edit', loadComponent: () => import('./pages/tasks/task-form/task-form').then((m) => m.TaskForm) },
      { path: 'workflows', loadComponent: () => import('./pages/workflows/workflows').then((m) => m.Workflows) },
      { path: 'workflows/:id', loadComponent: () => import('./pages/workflows/workflow-run').then((m) => m.WorkflowRunPage) },
      {
        path: 'workflows/:id/artifacts/:artifactId',
        loadComponent: () => import('./pages/artifacts/artifact-detail/artifact-detail').then((m) => m.ArtifactDetail),
      },
      {
        path: 'settings',
        loadComponent: () => import('./pages/projects/project-settings/project-settings').then((m) => m.ProjectSettings),
        children: [
          { path: '', pathMatch: 'full', redirectTo: 'agents' },
          { path: 'agents', loadComponent: () => import('./pages/agents/agents').then((m) => m.Agents) },
          { path: 'agents/new', loadComponent: () => import('./pages/agents/agent-form/agent-form').then((m) => m.AgentForm) },
          { path: 'agents/:id/edit', loadComponent: () => import('./pages/agents/agent-form/agent-form').then((m) => m.AgentForm) },
          { path: 'agents/:id', loadComponent: () => import('./pages/agents/agent-detail/agent-detail').then((m) => m.AgentDetail) },
          { path: 'providers', loadComponent: () => import('./pages/providers/providers').then((m) => m.Providers) },
          { path: 'policies', loadComponent: () => import('./pages/platform/platform').then((m) => m.Platform) },
        ],
      },
    ],
  },
  { path: '**', redirectTo: 'projects' },
];
