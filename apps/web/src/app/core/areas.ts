/**
 * Every top-level area of the Frontend section in docs/architecture.md, in nav order.
 * `icon` is SVG path data for a 24x24 stroke icon, drawn by the sidebar.
 */
export const AREAS = [
  { path: 'dashboard', key: 'dashboard', icon: 'M3 3h8v8H3z M13 3h8v5h-8z M13 10h8v11h-8z M3 13h8v8H3z' },
  {
    path: 'projects',
    key: 'projects',
    icon: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  },
  { path: 'tasks', key: 'tasks', icon: 'M4 4h16v16H4z M8 12l3 3 5-6' },
  {
    path: 'workflows',
    key: 'workflows',
    icon: 'M6 3v12 M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6z M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6z M18 9a9 9 0 0 1-9 9',
  },
  {
    path: 'agents',
    key: 'agents',
    icon: 'M12 8V4H8 M4 8h16v12H4z M2 14h2 M20 14h2 M15 13v2 M9 13v2',
  },
  {
    path: 'providers',
    key: 'providers',
    icon: 'M6 6h12v12H6z M9 9h6v6H9z M9 2v2 M15 2v2 M9 20v2 M15 20v2 M2 9h2 M2 15h2 M20 9h2 M20 15h2',
  },
  {
    path: 'approvals',
    key: 'approvals',
    icon: 'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2 M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z M16 11l2 2 4-4',
  },
  { path: 'artifacts', key: 'artifacts', icon: 'M21 8l-9-5-9 5v8l9 5 9-5z M3 8l9 5 9-5 M12 13v8' },
  { path: 'audit', key: 'audit', icon: 'M3 12a9 9 0 1 0 3-6.7 M3 4v5h5 M12 7v5l3 2' },
  {
    path: 'team',
    key: 'team',
    icon: 'M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2 M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z M22 21v-2a4 4 0 0 0-3-3.9 M16 3.1a4 4 0 0 1 0 7.8',
  },
  {
    path: 'notifications',
    key: 'notifications',
    icon: 'M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9 M10.3 21a1.9 1.9 0 0 0 3.4 0',
  },
  {
    path: 'platform',
    key: 'platform',
    icon: 'M4 6h10 M18 6h2 M4 12h4 M12 12h8 M4 18h12 M20 18h0 M14 4v4 M10 10v4 M16 16v4',
  },
] as const;

export type AreaKey = (typeof AREAS)[number]['key'];
