// The launcher page: renders results and turns keymap actions into Rust calls (spec §6, §7).
import { createKeymap } from './keymap.js';
import { themeCss } from './theme.js';
import { altNote, countLabel, emptyText, glyphFor, updateLine } from './rows.js';

const { invoke, convertFileSrc } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const { LogicalSize } = window.__TAURI__.dpi;
const appWindow = window.__TAURI__.window.getCurrentWindow();

const $ = (id) => document.getElementById(id);
const q = $('q');

let cfg = null;
let km = null;
let rows = [];
let route = 'apps'; // which kind of search the last answer was for (from Rust)
let loading = false; // the first app scan (or file-list build) is still running
let capped = false; // file search hit its name cap
let sel = 0;
let helpOpen = false;
let error = '';
let searchSeq = 0; // only the latest search's answer is drawn
let searching = Promise.resolve(); // Enter waits for this, so it never opens a stale row

const LABELS = { Up: '↑', ArrowUp: '↑', Down: '↓', ArrowDown: '↓', Left: '←', ArrowLeft: '←', Right: '→', ArrowRight: '→', Escape: 'esc', Esc: 'esc', Enter: 'enter', ' ': 'space' };
const label = (k) => LABELS[k] ?? k;
// Also the order the ? overlay lists them in.
const ACTION_NAMES = { down: 'down', up: 'up', top: 'first row', bottom: 'last row', open: 'open', insert: 'type', help: 'keys', settings: 'settings', alt: 'folder / terminal', close: 'close' };

function el(tag, cls, text) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

function kbd(text) {
  return el('kbd', '', text);
}

function applyTheme(t) {
  $('theme').textContent = themeCss(t);
  document.body.classList.toggle('blur', t.blur);
  document.body.classList.toggle('solid', !t.blur);
}

function rowHint(i) {
  if (rows[i]?.kind === 'info') return el('span', 'hint'); // nothing to open
  if (km.mode === 'normal' && i === sel) {
    const h = el('span', 'hint');
    h.append(kbd(label(cfg.keys.normal.open?.[0] ?? 'l')), 'open');
    return h;
  }
  if (i >= 9) return el('span', 'hint');
  return el('span', 'hint', km.mode === 'insert' ? `Alt+${i + 1}` : `${i + 1}`);
}

// A fixed globe drawing; built with DOM calls, never from row text.
function globe() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('aria-hidden', 'true');
  for (const d of ['M3 12h18', 'M12 3a14 14 0 0 1 0 18', 'M12 3a14 14 0 0 0 0 18']) {
    const p = document.createElementNS(ns, 'path');
    p.setAttribute('d', d);
    svg.append(p);
  }
  const c = document.createElementNS(ns, 'circle');
  for (const [k, v] of [['cx', 12], ['cy', 12], ['r', 9]]) c.setAttribute(k, v);
  svg.append(c);
  return svg;
}

function rowIcon(r) {
  const glyph = glyphFor(r.kind);
  if (glyph) {
    const t = el('div', `icon tile ${r.kind}`, glyph === 'globe' ? undefined : glyph);
    if (glyph === 'globe') t.append(globe());
    return t;
  }
  if (r.icon) {
    const img = el('img', 'icon');
    img.alt = '';
    img.src = convertFileSrc(r.icon);
    img.onerror = () => img.replaceWith(tile(r.name));
    return img;
  }
  return tile(r.name);
}

function tile(name) {
  return el('div', 'icon tile', [...name.trim()][0]?.toUpperCase() ?? '?');
}

function renderRows() {
  const list = $('rows');
  list.replaceChildren();
  if (rows.length === 0) {
    list.append(el('li', 'empty', emptyText(route, loading)));
    return;
  }
  rows.forEach((r, i) => {
    const li = el('li', i === sel ? 'row sel' : 'row');
    li.setAttribute('role', 'option');
    li.setAttribute('aria-selected', String(i === sel));
    const text = el('div', 'text');
    text.append(el('div', 'name', r.name));
    const altKey = cfg.keys.insert.alt?.[0];
    const detail = [r.detail, altNote(r.kind, altKey && label(altKey))].filter(Boolean).join(' · ');
    if (detail) text.append(el('div', 'detail', detail));
    li.append(rowIcon(r), text, rowHint(i));
    li.onmousedown = (e) => e.preventDefault(); // keep focus in the search box
    li.onclick = () => openRow(i);
    list.append(li);
  });
}

function renderHelp() {
  const help = $('help');
  help.replaceChildren();
  const section = (title, binds, extra) => {
    const s = el('section');
    s.append(el('h2', '', title));
    for (const action of Object.keys(ACTION_NAMES)) {
      if (!binds[action]) continue;
      const b = el('div', 'b');
      const k = el('span');
      binds[action].forEach((key) => k.append(kbd(label(key))));
      b.append(el('span', '', ACTION_NAMES[action]), k);
      s.append(b);
    }
    for (const [name, key] of extra) {
      const b = el('div', 'b');
      const k = el('span');
      k.append(kbd(key));
      b.append(el('span', '', name), k);
      s.append(b);
    }
    return s;
  };
  help.append(
    section('INSERT', cfg.keys.insert, [['open row', 'Alt+1–9'], ['normal mode', cfg.keys.normalSequence]]),
    section('NORMAL', cfg.keys.normal, [['open row', '1–9']]),
    section('PREFIXES', {}, [['calculator', '='], ['windows', 'w␣'], ['run a command', '>'], ['files', '/']]),
  );
}

