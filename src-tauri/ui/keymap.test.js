import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createKeymap } from './keymap.js';

// Spec §8 defaults, as get_config sends them (camelCase).
const CFG = {
  startMode: 'insert',
  keys: {
    normalSequence: 'jk',
    sequenceTimeoutMs: 300,
    insert: { up: ['Up'], down: ['Down'], open: ['Enter'], close: ['Escape'], alt: ['Ctrl+Enter'] },
    normal: {
      down: ['j', 'Down'], up: ['k', 'Up'], top: ['gg'], bottom: ['G'],
      open: ['l', 'Right', 'Enter'], insert: ['i'], help: ['?'], close: ['Escape'], settings: [','],
      alt: ['o', 'Ctrl+Enter'],
    },
  },
};

const key = (k, mods = {}) => ({ key: k, alt: false, ctrl: false, shift: false, ...mods });
const acts = (r) => r.actions;
function normalKm(cfg = CFG) {
  const k = createKeymap(cfg);
  k.handle(key('j'), 0);
  k.handle(key('k'), 10);
  assert.equal(k.mode, 'normal');
  return k;
}

test('starts in insert', () => assert.equal(createKeymap(CFG).mode, 'insert'));

test('typing passes through', () => {
  assert.deepEqual(createKeymap(CFG).handle(key('f'), 0), { actions: [], preventDefault: false });
});

test('jk within timeout -> normal, deletes the j', () => {
  const k = createKeymap(CFG);
  assert.deepEqual(k.handle(key('j'), 0), { actions: [], preventDefault: false });
  const r = k.handle(key('k'), 200);
  assert.deepEqual(r.actions, [{ type: 'deleteBack', count: 1 }, { type: 'mode', mode: 'normal' }]);
  assert.equal(r.preventDefault, true);
  assert.equal(k.mode, 'normal');
});

test('jk after timeout stays text', () => {
  const k = createKeymap(CFG);
  k.handle(key('j'), 0);
  assert.deepEqual(k.handle(key('k'), 301), { actions: [], preventDefault: false });
  assert.equal(k.mode, 'insert');
});

test('j, other key, k does not switch', () => {
  const k = createKeymap(CFG);
  k.handle(key('j'), 0);
  k.handle(key('a'), 50);
  k.handle(key('k'), 100);
  assert.equal(k.mode, 'insert');
});

test('backspace between j and k does not switch', () => {
  const k = createKeymap(CFG);
  k.handle(key('j'), 0);
  k.handle(key('Backspace'), 50);
  assert.deepEqual(acts(k.handle(key('k'), 100)), []);
  assert.equal(k.mode, 'insert');
});

test('insert arrows, enter, alt+digit, esc', () => {
  const k = createKeymap(CFG);
  assert.deepEqual(k.handle(key('ArrowDown'), 0), { actions: [{ type: 'move', delta: 1 }], preventDefault: true });
  assert.deepEqual(acts(k.handle(key('ArrowUp'), 0)), [{ type: 'move', delta: -1 }]);
  assert.deepEqual(acts(k.handle(key('Enter'), 0)), [{ type: 'open' }]);
  assert.deepEqual(acts(k.handle(key('3', { alt: true }), 0)), [{ type: 'openIndex', index: 2 }]);
  assert.deepEqual(acts(k.handle(key('Escape'), 0)), [{ type: 'close' }]);
});

test('insert plain digit is typed, not a pick', () => {
  assert.deepEqual(createKeymap(CFG).handle(key('3'), 0), { actions: [], preventDefault: false });
});

test('normal j/k/l/arrows/enter', () => {
  const k = normalKm();
  assert.deepEqual(acts(k.handle(key('j'), 100)), [{ type: 'move', delta: 1 }]);
  assert.deepEqual(acts(k.handle(key('k'), 100)), [{ type: 'move', delta: -1 }]);
  assert.deepEqual(acts(k.handle(key('ArrowDown'), 100)), [{ type: 'move', delta: 1 }]);
  for (const name of ['l', 'ArrowRight', 'Enter']) {
    assert.deepEqual(acts(k.handle(key(name), 100)), [{ type: 'open' }], name);
  }
});

