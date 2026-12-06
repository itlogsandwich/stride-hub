import { test } from 'node:test';
import assert from 'node:assert/strict';
import { themeCss } from './theme.js';

const THEME = {
  width: 580, radius: 16, blur: true, opacity: 0.8, background: '#1c1c24', text: '#eeeeee',
  muted: '#999999', selected: 'rgba(255,255,255,0.12)', insertAccent: '#3a6ea5', normalAccent: '#7aa36b',
  font: 'Segoe UI Variable Text', monoFont: 'Cascadia Mono', querySize: 22,
};

// A plain :root rule (not inline styles) so a later style.css rule can override any variable.
test('theme is one :root rule with every variable', () => {
  const css = themeCss(THEME);
  assert.match(css, /^:root \{.*\}$/s);
  for (const v of ['--width: 580px', '--radius: 16px', '--opacity: 0.8', '--bg: #1c1c24', '--text: #eeeeee',
    '--muted: #999999', '--selected: rgba(255,255,255,0.12)', '--insert-accent: #3a6ea5',
    '--normal-accent: #7aa36b', '--font: "Segoe UI Variable Text"', '--mono-font: "Cascadia Mono"', '--query-size: 22px']) {
    assert.ok(css.includes(v), v);
  }
});

// A config value must not be able to end the rule and inject other CSS.
test('values cannot break out of the rule', () => {
  const css = themeCss({ ...THEME, background: 'red; } body { display: none', font: 'X"; } body {' });
  assert.equal(css.split('}').length, 2, css);
});

// A typo like an unclosed "(" would swallow the rest of the rule; only that value is dropped.
test('a malformed value is dropped without losing the ones after it', () => {
  const css = themeCss({ ...THEME, selected: 'rgba(255,255,255,0.12', insertAccent: "#3a6ea5'", normalAccent: '#7aa36b /* x' });
  assert.ok(!css.includes('rgba(255,255,255,0.12;'), css);
  assert.ok(css.includes('--selected: ;'), css);
  assert.ok(css.includes('--insert-accent: ;'), css);
  assert.ok(css.includes('--normal-accent: ;'), css);
  assert.ok(css.includes('--query-size: 22px'), css);
});

test("font names may contain an apostrophe", () => {
  assert.ok(themeCss({ ...THEME, font: "O'Reilly Sans" }).includes(`--font: "O'Reilly Sans";`));
});
