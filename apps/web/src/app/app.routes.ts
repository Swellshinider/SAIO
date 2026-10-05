import { Route, Routes } from '@angular/router';
import { AREAS } from './core/areas';

type Loader = NonNullable<Route['loadComponent']>;

const placeholder: Loader = () => import('./pages/placeholder/placeholder').then((m) => m.Placeholder);

/** Areas with a real page. The rest render the placeholder until their PR lands. */
const BUILT: Partial<Record<string, Loader>> = {
  approvals: () => import('./pages/approvals/approvals').then((m) => m.Approvals),
  workflows: () => import('./pages/workflows/workflows').then((m) => m.Workflows),
};

export const routes: Routes = [
  { path: '', pathMatch: 'full', redirectTo: 'dashboard' },
  ...AREAS.map(({ path, key }) => ({
    path,
    data: { area: key },
    loadComponent: BUILT[path] ?? placeholder,
  })),
  {
    path: 'workflows/:id',
    data: { area: 'workflows' },
    loadComponent: () => import('./pages/workflows/workflow-run').then((m) => m.WorkflowRunPage),
  },
  { path: '**', redirectTo: 'dashboard' },
];
