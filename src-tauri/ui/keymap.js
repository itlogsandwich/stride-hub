// Mode and key state machine (spec §6.2). Pure: no DOM, so it runs under `node --test`.

const ALIAS = { Up: 'ArrowUp', Down: 'ArrowDown', Left: 'ArrowLeft', Right: 'ArrowRight', Esc: 'Escape' };
const MODIFIERS = new Set(['Shift', 'Control', 'Alt', 'Meta', 'CapsLock', 'AltGraph']);
const ACTIONS = {
  up: { type: 'move', delta: -1 },
  down: { type: 'move', delta: 1 },
  top: { type: 'top' },
  bottom: { type: 'bottom' },
  open: { type: 'open' },
  close: { type: 'close' },
  help: { type: 'help' },
  insert: { type: 'mode', mode: 'insert' },
  settings: { type: 'settings' },
  alt: { type: 'alt' }, // last: a key bound to both open and alt means open
};

// "Enter"/"ArrowDown"/"F2" are one named key; "gg" is a sequence of characters.
// Letters compare lowercase; named keys get a capital ("enter" → "Enter", "down" → "ArrowDown").
function ctrlToken(k) {
  const name = k.length === 1 ? k.toLowerCase() : k[0].toUpperCase() + k.slice(1);
  return `Ctrl+${ALIAS[name] ?? name}`;
}

// "Ctrl+Enter" is one token, matched only by a key pressed with Ctrl (case-insensitive prefix).
function tokens(binding) {
  const ctrl = /^ctrl\+(.+)$/i.exec(binding);
  if (ctrl) return [ctrlToken(ctrl[1])];
  const b = ALIAS[binding] ?? binding;
  return b.length === 1 || /^[A-Z][A-Za-z0-9]+$/.test(b) ? [b] : [...b];
}

// In ACTIONS order, so which action a key shared by two of them triggers never depends on
// the order the config's keys happen to arrive in.
function bindings(map) {
  return Object.keys(ACTIONS).flatMap((name) =>
    (map?.[name] ?? []).map((k) => ({ seq: tokens(k), action: ACTIONS[name] })));
}

const same = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);
const result = (actions, preventDefault) => ({ actions, preventDefault });
const PASS = () => result([], false);

export function createKeymap(cfg) {
  const insertBinds = bindings(cfg.keys.insert);
  const normalBinds = bindings(cfg.keys.normal);
  const sequence = [...cfg.keys.normalSequence];
  const timeout = cfg.keys.sequenceTimeoutMs;
  let pending = []; // normal-mode multi-key prefix, e.g. the first "g" of "gg"
  let typed = []; // last characters typed in insert mode, for the jk sequence

  const km = {
    mode: cfg.startMode,
    reset() {
      km.mode = cfg.startMode;
      pending = [];
      typed = [];
    },
    handle(ev, now) {
      // IME keys belong to the composition (Enter confirms text, it must not launch).
      if (ev.composing || MODIFIERS.has(ev.key)) return PASS();
      // Ctrl keys only ever match Ctrl+ bindings, so Ctrl+V, Ctrl+A etc. keep working and never
      // feed the jk sequence. Ctrl+Alt is AltGr on European layouts (\, @, {): always typing.
      if (ev.ctrl) {
        if (ev.alt) return PASS();
        const hit = (km.mode === 'insert' ? insertBinds : normalBinds).find((b) => same(b.seq, [ctrlToken(ev.key)]));
        return hit ? result([hit.action], true) : PASS();
      }
      return km.mode === 'insert' ? insertKey(ev, now) : normalKey(ev.key, true);
    },
  };

  function setMode(mode) {
    km.mode = mode;
    pending = [];
    typed = [];
  }

  function insertKey(ev, now) {
    if (ev.alt && /^[1-9]$/.test(ev.key)) return result([{ type: 'openIndex', index: ev.key - 1 }], true);
    const hit = insertBinds.find((b) => same(b.seq, [ev.key]));
    if (hit) {
      typed = [];
      return result([hit.action], true);
    }
    if (ev.key.length !== 1) {
      typed = []; // Backspace, Delete etc. break the sequence: the j may be gone
      return result([], ev.key === 'Tab'); // an unbound Tab must not move focus out of the input
    }
    typed.push({ ch: ev.key, t: now });
    typed = typed.slice(-sequence.length);
    const matched = typed.length === sequence.length
      && typed.every((x, i) => x.ch === sequence[i] && (i === 0 || x.t - typed[i - 1].t <= timeout));
    if (!matched) return PASS();
    setMode('normal');
    return result([{ type: 'deleteBack', count: sequence.length - 1 }, { type: 'mode', mode: 'normal' }], true);
  }

  function normalKey(key, retry) {
    if (pending.length === 0 && /^[1-9]$/.test(key)) return result([{ type: 'openIndex', index: key - 1 }], true);
    const seq = [...pending, key];
    const exact = normalBinds.find((b) => same(b.seq, seq));
    const longer = normalBinds.some((b) => b.seq.length > seq.length && same(b.seq.slice(0, seq.length), seq));
    if (exact) {
      pending = [];
      if (exact.action.type === 'mode') setMode(exact.action.mode);
      return result([exact.action], true);
    }
    if (longer) {
      pending = seq;
      return result([], true);
    }
    const hadPending = pending.length > 0;
    pending = [];
    return hadPending && retry ? normalKey(key, false) : result([], true);
  }

  return km;
}
