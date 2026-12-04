import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MAX_COLUMNS, MAX_LINES, baselineFor, compare, covered, measure, withoutLiterals } from './code-size.mjs';

const wide = 'x'.repeat(MAX_COLUMNS + 1);

test('covers source files and skips generated ones', () => {
  assert.equal(covered('packages/native-client-rust/crates/wx/src/main.rs'), true);
  assert.equal(covered('packages/client-ui/src/main.tsx'), true);
  assert.equal(covered('scripts/ci/code-size.mjs'), true);
  assert.equal(covered('packages/shared/src/native.generated.ts'), false);
  assert.equal(covered('interfaces/http/routes.txt'), false);
  assert.equal(covered('interfaces/sdk/client.ts'), false);
  assert.equal(covered('packages/client-ui/locales/en.json'), false);
  assert.equal(covered('docs/demo/src/scene.ts'), false);
});

test('removes string contents and trailing comments, keeps code', () => {
  assert.equal(withoutLiterals('let a = "hello \\" world"; // note'), 'let a = ""; ');
  assert.equal(withoutLiterals('const b = `x ${y}` + c;'), 'const b = `` + c;');
  assert.equal(withoutLiterals("fn f<'a>(x: &'a str) {}"), "fn f<'a>(x: &'a str) {}");
  assert.equal(withoutLiterals("const c = 'it\\'s' + d;", true), "const c = '' + d;");
  assert.equal(withoutLiterals('db.execute("SELECT 1", params![a, b])?;'), 'db.execute("", params![a, b])?;');
  assert.equal(withoutLiterals(`let q = '"'; call(a);`), `let q = '"'; call(a);`);
  assert.equal(withoutLiterals(`let q = '\\"'; call(a);`), `let q = '\\"'; call(a);`);
  assert.equal(withoutLiterals('const r = /^https?:\\/\\//; call(a);', true), 'const r = /^https?:\\/\\//; call(a);');
});

test('counts a wide line of code, not a wide literal or comment', () => {
  assert.deepEqual(measure(`let a = 1;\n${wide}\n`), { lines: 2, longLines: 1 });
  assert.deepEqual(measure(`let a = "${wide}";\n`), { lines: 1, longLines: 0 });
  assert.deepEqual(measure(`let a = 1; // ${wide}\n`), { lines: 1, longLines: 0 });
  assert.deepEqual(measure(`const a = '${wide}';\n`, 'a.ts'), { lines: 1, longLines: 0 });
  assert.deepEqual(measure(`let a = '${wide}';\n`, 'a.rs'), { lines: 1, longLines: 1 });
  assert.deepEqual(measure(''), { lines: 0, longLines: 0 });
});

test('a file outside the baseline must be within both limits', () => {
  assert.deepEqual(compare({ 'a.rs': { lines: MAX_LINES, longLines: 0 } }, {}), []);
  assert.equal(compare({ 'a.rs': { lines: MAX_LINES + 1, longLines: 0 } }, {}).length, 1);
  assert.equal(compare({ 'a.rs': { lines: 10, longLines: 1 } }, {}).length, 1);
});

test('a file in the baseline may shrink but not grow', () => {
  const baseline = { 'a.rs': { lines: 3000, longLines: 2 } };
  assert.deepEqual(compare({ 'a.rs': { lines: 3000, longLines: 2 } }, baseline), []);
  assert.deepEqual(compare({ 'a.rs': { lines: 100, longLines: 0 } }, baseline), []);
  assert.match(compare({ 'a.rs': { lines: 3001, longLines: 2 } }, baseline)[0], /grew from 3000 to 3001/);
  assert.match(compare({ 'a.rs': { lines: 3000, longLines: 3 } }, baseline)[0], /went from 2 to 3/);
});

test('a baseline entry whose file is gone fails until the baseline is updated', () => {
  assert.match(compare({}, { 'gone.rs': { lines: 3000, longLines: 0 } })[0], /no longer exists/);
});

test('a file listed only for long lines may grow up to the line limit', () => {
  const baseline = { 'a.rs': { lines: 100, longLines: 1 } };
  assert.deepEqual(compare({ 'a.rs': { lines: MAX_LINES, longLines: 1 } }, baseline), []);
  assert.equal(compare({ 'a.rs': { lines: MAX_LINES + 1, longLines: 1 } }, baseline).length, 1);
});

test('the baseline lists only files that break a limit, sorted by path', () => {
  const baseline = baselineFor({
    'b.rs': { lines: MAX_LINES + 1, longLines: 0 },
    'c.rs': { lines: 10, longLines: 0 },
    'a.rs': { lines: 10, longLines: 4 },
  });
  assert.deepEqual(Object.keys(baseline), ['a.rs', 'b.rs']);
});