test('normal gg and G', () => {
  const k = normalKm();
  assert.deepEqual(k.handle(key('g'), 0), { actions: [], preventDefault: true });
  assert.deepEqual(acts(k.handle(key('g'), 10)), [{ type: 'top' }]);
  assert.deepEqual(acts(k.handle(key('G', { shift: true }), 20)), [{ type: 'bottom' }]);
});

test('normal g then other key resets and runs that key', () => {
  const k = normalKm();
  k.handle(key('g'), 0);
  assert.deepEqual(acts(k.handle(key('j'), 10)), [{ type: 'move', delta: 1 }]);
  assert.deepEqual(acts(k.handle(key('g'), 20)), []);
  assert.deepEqual(acts(k.handle(key('g'), 30)), [{ type: 'top' }]);
});

test('normal digits open rows', () => {
  const k = normalKm();
  assert.deepEqual(acts(k.handle(key('1'), 0)), [{ type: 'openIndex', index: 0 }]);
  assert.deepEqual(acts(k.handle(key('9'), 0)), [{ type: 'openIndex', index: 8 }]);
});

test('i returns to insert keeping the query', () => {
  const k = normalKm();
  assert.deepEqual(k.handle(key('i'), 0), { actions: [{ type: 'mode', mode: 'insert' }], preventDefault: true });
  assert.equal(k.mode, 'insert');
});

test('? toggles help only in normal', () => {
  const k = normalKm();
  assert.deepEqual(acts(k.handle(key('?', { shift: true }), 0)), [{ type: 'help' }]);
  const ins = createKeymap(CFG);
  assert.deepEqual(ins.handle(key('?', { shift: true }), 0), { actions: [], preventDefault: false });
});

test('esc closes from both modes', () => {
  assert.deepEqual(acts(createKeymap(CFG).handle(key('Escape'), 0)), [{ type: 'close' }]);
  assert.deepEqual(acts(normalKm().handle(key('Escape'), 0)), [{ type: 'close' }]);
});

test('unknown keys ignored in normal', () => {
  assert.deepEqual(normalKm().handle(key('x'), 0), { actions: [], preventDefault: true });
});

test('modifier-only and ctrl keys pass through in normal', () => {
  const k = normalKm();
  assert.deepEqual(k.handle(key('Shift', { shift: true }), 0), { actions: [], preventDefault: false });
  assert.deepEqual(k.handle(key('c', { ctrl: true }), 0), { actions: [], preventDefault: false });
});

test('remapped keys respected', () => {
  const cfg = structuredClone(CFG);
  cfg.keys.normal.down = ['n'];
  cfg.keys.normalSequence = 'fd';
  const k = createKeymap(cfg);
  k.handle(key('f'), 0);
  assert.deepEqual(acts(k.handle(key('d'), 100)), [{ type: 'deleteBack', count: 1 }, { type: 'mode', mode: 'normal' }]);
  assert.deepEqual(acts(k.handle(key('n'), 200)), [{ type: 'move', delta: 1 }]);
  assert.deepEqual(acts(k.handle(key('j'), 300)), []);
});

test('three-letter sequence deletes two chars', () => {
  const cfg = structuredClone(CFG);
  cfg.keys.normalSequence = 'jjk';
  const k = createKeymap(cfg);
  k.handle(key('j'), 0);
  k.handle(key('j'), 100);
  assert.deepEqual(acts(k.handle(key('k'), 200)), [{ type: 'deleteBack', count: 2 }, { type: 'mode', mode: 'normal' }]);
});

test('reset returns to startMode', () => {
  const k = createKeymap({ ...CFG, startMode: 'normal' });
  assert.equal(k.mode, 'normal');
  k.handle(key('i'), 0);
  assert.equal(k.mode, 'insert');
  k.reset();
  assert.equal(k.mode, 'normal');
});

test('reset clears a half-typed jk', () => {
  const k = createKeymap(CFG);
  k.handle(key('j'), 0);
  k.reset();
  assert.deepEqual(acts(k.handle(key('k'), 10)), []);
  assert.equal(k.mode, 'insert');
});