function render() {
  if (!cfg) return;
  document.body.classList.toggle('normal', km.mode === 'normal');
  document.body.classList.toggle('nohints', !cfg.behavior.showHints);
  q.readOnly = km.mode === 'normal';
  $('rows').hidden = helpOpen;
  $('help').hidden = !helpOpen;
  if (helpOpen) renderHelp(); else renderRows();
  const err = $('error');
  err.hidden = !error;
  err.textContent = error;
  err.title = error;
  const mode = $('mode');
  mode.className = `mode ${km.mode}`;
  mode.textContent = km.mode.toUpperCase();
  $('count').textContent = countLabel(route, rows, capped);
  $('helpkey').textContent = label(cfg.keys.normal.help?.[0] ?? '?');
  requestAnimationFrame(fitWindow);
}

// The window is exactly the panel's size (plus room for the CSS shadow when blur is off).
function fitWindow() {
  const pad = cfg.theme.blur ? 0 : 48;
  const h = Math.ceil(document.querySelector('.panel').getBoundingClientRect().height) + pad;
  appWindow.setSize(new LogicalSize(cfg.theme.width + pad, h));
}

function refresh() {
  const seq = ++searchSeq;
  searching = invoke('search', { query: q.value }).then((result) => {
    if (seq !== searchSeq) return;
    rows = result.rows;
    route = result.route;
    loading = result.loading;
    capped = result.capped;
    sel = 0;
    render();
  }).catch((e) => {
    if (seq !== searchSeq) return;
    error = String(e); // never leave Enter waiting on a failed search
    render();
  });
  return searching;
}

// `i` is a row the user picked by number or click; null means "the selected row", read only
// after the latest search lands, so a fast Enter never opens a row of an older list.
// `alt`: the second action (Ctrl+Enter): a command in a terminal, a file's folder.
async function openRow(i, alt = false) {
  await searching;
  const r = rows[i ?? sel];
  if (!r || r.kind === 'info') return;
  try {
    if (r.kind === 'calc') {
      // The answer is copied here; the keypress is the user gesture the clipboard needs.
      await navigator.clipboard.writeText(r.id.slice('calc:'.length));
      await invoke('hide');
    } else {
      await invoke('launch', { id: r.id, alt });
    }
  } catch (e) {
    error = r.kind === 'calc' ? "Couldn't copy the answer" : String(e); // stay open so the user sees why
    render();
  }
}

function deleteBack(count) {
  const end = q.selectionStart ?? q.value.length;
  const start = Math.max(0, end - count);
  q.value = q.value.slice(0, start) + q.value.slice(end);
  q.setSelectionRange(start, start);
}

function apply(a) {
  switch (a.type) {
    case 'move': sel = Math.min(Math.max(sel + a.delta, 0), Math.max(rows.length - 1, 0)); break;
    case 'top': sel = 0; break;
    case 'bottom': sel = Math.max(rows.length - 1, 0); break;
    case 'open': openRow(null); return;
    case 'alt': openRow(null, true); return;
    case 'openIndex': openRow(a.index); return;
    case 'deleteBack': deleteBack(a.count); refresh(); return;
    case 'mode': break;
    case 'help': helpOpen = !helpOpen; break;
    case 'close': invoke('hide'); return;
    case 'settings': invoke('launch', { id: 'stride:settings' }).catch((e) => { error = String(e); render(); }); return;
  }
  render();
}

document.addEventListener('keydown', (e) => {
  if (!km) return;
  const composing = e.isComposing || e.keyCode === 229; // 229: key consumed by an IME
  const r = km.handle({ key: e.key, alt: e.altKey, ctrl: e.ctrlKey, shift: e.shiftKey, composing }, performance.now());
  if (r.preventDefault) e.preventDefault();
  r.actions.forEach(apply);
});

q.addEventListener('input', () => {
  error = '';
  refresh();
});

async function opened() {
  const loaded = await invoke('get_config');
  cfg = loaded.config;
  applyTheme(cfg.theme);
  $('user-css').textContent = loaded.css;
  km = createKeymap(cfg);
  error = loaded.errors[0] ?? loaded.warnings[0] ?? '';
  const note = $('update');
  note.textContent = updateLine(loaded.updateAvailable);
  note.hidden = !note.textContent;
  helpOpen = false;
  q.value = '';
  q.focus();
  await refresh();
}

// Reset while hidden, so the next open never flashes the previous search.
window.addEventListener('blur', () => {
  if (!cfg) return;
  q.value = '';
  error = '';
  helpOpen = false;
  km.reset();
  refresh();
});

// First run: the app scan finishes after the panel opened. Fill an empty list (this also
// clears "Finding your apps…"); a visible list is never replaced under the user (spec §6.4).
listen('index_updated', () => {
  if (cfg && (rows.length === 0 || loading)) refresh();
});

listen('shown', opened);
opened();
