import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { validateCatalogs } from './validate-i18n.mjs';

const en = { app: { title: 'Hello', greet: 'Hi {{ name }}' }, plain: 'Save' };
const ptBR = { app: { title: 'Olá', greet: 'Oi {{name}}' }, plain: 'Salvar' };
const es = { app: { title: 'Hola', greet: 'Hola {{name}}' }, plain: 'Guardar' };
const clone = (o) => structuredClone(o);
const run = (over = {}, allowed) => validateCatalogs({ en, 'pt-BR': ptBR, es, ...over }, allowed);

test('clean catalogs pass (whitespace inside braces ignored)', () => {
  assert.deepEqual(run(), []);
});

test('missing key in a translation', () => {
  const pt = clone(ptBR);
  delete pt.plain;
  assert.deepEqual(run({ 'pt-BR': pt }), [{ catalog: 'pt-BR', key: 'plain', problem: 'missing key' }]);
});

test('extra key in a translation', () => {
  const e = { ...clone(es), extra: 'Algo' };
  assert.deepEqual(run({ es: e }), [{ catalog: 'es', key: 'extra', problem: 'extra key not present in en' }]);
});

test('non-string, empty and whitespace values fail in any catalog, including en', () => {
  const p = run({ en: { ...en, plain: '  ' }, 'pt-BR': { ...ptBR, plain: 5 }, es: { ...es, plain: '' } });
  for (const catalog of ['en', 'pt-BR', 'es']) {
    assert.ok(
      p.some((x) => x.catalog === catalog && x.key === 'plain' && /non-empty string/.test(x.problem)),
      catalog,
    );
  }
});

test('placeholder mismatch', () => {
  const p = run({ es: { ...clone(es), app: { title: 'Hola', greet: 'Hola {{nombre}}' } } });
  assert.equal(p.length, 1);
  assert.deepEqual([p[0].catalog, p[0].key], ['es', 'app.greet']);
  assert.match(p[0].problem, /placeholders differ/);
});

test('missing placeholder is a mismatch', () => {
  const p = run({ 'pt-BR': { ...clone(ptBR), app: { title: 'Olá', greet: 'Oi' } } });
  assert.match(p[0].problem, /placeholders differ/);
});

test('value identical to en is untranslated', () => {
  const p = run({ es: { ...es, plain: 'Save' } });
  assert.deepEqual(p, [{ catalog: 'es', key: 'plain', problem: 'identical to en (untranslated)' }]);
});

test('ALLOWED_IDENTICAL exempts a key', () => {
  assert.deepEqual(run({ es: { ...es, plain: 'Save' } }, new Set(['plain'])), []);
});

test('values with no letters are exempt automatically', () => {
  const e = { dash: '—', count: '{{count}}' };
  assert.deepEqual(validateCatalogs({ en: e, 'pt-BR': e, es: e }), []);
});

test('CLI exits 0 on clean catalogs and 1 on problems or bad files', () => {
  const script = fileURLToPath(new URL('./validate-i18n.mjs', import.meta.url));
  const dir = mkdtempSync(join(tmpdir(), 'i18n-'));
  const write = (n, o) => writeFileSync(join(dir, `${n}.json`), typeof o === 'string' ? o : JSON.stringify(o));
  const cli = () => spawnSync(process.execPath, [script, dir], { encoding: 'utf8' });
  try {
    write('en', en);
    write('pt-BR', ptBR);
    write('es', es);
    assert.equal(cli().status, 0);

    write('es', { ...es, plain: 'Save' });
    let r = cli();
    assert.equal(r.status, 1);
    assert.match(r.stderr, /es\.json/);
    assert.match(r.stderr, /plain/);

    write('es', '{ not json');
    r = cli();
    assert.equal(r.status, 1);
    assert.match(r.stderr, /es\.json.*invalid JSON/);

    rmSync(join(dir, 'pt-BR.json'));
    r = cli();
    assert.equal(r.status, 1);
    assert.match(r.stderr, /pt-BR\.json.*file not found/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