test('IME composition passes through untouched', () => {
  const k = createKeymap(CFG);
  assert.deepEqual(k.handle(key('Enter', { composing: true }), 0), { actions: [], preventDefault: false });
  const n = normalKm();
  assert.deepEqual(n.handle(key('j', { composing: true }), 0), { actions: [], preventDefault: false });
});

test('Tab never moves focus out of the search box', () => {
  assert.deepEqual(createKeymap(CFG).handle(key('Tab'), 0), { actions: [], preventDefault: true });
  assert.deepEqual(normalKm().handle(key('Tab'), 0), { actions: [], preventDefault: true });
});

test('Tab can still be bound to an action', () => {
  const cfg = structuredClone(CFG);
  cfg.keys.insert.down = ['Down', 'Tab'];
  assert.deepEqual(acts(createKeymap(cfg).handle(key('Tab'), 0)), [{ type: 'move', delta: 1 }]);
});

test('normal comma opens settings', () => {
  assert.deepEqual(normalKm().handle(key(','), 0), { actions: [{ type: 'settings' }], preventDefault: true });
});

test('insert comma is typed', () => {
  assert.deepEqual(createKeymap(CFG).handle(key(','), 0), { actions: [], preventDefault: false });
});

// The calculator must not change typing (plan §1.9).
test('insert mode types calculator characters', () => {
  const k = createKeymap(CFG);
  for (const ch of ['+', '-', '*', '/', '%', '^', '(', ')', '.', '0', '5', '9']) {
    assert.deepEqual(k.handle(key(ch, { shift: '+*%^()'.includes(ch) }), 0), { actions: [], preventDefault: false }, ch);
  }
});

test('ctrl+enter triggers alt in insert mode', () => {
  assert.deepEqual(createKeymap(CFG).handle(key('Enter', { ctrl: true }), 0), { actions: [{ type: 'alt' }], preventDefault: true });
});

test('plain enter still opens', () => {
  assert.deepEqual(acts(createKeymap(CFG).handle(key('Enter'), 0)), [{ type: 'open' }]);
});

test('o and ctrl+enter trigger alt in normal mode', () => {
  const k = normalKm();
  assert.deepEqual(acts(k.handle(key('o'), 100)), [{ type: 'alt' }]);
  assert.deepEqual(acts(k.handle(key('Enter', { ctrl: true }), 200)), [{ type: 'alt' }]);
});

test('unbound ctrl keys pass through in insert mode (paste, select all)', () => {
  const k = createKeymap(CFG);
  for (const c of ['v', 'a', 'Backspace', 'j']) {
    assert.deepEqual(k.handle(key(c, { ctrl: true }), 0), { actions: [], preventDefault: false });
  }
});

test('ctrl keys never feed the jk sequence', () => {
  const k = createKeymap(CFG);
  k.handle(key('j'), 0);
  assert.deepEqual(acts(k.handle(key('k', { ctrl: true }), 10)), []);
  assert.equal(k.mode, 'insert');
});

test('altgr (ctrl+alt) always passes, so \ and @ type on european layouts', () => {
  const k = createKeymap(CFG);
  assert.deepEqual(k.handle(key('Enter', { ctrl: true, alt: true }), 0), { actions: [], preventDefault: false });
  assert.deepEqual(k.handle(key('\\', { ctrl: true, alt: true }), 0), { actions: [], preventDefault: false });
});

test('ctrl+digit does not open rows in normal mode', () => {
  assert.deepEqual(normalKm().handle(key('1', { ctrl: true }), 100), { actions: [], preventDefault: false });
});

test('ctrl bindings are case-insensitive', () => {
  const cfg = { ...CFG, keys: { ...CFG.keys, insert: { ...CFG.keys.insert, alt: ['ctrl+enter'] } } };
  assert.deepEqual(acts(createKeymap(cfg).handle(key('Enter', { ctrl: true }), 0)), [{ type: 'alt' }]);
});

test('a user binding of o keeps meaning open over alt', () => {
  const cfg = { ...CFG, keys: { ...CFG.keys, normal: { ...CFG.keys.normal, alt: ['o'], open: ['o'] } } };
  assert.deepEqual(acts(normalKm(cfg).handle(key('o'), 100)), [{ type: 'open' }]);
});
