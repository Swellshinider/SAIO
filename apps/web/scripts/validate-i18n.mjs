// Validates the Transloco catalogs in public/i18n. `en` is the reference.
// Usage: node scripts/validate-i18n.mjs [catalogDir]
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const REFERENCE = 'en';
export const LANGUAGES = ['en', 'pt-BR', 'es'];

// Keys whose translated value may legitimately equal the English one
// (for example brand names or technical terms). Values with no letters, such as
// "—" or "{{count}}", are exempt automatically.
export const ALLOWED_IDENTICAL = new Set([
  'workflows.definitionValue',
  'workflows.costs.tokens',
  'workflows.agent.model.version',
  'workflows.agent.context.tokens',
  'workflows.agent.activity.workspace',
  'workflows.agent.activity.sandbox',
  'workflows.diagram.nodeState',
  'workflows.diagram.columns.status',
  'workflows.diagram.legendStatus',
  'team.account.memberships.no',
  'tasks.sources.saio',
  'tasks.sources.github',
  'tasks.sources.gitlab',
  'tasks.sources.jira',
  'tasks.sources.linear',
  'tasks.sources.markdown',
  'projects.detail.repositories.url',
  'projects.detail.members.no',
  'agents.version',
  'agents.kinds.pull_request',
  'agents.kinds.fan_out',
  'agents.canvas.severity.error',
  'agents.inspector.heading',
  'agents.inspector.flow.modes.manual',
  'agents.table.status',
  'agents.detail.permissions.shell',
  'agents.detail.permissions.git',
  'agents.detail.permissions.commit',
  'agents.detail.permissions.push',
  'notifications.channels.slack',
  'notifications.channels.discord',
  'notifications.channels.webhook',
  'notifications.channels.desktop',
  'platform.tabs.plugins',
  'platform.policy.lists.allowlist.placeholder',
  'platform.policy.lists.denied_paths.placeholder',
  'platform.policy.lists.denied_commands.placeholder',
  'platform.diagnostics.columns.status',
  'platform.diagnostics.components.postgresql',
  'platform.diagnostics.components.redis',
]);

function flatten(obj, prefix = '', out = {}) {
  for (const [k, v] of Object.entries(obj)) {
    const key = prefix ? `${prefix}.${k}` : k;
    if (v !== null && typeof v === 'object' && !Array.isArray(v)) flatten(v, key, out);
    else out[key] = v;
  }
  return out;
}

const placeholders = (s) =>
  [...new Set([...s.matchAll(/\{\{\s*([^{}\s]+)\s*\}\}/g)].map((m) => m[1]))].sort().join(',');

const hasLetters = (s) => /\p{L}/u.test(s.replace(/\{\{[^{}]*\}\}/g, ''));
const isText = (v) => typeof v === 'string' && v.trim() !== '';

/**
 * @param {Record<string, object>} catalogs language -> nested catalog; must include `en`.
 * @param {Set<string>} allowed keys allowed to be identical to en.
 * @returns {{catalog: string, key: string, problem: string}[]}
 */
export function validateCatalogs(catalogs, allowed = ALLOWED_IDENTICAL) {
  const problems = [];
  const flat = Object.fromEntries(Object.entries(catalogs).map(([l, c]) => [l, flatten(c)]));
  const ref = flat[REFERENCE] ?? {};

  for (const [lang, entries] of Object.entries(flat)) {
    for (const [key, value] of Object.entries(entries)) {
      if (!isText(value)) {
        problems.push({ catalog: lang, key, problem: 'value is not a non-empty string' });
      }
    }
    if (lang === REFERENCE) continue;

    for (const key of Object.keys(ref)) {
      if (!(key in entries)) problems.push({ catalog: lang, key, problem: 'missing key' });
    }
    for (const [key, value] of Object.entries(entries)) {
      if (!(key in ref)) {
        problems.push({ catalog: lang, key, problem: 'extra key not present in en' });
        continue;
      }
      if (!isText(value) || !isText(ref[key])) continue;
      if (placeholders(value) !== placeholders(ref[key])) {
        problems.push({
          catalog: lang,
          key,
          problem: `placeholders differ from en: {${placeholders(value)}} vs {${placeholders(ref[key])}}`,
        });
      }
      if (value === ref[key] && hasLetters(value) && !allowed.has(key)) {
        problems.push({ catalog: lang, key, problem: 'identical to en (untranslated)' });
      }
    }
  }
  return problems;
}

function loadCatalogs(dir) {
  const catalogs = {};
  const errors = [];
  for (const lang of LANGUAGES) {
    const file = join(dir, `${lang}.json`);
    try {
      catalogs[lang] = JSON.parse(readFileSync(file, 'utf8'));
    } catch (e) {
      const why = e.code === 'ENOENT' ? 'file not found' : `invalid JSON (${e.message})`;
      errors.push({ catalog: lang, key: '-', problem: `${file}: ${why}` });
    }
  }
  return { catalogs, errors };
}

export function formatReport(problems) {
  const byCatalog = Map.groupBy(problems, (p) => p.catalog);
  return [...byCatalog]
    .map(([c, ps]) => `${c}.json (${ps.length})\n${ps.map((p) => `  ${p.key}: ${p.problem}`).join('\n')}`)
    .join('\n');
}

export function main(argv = process.argv.slice(2)) {
  const dir = resolve(argv[0] ?? join(dirname(fileURLToPath(import.meta.url)), '..', 'public', 'i18n'));
  const { catalogs, errors } = loadCatalogs(dir);
  // Skip content checks if a file could not be loaded; the file error is the actionable one.
  const problems = errors.length ? errors : validateCatalogs(catalogs);
  if (problems.length) {
    console.error(`i18n validation failed (${problems.length} problem(s)) in ${dir}\n${formatReport(problems)}`);
    return 1;
  }
  console.log(`i18n catalogs OK (${LANGUAGES.join(', ')}).`);
  return 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main();
}
